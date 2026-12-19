//! Utilidades de permisos POSIX (`grp_samba`), saneamiento de nombres y cálculo recursivo de tamaño.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use nas_core::{NasError, NasResult};

use super::FileRoot;

impl FileRoot {
    /// Escribe un archivo de texto dentro de la raíz con permisos `0660`.
    pub fn write(&self, relative: &str, contents: &str) -> NasResult<u64> {
        if let Some(desc) = self.is_protected_path(relative) {
            return Err(NasError::Denied(format!(
                "operación denegada: {desc} están protegidos contra escritura"
            )));
        }
        let path = self.resolve(relative)?;
        self.check_resolved_not_protected(&path, "escritura")?;
        if path == self.root {
            return Err(NasError::Denied("no se puede sobrescribir la raíz".into()));
        }
        let parent = path
            .parent()
            .ok_or_else(|| NasError::Invalid("ruta sin padre".into()))?;
        std::fs::create_dir_all(parent).map_err(|e| NasError::io(parent, e))?;
        set_dir_permissions(parent);
        std::fs::write(&path, contents).map_err(|e| NasError::io(&path, e))?;
        set_file_permissions(&path);
        Ok(contents.len() as u64)
    }
}

/// Valida el nombre de un archivo subido (sin separadores ni rutas).
pub fn sanitize_filename(name: &str) -> NasResult<String> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return Err(NasError::Invalid("nombre de archivo inválido".into()));
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err(NasError::Denied(
            "el nombre de archivo no puede contener separadores".into(),
        ));
    }
    Ok(name.to_string())
}

const DIR_SIZE_CACHE_TTL: Duration = Duration::from_secs(180);
const DIR_SIZE_CACHE_MAX_ENTRIES: usize = 512;
const DIR_LIST_SIZE_MAX_ENTRIES: usize = 512;
const DIR_LIST_SIZE_MAX_DURATION: Duration = Duration::from_millis(25);
const DIR_REAL_SIZE_MAX_INODES: usize = 250_000;
const DIR_REAL_SIZE_TIMEOUT: Duration = Duration::from_secs(20);

type DirSizeCacheMap = HashMap<PathBuf, (i64, u64, Instant)>;

fn dir_size_cache() -> &'static Mutex<DirSizeCacheMap> {
    static CACHE: OnceLock<Mutex<DirSizeCacheMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn is_heavy_subtree(path: &Path) -> bool {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        if name.starts_with("snapshot_") || name.starts_with("FULL_") {
            return true;
        }
    }
    path.components().any(|comp| {
        let s = comp.as_os_str().to_string_lossy();
        matches!(
            s.as_ref(),
            "BACKUPS_HISTORICOS"
                | "BACKUPS_PERMANENTES"
                | "LOGS_BACKUP"
                | "unidades"
                | ".snapshots"
                | ".recycle"
        )
    })
}

pub(super) fn entry_metadata(
    entry: &std::fs::DirEntry,
) -> (bool, u64, i64, Option<(u32, u32, u32)>) {
    let Ok(metadata) = entry.metadata() else {
        return (false, 0, 0, None);
    };
    let is_dir = metadata.is_dir();
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_secs() as i64);
    let posix = posix_tuple(&metadata);
    let size = if is_dir {
        let path = entry.path();
        let now = Instant::now();
        let cached = dir_size_cache().lock().ok().and_then(|cache| {
            cache.get(&path).and_then(|(m, sz, at)| {
                if *m == modified && now.duration_since(*at) < DIR_SIZE_CACHE_TTL {
                    Some(*sz)
                } else {
                    None
                }
            })
        });
        if let Some(sz) = cached {
            sz
        } else if is_heavy_subtree(&path) {
            0
        } else {
            let computed = dir_size_recursive_bounded_timed(
                &path,
                DIR_LIST_SIZE_MAX_ENTRIES,
                DIR_LIST_SIZE_MAX_DURATION,
            );
            store_dir_size_cache(path, modified, computed, now);
            computed
        }
    } else {
        metadata.len()
    };
    (is_dir, size, modified, posix)
}

#[cfg(unix)]
pub(super) fn posix_tuple(metadata: &std::fs::Metadata) -> Option<(u32, u32, u32)> {
    use std::os::unix::fs::MetadataExt;
    Some((metadata.mode() & 0o7777, metadata.uid(), metadata.gid()))
}

#[cfg(not(unix))]
pub(super) fn posix_tuple(_metadata: &std::fs::Metadata) -> Option<(u32, u32, u32)> {
    None
}

fn dir_modified_secs(path: &Path) -> i64 {
    std::fs::symlink_metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

fn store_dir_size_cache(path: PathBuf, modified: i64, size: u64, now: Instant) {
    if let Ok(mut cache) = dir_size_cache().lock() {
        if cache.len() >= DIR_SIZE_CACHE_MAX_ENTRIES {
            cache.retain(|_, (_, _, at)| now.duration_since(*at) < DIR_SIZE_CACHE_TTL);
            if cache.len() >= DIR_SIZE_CACHE_MAX_ENTRIES {
                cache.clear();
            }
        }
        cache.insert(path, (modified, size, now));
    }
}

#[cfg(unix)]
fn real_dir_size_fallback(root: &Path, seen: &mut std::collections::HashSet<(u64, u64)>) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let started = Instant::now();
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if started.elapsed() >= DIR_REAL_SIZE_TIMEOUT {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                let count = if seen.len() < DIR_REAL_SIZE_MAX_INODES {
                    seen.insert((meta.dev(), meta.ino()))
                } else {
                    true
                };
                if count {
                    total = total.saturating_add(meta.blocks().saturating_mul(512));
                }
            }
        }
    }
    total
}

#[cfg(not(unix))]
fn real_dir_size_fallback(root: &Path, _seen: &mut std::collections::HashSet<(u64, u64)>) -> u64 {
    dir_size_recursive_bounded_timed(root, DIR_REAL_SIZE_MAX_INODES, DIR_REAL_SIZE_TIMEOUT)
}

/// Calcula el peso real en disco de cada subcarpeta deduplicando hardlinks.
pub fn compute_real_dir_sizes(subdirs: &[(String, PathBuf)]) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    if subdirs.is_empty() {
        return out;
    }

    let now = Instant::now();
    let mut pending: Vec<(String, PathBuf, i64)> = Vec::new();
    for (rel, path) in subdirs {
        let modified = dir_modified_secs(path);
        let cached = dir_size_cache().lock().ok().and_then(|cache| {
            cache.get(path).and_then(|(m, sz, at)| {
                if *m == modified && now.duration_since(*at) < DIR_SIZE_CACHE_TTL {
                    Some(*sz)
                } else {
                    None
                }
            })
        });
        if let Some(sz) = cached {
            out.insert(rel.clone(), sz);
        } else {
            pending.push((rel.clone(), path.clone(), modified));
        }
    }

    if pending.is_empty() {
        return out;
    }

    let mut args: Vec<String> = vec![
        "-n".into(),
        "19".into(),
        "ionice".into(),
        "-c".into(),
        "3".into(),
        "du".into(),
        "-s".into(),
        "-B1".into(),
        "--one-file-system".into(),
        "--".into(),
    ];
    for (_, path, _) in &pending {
        args.push(path.to_string_lossy().to_string());
    }

    let mut parsed_by_path: HashMap<String, u64> = HashMap::new();
    if let Ok(res) = nas_exec::Runner::new().run(
        &nas_exec::CommandSpec::new("nice")
            .args(args)
            .timeout(DIR_REAL_SIZE_TIMEOUT),
    ) {
        if res.is_success() || !res.stdout.trim().is_empty() {
            for line in res.stdout.lines() {
                if let Some((bytes_str, path_str)) = line.split_once('\t') {
                    if let Ok(bytes) = bytes_str.trim().parse::<u64>() {
                        parsed_by_path.insert(path_str.trim().to_string(), bytes);
                    }
                }
            }
        }
    }

    let mut seen_inodes = std::collections::HashSet::<(u64, u64)>::new();
    let finish_at = Instant::now();
    for (rel, path, modified) in pending {
        let key = path.to_string_lossy().to_string();
        let bytes = parsed_by_path
            .remove(&key)
            .unwrap_or_else(|| real_dir_size_fallback(&path, &mut seen_inodes));
        store_dir_size_cache(path, modified, bytes, finish_at);
        out.insert(rel, bytes);
    }
    out
}

#[cfg(unix)]
fn resolve_grp_samba_gid() -> Option<u32> {
    let content = std::fs::read_to_string("/etc/group").ok()?;
    for line in content.lines() {
        let mut parts = line.split(':');
        if parts.next() == Some("grp_samba") {
            let _ = parts.next();
            return parts.next().and_then(|gid| gid.trim().parse::<u32>().ok());
        }
    }
    None
}

/// Aplica permisos `0660` y pertenencia a `grp_samba` sobre un archivo recién creado o subido (Unix).
#[cfg(unix)]
pub fn set_file_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660));
    if let Some(gid) = resolve_grp_samba_gid() {
        let _ = std::os::unix::fs::chown(path, None, Some(gid));
    }
}

/// No-op fuera de Unix.
#[cfg(not(unix))]
pub fn set_file_permissions(_path: &Path) {}

#[cfg(unix)]
pub(super) fn set_dir_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o2770));
    if let Some(gid) = resolve_grp_samba_gid() {
        let _ = std::os::unix::fs::chown(path, None, Some(gid));
    }
}

#[cfg(not(unix))]
pub(super) fn set_dir_permissions(_path: &Path) {}

/// Calcula el tamaño acumulado de un directorio en bytes, con límites de elementos y tiempo.
pub fn dir_size_recursive_bounded_timed(
    root: &Path,
    max_entries: usize,
    max_duration: Duration,
) -> u64 {
    let started = Instant::now();
    let mut total = 0u64;
    let mut count = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if started.elapsed() >= max_duration {
            return total;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            count += 1;
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                total = total.saturating_add(meta.len());
            }
            if count >= max_entries || (count & 63 == 0 && started.elapsed() >= max_duration) {
                return total;
            }
        }
    }
    total
}

/// Calcula el tamaño acumulado de un directorio en bytes, con un límite de elementos para evitar bloqueos.
pub fn dir_size_recursive_bounded(root: &Path, max_entries: usize) -> u64 {
    dir_size_recursive_bounded_timed(root, max_entries, Duration::from_secs(300))
}

/// Calcula el tamaño acumulado completo de un directorio en bytes.
pub fn dir_size_recursive(root: &Path) -> u64 {
    dir_size_recursive_bounded(root, usize::MAX)
}

pub(super) fn split_trash_name(id: &str) -> (&str, &str) {
    // Formato legado: YYYYMMDD_HHMMSS_nombre
    if id.len() > 16 && id.as_bytes().get(8) == Some(&b'_') && id.as_bytes().get(15) == Some(&b'_')
    {
        return (&id[..15], &id[16..]);
    }
    // Formato milisegundos únicos: <epoch_ms>_<nombre>
    if let Some((prefix, rest)) = id.split_once('_') {
        if !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_digit()) && !rest.is_empty() {
            return (prefix, rest);
        }
    }
    ("", id)
}

pub(super) fn format_trash_stamp(stamp: &str) -> String {
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d_%H%M%S") {
        return dt.format("%Y-%m-%d %H:%M:%S").to_string();
    }
    if let Ok(ms) = stamp.parse::<i64>() {
        if let Some(dt) = chrono::DateTime::from_timestamp_millis(ms) {
            return dt
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string();
        }
    }
    stamp.to_string()
}

pub(super) fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
