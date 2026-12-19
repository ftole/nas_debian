//! Reparación de runners y deduplicación segura (hardlinks / Btrfs reflink) de respaldos.
//!
//! Corrige el fallo histórico provocado por `chmod -R a-w` sobre los snapshots
//! completados (que impedía a `rsync --link-dest` enlazar archivos sin cambios)
//! y recupera el espacio duplicado en producción de forma idempotente y atómica,
//! sin alterar el contenido ni los metadatos de los respaldos existentes.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nas_core::{MemoryPressure, NasError, NasResult, ResourceBudget};
use nas_exec::{CommandSpec, Runner};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::lock::TaskLock;

/// Construye los argumentos de `systemd-run` con límites cgroup estrictos
/// para `nas-backup-dedup-migration` según la RAM del servidor.
pub fn migration_systemd_run_args(nas_bin: &str) -> Vec<String> {
    let (mem_high_mb, mem_max_mb, io_weight) =
        ResourceBudget::detect().dedup_migration_systemd_limits();
    vec![
        "systemd-run".to_string(),
        "--quiet".to_string(),
        "--no-block".to_string(),
        "--collect".to_string(),
        "--unit=nas-backup-dedup-migration".to_string(),
        "-p".to_string(),
        "Nice=19".to_string(),
        "-p".to_string(),
        "IOSchedulingClass=idle".to_string(),
        "-p".to_string(),
        format!("IOWeight={io_weight}"),
        "-p".to_string(),
        format!("MemoryHigh={mem_high_mb}M"),
        "-p".to_string(),
        format!("MemoryMax={mem_max_mb}M"),
        "-p".to_string(),
        "TasksMax=64".to_string(),
        nas_bin.to_string(),
        "backup".to_string(),
        "deduplicate".to_string(),
        "--migration".to_string(),
    ]
}

mod protection;
mod repair;
mod throttle;

use protection::{
    container_has_inner_immutable_attr, recover_interrupted_dedup_guard, ContainerProtectionGuard,
};
#[cfg(test)]
use protection::{guard_state_path, parse_lsattr_has_immutable, DedupProtectionState};
pub use repair::{
    discover_backup_roots, patch_runner_content, repair_runner_content, repair_runners,
    BackupRootPair, RunnerRepairReport,
};
#[cfg(test)]
use throttle::pressure_probe_from_resources;
use throttle::{
    live_pressure_probe, DedupThrottle, PressureAction, THROTTLE_CHECK_INTERVAL,
    THROTTLE_CHECK_OPS, THROTTLE_PAUSE_CRITICAL, THROTTLE_PAUSE_OVERLOADED, THROTTLE_SHA_CHUNK_OPS,
};

/// Nombre del archivo marcador de migración completada (una sola vez).
pub const DEDUP_MIGRATION_MARKER: &str = "migrations/backup_dedup_v2.done";

const PARTIAL_SAMPLE_BYTES: usize = 4096;

/// Opciones de ejecución para la deduplicación segura de respaldos.
#[derive(Debug, Clone)]
pub struct DeduplicateOptions {
    /// Pares de raíces `(BACKUPS_HISTORICOS, BACKUPS_PERMANENTES)` a procesar.
    /// Si está vacío, descubre `/srv/nas` y `/srv/nas/unidades/*`.
    pub roots: Vec<BackupRootPair>,
    /// Directorio donde residen `backup_<id>.sh`.
    pub runner_dir: PathBuf,
    /// Directorio de bloqueos `flock` por tarea.
    pub lock_dir: PathBuf,
    /// Directorio de bitácoras de respaldo.
    pub log_dir: PathBuf,
    /// Filtrar por una tarea específica.
    pub task_filter: Option<String>,
    /// Simula sin modificar permisos ni crear hardlinks/reflinks.
    pub dry_run: bool,
    /// Adquiere `backup_<id>.lock` antes de tocar una tarea.
    pub use_flock: bool,
}

impl Default for DeduplicateOptions {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            runner_dir: PathBuf::from("/usr/local/bin"),
            lock_dir: PathBuf::from("/var/lock"),
            log_dir: PathBuf::from("/srv/nas/LOGS_BACKUP"),
            task_filter: None,
            dry_run: false,
            use_flock: true,
        }
    }
}

/// Métricas de deduplicación para una tarea individual.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TaskDedupSummary {
    /// Identificador de la tarea.
    pub task: String,
    /// `true` si se omitió porque había una copia activa ejecutándose.
    pub skipped_locked: bool,
    /// Número de snapshots y respaldos `FULL_*` examinados.
    pub snapshots_scanned: usize,
    /// Archivos regulares analizados.
    pub files_scanned: u64,
    /// Permisos de escritura restaurados en archivos/directorios afectados por `a-w`.
    pub permissions_repaired: u64,
    /// Archivos reemplazados atómicamente mediante hardlink.
    pub hardlinks_created: u64,
    /// Archivos deduplicados mediante Btrfs `--reflink=always` (cruce de subvolumen).
    pub reflinks_created: u64,
    /// Bytes físicos recuperados estimados.
    pub bytes_reclaimed: u64,
    /// Errores no fatales registrados durante la tarea.
    pub errors: Vec<String>,
}

/// Resumen global de deduplicación.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DeduplicateReport {
    /// Modo simulación (`--dry-run`).
    pub dry_run: bool,
    /// Detalle por tarea procesada.
    pub tasks: Vec<TaskDedupSummary>,
    /// Total de tareas omitidas por bloqueo activo.
    pub tasks_skipped: usize,
    /// Total de hardlinks creados (o detectados en dry-run).
    pub total_hardlinks: u64,
    /// Total de reflinks Btrfs creados.
    pub total_reflinks: u64,
    /// Total de permisos reparados.
    pub total_permissions_repaired: u64,
    /// Total de bytes recuperados (o recuperables en dry-run).
    pub total_bytes_reclaimed: u64,
    /// Errores acumulados.
    pub errors: Vec<String>,
}

/// Opciones de migración única de despliegue/actualización.
#[derive(Debug, Clone)]
pub struct MigrationOptions {
    /// Directorio de estado persistente (`/var/lib/nas`).
    pub state_dir: PathBuf,
    /// Opciones de deduplicación.
    pub dedup: DeduplicateOptions,
    /// Fuerza la re-ejecución aunque ya exista el marcador.
    pub force: bool,
}

impl Default for MigrationOptions {
    fn default() -> Self {
        Self {
            state_dir: PathBuf::from("/var/lib/nas"),
            dedup: DeduplicateOptions::default(),
            force: false,
        }
    }
}

/// Resultado de la migración automática al desplegar o actualizar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct MigrationReport {
    /// `true` si la migración ya se había completado previamente y se omitió.
    pub already_completed: bool,
    /// Resultado de la reparación de runners.
    pub runners: RunnerRepairReport,
    /// Resultado de la deduplicación (presente si se ejecutó).
    pub dedup: Option<DeduplicateReport>,
    /// Ruta del marcador persistido al completar sin errores ni tareas omitidas.
    pub marker_path: Option<String>,
}

#[derive(Debug, Clone)]
struct FileMetaRecord {
    container_idx: usize,
    rel_path: Box<Path>,
    dev: u64,
    ino: u64,
    size: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
    uid: u32,
    gid: u32,
    mode: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ContainerFsInfo {
    fsid: String,
    fstype: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MetaKey {
    uid: u32,
    gid: u32,
    mode: u32,
    mtime_sec: i64,
    mtime_nsec: i64,
}

impl FileMetaRecord {
    fn meta_key(&self, is_cifs: bool) -> MetaKey {
        MetaKey {
            // En montajes SMB/CIFS, uid/gid/mode provienen de parámetros de montaje y pueden
            // diferir entre snapshots históricos (ej. gid=grp_samba vs gid=0).
            uid: if is_cifs { 0 } else { self.uid },
            gid: if is_cifs { 0 } else { self.gid },
            mode: if is_cifs { 0 } else { self.mode },
            mtime_sec: self.mtime_sec,
            mtime_nsec: self.mtime_nsec,
        }
    }

    fn full_path(&self, containers: &[PathBuf]) -> PathBuf {
        containers[self.container_idx].join(&self.rel_path)
    }
}

type PartialSig = [u8; 32];

fn task_is_cifs(runner_dir: &Path, task_id: &str) -> bool {
    let runner_path = runner_dir.join(format!("backup_{task_id}.sh"));
    let Ok(content) = fs::read_to_string(&runner_path) else {
        return false;
    };
    content.lines().any(|line| {
        let trimmed = line.trim();
        trimmed == "SOURCE_TYPE='cifs'"
            || trimmed == "SOURCE_TYPE=\"cifs\""
            || trimmed == "SOURCE_TYPE=cifs"
    })
}

fn collect_task_dirs(pair: &BackupRootPair, filter: Option<&str>) -> Vec<String> {
    let mut ids = HashSet::new();
    for root in [&pair.hist_root, &pair.perm_root] {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.starts_with('.') {
                    continue;
                }
                if let Some(f) = filter {
                    if !f.trim().is_empty() && name != f.trim() {
                        continue;
                    }
                }
                ids.insert(name.to_string());
            }
        }
    }
    let mut sorted: Vec<String> = ids.into_iter().collect();
    sorted.sort();
    sorted
}

/// Lista los directorios completados de una tarea en orden de prioridad canónica:
/// primero `snapshot_*` (más reciente primero), luego `FULL_*` (más reciente primero).
/// Ignora `.inprogress_*` y cualquier directorio temporal.
fn list_completed_containers(hist_task_dir: &Path, perm_task_dir: &Path) -> Vec<PathBuf> {
    let mut snaps = Vec::new();
    if let Ok(entries) = fs::read_dir(hist_task_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if fs::symlink_metadata(&p).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("snapshot_"))
            {
                snaps.push(p);
            }
        }
    }
    snaps.sort_by(|a, b| b.file_name().cmp(&a.file_name()));

    let mut perms = Vec::new();
    if let Ok(entries) = fs::read_dir(perm_task_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if fs::symlink_metadata(&p).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("FULL_"))
            {
                perms.push(p);
            }
        }
    }
    perms.sort_by(|a, b| b.file_name().cmp(&a.file_name()));

    snaps.extend(perms);
    snaps
}

#[cfg(unix)]
fn repair_container_permissions<F>(
    root: &Path,
    is_cifs: bool,
    dry_run: bool,
    errors: &mut Vec<String>,
    throttle: &mut DedupThrottle<F>,
) -> u64
where
    F: FnMut() -> (MemoryPressure, bool),
{
    use std::os::unix::fs::PermissionsExt;

    let mut repaired = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            throttle.tick(1);
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let ft = meta.file_type();
            if ft.is_symlink() || (!ft.is_file() && !ft.is_dir()) {
                continue;
            }

            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !dry_run && ft.is_file() && file_name.starts_with(".nas_dedup_") {
                let _ = fs::remove_file(&path);
                continue;
            }

            let is_freeze_meta = ft.is_file() && file_name == ".freeze_meta.json";
            let mode = meta.permissions().mode() & 0o7777;
            // En tareas CIFS los permisos POSIX provienen del montaje (históricamente 0755/0555 y ahora 0777);
            // unificar todo a 0777 garantiza compatibilidad inmediata con `rsync -a --link-dest` y MetaKey.
            let needs_perm_fix = if is_cifs {
                (mode & 0o777) != 0o777
            } else {
                (mode & 0o200) == 0
            };
            if !is_freeze_meta && needs_perm_fix {
                let new_mode = if is_cifs { mode | 0o777 } else { mode | 0o200 };
                if !dry_run {
                    if let Err(e) = fs::set_permissions(&path, fs::Permissions::from_mode(new_mode))
                    {
                        errors.push(format!("{}: chmod fallo: {e}", path.display()));
                    } else {
                        repaired += 1;
                    }
                } else {
                    repaired += 1;
                }
            }

            if ft.is_dir() {
                stack.push(path);
            }
        }
    }

    if let Ok(meta) = fs::symlink_metadata(root) {
        let mode = meta.permissions().mode() & 0o7777;
        let needs_root_fix = if is_cifs {
            (mode & 0o777) != 0o777
        } else {
            (mode & 0o200) == 0
        };
        if needs_root_fix {
            let new_mode = if is_cifs { mode | 0o777 } else { mode | 0o200 };
            if !dry_run {
                if let Err(e) = fs::set_permissions(root, fs::Permissions::from_mode(new_mode)) {
                    errors.push(format!("{}: chmod raíz fallo: {e}", root.display()));
                } else {
                    repaired += 1;
                }
            } else {
                repaired += 1;
            }
        }
    }

    repaired
}

#[cfg(not(unix))]
fn repair_container_permissions<F>(
    _root: &Path,
    _is_cifs: bool,
    _dry_run: bool,
    _errors: &mut Vec<String>,
    _throttle: &mut DedupThrottle<F>,
) -> u64
where
    F: FnMut() -> (MemoryPressure, bool),
{
    0
}

fn bucket_partition_hash(size: u64, meta_key: &MetaKey) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    size.hash(&mut hasher);
    meta_key.hash(&mut hasher);
    hasher.finish()
}

struct CollectBudget {
    is_first_walk: bool,
    divisor: u64,
    remainder: u64,
    max_records_in_ram: usize,
    is_cifs: bool,
    total_scanned: u64,
    pending_subpartitions: VecDeque<(u64, u64)>,
}

#[cfg(unix)]
fn collect_files_in_container_partitioned<F>(
    container_idx: usize,
    container: &Path,
    out: &mut Vec<FileMetaRecord>,
    budget: &mut CollectBudget,
    throttle: &mut DedupThrottle<F>,
) where
    F: FnMut() -> (MemoryPressure, bool),
{
    use std::os::unix::fs::MetadataExt;

    let mut stack = vec![container.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort();
        for path in children {
            throttle.tick(1);
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let ft = meta.file_type();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name == ".freeze_meta.json" || name.starts_with(".nas_dedup_") {
                    continue;
                }
                if budget.is_first_walk {
                    budget.total_scanned += 1;
                }
                let size = meta.size();
                if size == 0 {
                    continue;
                }
                let rel_path = path.strip_prefix(container).unwrap_or(&path);
                let rec = FileMetaRecord {
                    container_idx,
                    rel_path: PathBuf::from(rel_path).into_boxed_path(),
                    dev: meta.dev(),
                    ino: meta.ino(),
                    size,
                    mtime_sec: meta.mtime(),
                    mtime_nsec: meta.mtime_nsec(),
                    uid: meta.uid(),
                    gid: meta.gid(),
                    mode: meta.mode() & 0o7777,
                };
                let mk = rec.meta_key(budget.is_cifs);
                let part_hash = bucket_partition_hash(rec.size, &mk);

                if budget.divisor > 1 && (part_hash % budget.divisor) != budget.remainder {
                    continue;
                }

                while out.len() >= budget.max_records_in_ram && budget.divisor < 4096 {
                    let old_div = budget.divisor;
                    let old_rem = budget.remainder;
                    let new_div = old_div.saturating_mul(2);
                    budget.divisor = new_div;
                    budget
                        .pending_subpartitions
                        .push_back((new_div, old_rem + old_div));
                    let is_cifs = budget.is_cifs;
                    out.retain(|r| {
                        (bucket_partition_hash(r.size, &r.meta_key(is_cifs)) % new_div) == old_rem
                    });
                    if (part_hash % new_div) != old_rem {
                        break;
                    }
                }

                if (budget.divisor > 1 && (part_hash % budget.divisor) != budget.remainder)
                    || out.len() >= budget.max_records_in_ram
                {
                    continue;
                }
                out.push(rec);
            }
        }
    }
}

#[cfg(not(unix))]
fn collect_files_in_container_partitioned<F>(
    _container_idx: usize,
    _container: &Path,
    _out: &mut Vec<FileMetaRecord>,
    _budget: &mut CollectBudget,
    _throttle: &mut DedupThrottle<F>,
) where
    F: FnMut() -> (MemoryPressure, bool),
{
}

fn query_container_fs(runner: &Runner, dir: &Path) -> Option<ContainerFsInfo> {
    let out = runner
        .run(
            &CommandSpec::new("stat")
                .args(["-f", "-c", "%i %T", &dir.to_string_lossy()])
                .timeout(Duration::from_secs(10)),
        )
        .ok()?;
    if !out.is_success() {
        return None;
    }
    let mut parts = out.stdout.split_whitespace();
    let fsid = parts.next()?.to_string();
    let fstype = parts.next()?.to_string();
    Some(ContainerFsInfo { fsid, fstype })
}

fn is_btrfs_ro_subvolume(runner: &Runner, dir: &Path) -> bool {
    let Ok(out) = runner.run(
        &CommandSpec::new("btrfs")
            .args(["property", "get", &dir.to_string_lossy(), "ro"])
            .timeout(Duration::from_secs(10)),
    ) else {
        return false;
    };
    out.is_success() && out.stdout.trim() == "ro=true"
}

fn parse_filefrag_extents(stdout: &str) -> Option<Vec<(String, String, String, bool)>> {
    let mut extents = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        let parts: Vec<&str> = trimmed.split(':').collect();
        if parts.len() < 5 {
            continue;
        }
        if parts[0].trim().parse::<u64>().is_err() {
            continue;
        }
        let logical = parts[1].trim().to_string();
        let physical = parts[2].trim().to_string();
        let length = parts[3].trim().to_string();
        let flags = parts[4..].join(":");
        let is_inline = flags.contains("inline");
        let is_shared = flags.contains("shared");
        if is_inline {
            return None;
        }
        extents.push((logical, physical, length, is_shared));
    }
    if extents.is_empty() {
        None
    } else {
        Some(extents)
    }
}

fn filefrag_extents(runner: &Runner, path: &Path) -> Option<Vec<(String, String, String, bool)>> {
    let bin = if Path::new("/usr/sbin/filefrag").is_file() {
        "/usr/sbin/filefrag"
    } else if Path::new("/sbin/filefrag").is_file() {
        "/sbin/filefrag"
    } else {
        "filefrag"
    };
    let out = runner
        .run(
            &CommandSpec::new(bin)
                .args(["-e", "-k", &path.to_string_lossy()])
                .timeout(Duration::from_secs(15)),
        )
        .ok()?;
    if !out.is_success() {
        return None;
    }
    parse_filefrag_extents(&out.stdout)
}

fn files_share_physical_extents(runner: &Runner, canon: &Path, dup: &Path) -> bool {
    let Some(ext_a) = filefrag_extents(runner, canon) else {
        return false;
    };
    let Some(ext_b) = filefrag_extents(runner, dup) else {
        return false;
    };
    if ext_a.len() != ext_b.len() {
        return false;
    }
    ext_a
        .iter()
        .zip(ext_b.iter())
        .all(|(a, b)| a.0 == b.0 && a.1 == b.1 && a.2 == b.2 && a.1 != "0..0" && (a.3 || b.3))
}

fn read_partial_sig(path: &Path, size: u64) -> std::io::Result<PartialSig> {
    let mut file = File::open(path)?;
    let mut buf = [0u8; PARTIAL_SAMPLE_BYTES];
    let head_len = (size as usize).min(PARTIAL_SAMPLE_BYTES);
    file.read_exact(&mut buf[..head_len])?;

    let mut hasher = Sha256::new();
    hasher.update(size.to_le_bytes());
    hasher.update((head_len as u64).to_le_bytes());
    hasher.update(&buf[..head_len]);

    if size > PARTIAL_SAMPLE_BYTES as u64 {
        let tail_len = ((size - PARTIAL_SAMPLE_BYTES as u64) as usize).min(PARTIAL_SAMPLE_BYTES);
        file.seek(SeekFrom::Start(size - tail_len as u64))?;
        file.read_exact(&mut buf[..tail_len])?;
        hasher.update((tail_len as u64).to_le_bytes());
        hasher.update(&buf[..tail_len]);
    }

    Ok(hasher.finalize().into())
}

fn sha256_file_with_buf<F>(
    path: &Path,
    buf: &mut [u8],
    throttle: &mut DedupThrottle<F>,
) -> std::io::Result<([u8; 32], bool)>
where
    F: FnMut() -> (MemoryPressure, bool),
{
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut chunks = 0usize;
    let mut saw_critical = false;
    loop {
        let n = file.read(buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        chunks += 1;
        if chunks >= THROTTLE_SHA_CHUNK_OPS {
            chunks = 0;
            if throttle.tick(1) == PressureAction::PauseCritical {
                saw_critical = true;
            }
        }
    }
    Ok((hasher.finalize().into(), saw_critical))
}

#[cfg(test)]
fn sha256_file<F>(path: &Path, throttle: &mut DedupThrottle<F>) -> std::io::Result<([u8; 32], bool)>
where
    F: FnMut() -> (MemoryPressure, bool),
{
    let mut buf = vec![0u8; 64 * 1024];
    sha256_file_with_buf(path, &mut buf, throttle)
}

fn temp_link_path(target_file: &Path, seq: u64) -> Option<PathBuf> {
    let parent = target_file.parent()?;
    Some(parent.join(format!(".nas_dedup_{}_{}", std::process::id(), seq)))
}

enum LinkOutcome {
    Hardlinked,
    Reflinked,
}

fn replace_with_link_or_reflink(
    runner: &Runner,
    canon: &Path,
    dup: &Path,
    seq: u64,
) -> Result<LinkOutcome, String> {
    if !canon.exists() || !dup.exists() {
        return Err("origen o destino desapareció antes de enlazar".into());
    }
    let Some(tmp) = temp_link_path(dup, seq) else {
        return Err(format!("{}: sin directorio padre", dup.display()));
    };
    let _ = fs::remove_file(&tmp);

    match fs::hard_link(canon, &tmp) {
        Ok(()) => {
            if let Err(e) = fs::rename(&tmp, dup) {
                let _ = fs::remove_file(&tmp);
                return Err(format!("{}: rename falló: {e}", dup.display()));
            }
            Ok(LinkOutcome::Hardlinked)
        }
        Err(err) => {
            let is_exdev = err.raw_os_error() == Some(18);
            if !is_exdev {
                return Err(format!("{}: hard_link falló: {err}", dup.display()));
            }

            // Cruce de subvolumen Btrfs: intentar clonación CoW sin gasto de espacio.
            let cp = runner
                .run(
                    &CommandSpec::new("cp")
                        .args([
                            "-a",
                            "--reflink=always",
                            &canon.to_string_lossy(),
                            &tmp.to_string_lossy(),
                        ])
                        .timeout(Duration::from_secs(120)),
                )
                .map_err(|e| format!("{}: fallo cp --reflink=always: {e}", dup.display()))?;
            if !cp.is_success() {
                let _ = fs::remove_file(&tmp);
                return Err(format!(
                    "{}: cp --reflink=always falló: {}",
                    dup.display(),
                    cp.stderr.trim()
                ));
            }
            if let Err(e) = fs::rename(&tmp, dup) {
                let _ = fs::remove_file(&tmp);
                return Err(format!("{}: rename reflink falló: {e}", dup.display()));
            }
            Ok(LinkOutcome::Reflinked)
        }
    }
}

fn deduplicate_task(
    runner: &Runner,
    pair: &BackupRootPair,
    task_id: &str,
    options: &DeduplicateOptions,
) -> TaskDedupSummary {
    let mut throttle = DedupThrottle::new(
        THROTTLE_CHECK_OPS,
        THROTTLE_CHECK_INTERVAL,
        live_pressure_probe,
    );
    let budget = ResourceBudget::detect();
    let cgroup_mem_max_mb = budget.dedup_migration_systemd_limits().1;
    let max_records_in_ram = usize::try_from(
        cgroup_mem_max_mb
            .min(budget.resources.available_mem_mb)
            .saturating_mul(750)
            .clamp(50_000, 1_000_000),
    )
    .unwrap_or(100_000);
    let is_rotational = crate::storage::detect_path_rotational(runner, &pair.hist_root)
        .or_else(|| crate::storage::detect_path_rotational(runner, &pair.perm_root))
        .unwrap_or(true);
    let workers = budget.dedup_parallel_workers(is_rotational);
    deduplicate_task_inner(
        runner,
        pair,
        task_id,
        options,
        &mut throttle,
        max_records_in_ram,
        workers,
    )
}

#[cfg_attr(not(test), allow(dead_code))]
fn deduplicate_task_with_throttle<F>(
    runner: &Runner,
    pair: &BackupRootPair,
    task_id: &str,
    options: &DeduplicateOptions,
    throttle: &mut DedupThrottle<F>,
) -> TaskDedupSummary
where
    F: FnMut() -> (MemoryPressure, bool),
{
    deduplicate_task_inner(runner, pair, task_id, options, throttle, 500_000, 1)
}

fn compact_candidate_records(
    all_files: Vec<FileMetaRecord>,
    candidate_buckets: &mut [(u64, u64, Vec<usize>)],
) -> Vec<FileMetaRecord> {
    let mut remap: HashMap<usize, usize> = HashMap::new();
    let mut needed_slots: Vec<Option<FileMetaRecord>> = all_files.into_iter().map(Some).collect();
    let mut compacted = Vec::new();
    for (_pot, _sz, indices) in candidate_buckets.iter_mut() {
        for idx in indices.iter_mut() {
            let old = *idx;
            if let Some(&new_idx) = remap.get(&old) {
                *idx = new_idx;
            } else if let Some(rec) = needed_slots[old].take() {
                let new_idx = compacted.len();
                compacted.push(rec);
                remap.insert(old, new_idx);
                *idx = new_idx;
            }
        }
    }
    compacted
}

fn compute_partial_sigs_parallel(
    items: Vec<((u64, u64), PathBuf)>,
    size: u64,
    workers: usize,
) -> Vec<((u64, u64), Option<PartialSig>)> {
    let worker_count = workers.clamp(1, items.len().max(1));
    if worker_count <= 1 || items.len() < 4 {
        return items
            .into_iter()
            .map(|(k, p)| (k, read_partial_sig(&p, size).ok()))
            .collect();
    }
    let chunk_size = items.len().div_ceil(worker_count);
    let mut out = Vec::with_capacity(items.len());
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in items.chunks(chunk_size) {
            handles.push(scope.spawn(move || {
                chunk
                    .iter()
                    .map(|(k, p)| (*k, read_partial_sig(p, size).ok()))
                    .collect::<Vec<_>>()
            }));
        }
        for handle in handles {
            if let Ok(part) = handle.join() {
                out.extend(part);
            }
        }
    });
    out
}

type InodeShaResults = Vec<((u64, u64), Option<[u8; 32]>)>;

fn compute_sha256_parallel(
    items: Vec<((u64, u64), PathBuf)>,
    workers: usize,
) -> (InodeShaResults, bool) {
    let worker_count = workers.clamp(1, items.len().max(1));
    let chunk_size = items.len().div_ceil(worker_count);
    let mut out = Vec::with_capacity(items.len());
    let mut saw_critical = false;
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in items.chunks(chunk_size) {
            handles.push(scope.spawn(move || {
                let mut local_throttle = DedupThrottle::new(
                    THROTTLE_CHECK_OPS,
                    THROTTLE_CHECK_INTERVAL,
                    live_pressure_probe,
                );
                let mut local_critical = false;
                let mut buf = vec![0u8; 64 * 1024];
                let mut results = Vec::with_capacity(chunk.len());
                for (k, p) in chunk {
                    match sha256_file_with_buf(p, &mut buf, &mut local_throttle) {
                        Ok((digest, crit)) => {
                            if crit {
                                local_critical = true;
                            }
                            results.push((*k, Some(digest)));
                        }
                        Err(_) => results.push((*k, None)),
                    }
                }
                (results, local_critical)
            }));
        }
        for handle in handles {
            if let Ok((part, crit)) = handle.join() {
                if crit {
                    saw_critical = true;
                }
                out.extend(part);
            }
        }
    });
    (out, saw_critical)
}

fn deduplicate_task_inner<F>(
    runner: &Runner,
    pair: &BackupRootPair,
    task_id: &str,
    options: &DeduplicateOptions,
    throttle: &mut DedupThrottle<F>,
    max_records_in_ram: usize,
    workers: usize,
) -> TaskDedupSummary
where
    F: FnMut() -> (MemoryPressure, bool),
{
    let mut summary = TaskDedupSummary {
        task: task_id.to_string(),
        ..Default::default()
    };

    let _lock_guard = if options.use_flock {
        let lock_path = options.lock_dir.join(format!("backup_{task_id}.lock"));
        match TaskLock::acquire(&lock_path) {
            Ok(guard) => Some(guard),
            Err(_) => {
                summary.skipped_locked = true;
                return summary;
            }
        }
    } else {
        None
    };

    let hist_task_dir = pair.hist_root.join(task_id);
    let perm_task_dir = pair.perm_root.join(task_id);
    if !options.dry_run {
        recover_interrupted_dedup_guard(runner, &hist_task_dir);
    }
    let containers = list_completed_containers(&hist_task_dir, &perm_task_dir);
    summary.snapshots_scanned = containers.len();
    if containers.is_empty() {
        return summary;
    }

    let is_cifs = task_is_cifs(&options.runner_dir, task_id);

    // 1. Levantar temporalmente inmutabilidad (y propiedad Btrfs ro si aplica) bajo guarda RAII + bitácora de recuperación ante apagón.
    let mut protection_guard =
        ContainerProtectionGuard::new(runner, &hist_task_dir, !options.dry_run);
    let mut container_writable = vec![true; containers.len()];
    for (idx, container) in containers.iter().enumerate() {
        if !options.dry_run {
            protection_guard.record_container(container.clone());
            if is_btrfs_ro_subvolume(runner, container) {
                match runner.run(
                    &CommandSpec::new("btrfs")
                        .args([
                            "property",
                            "set",
                            &container.to_string_lossy(),
                            "ro",
                            "false",
                        ])
                        .timeout(Duration::from_secs(30)),
                ) {
                    Ok(out) if out.is_success() => {
                        protection_guard.record_ro_subvol(container.clone());
                    }
                    Ok(out) => {
                        container_writable[idx] = false;
                        summary.errors.push(format!(
                            "{}: no se pudo desactivar ro en subvolumen Btrfs: {}",
                            container.display(),
                            out.stderr.trim()
                        ));
                        continue;
                    }
                    Err(e) => {
                        container_writable[idx] = false;
                        summary.errors.push(format!(
                            "{}: fallo al ejecutar btrfs property set ro false: {e}",
                            container.display()
                        ));
                        continue;
                    }
                }
            }

            let _ = runner.run(
                &CommandSpec::new("chattr")
                    .args(["-i", &container.to_string_lossy()])
                    .timeout(Duration::from_secs(30)),
            );

            // Solo ejecutar `chattr -R -i` si la muestra O(1) con `lsattr -d` confirma
            // contenedores antiguos marcados recursivamente con `chattr -R +i`.
            if container_has_inner_immutable_attr(runner, container) {
                if let Err(e) = runner.run(
                    &CommandSpec::new("chattr")
                        .args(["-R", "-i", &container.to_string_lossy()])
                        .timeout(Duration::from_secs(3600)),
                ) {
                    container_writable[idx] = false;
                    summary.errors.push(format!(
                        "{}: chattr -R -i falló o excedió el tiempo: {e}",
                        container.display()
                    ));
                    continue;
                }
            }
        }
        let prev_err_len = summary.errors.len();
        let mut repaired = repair_container_permissions(
            container,
            is_cifs,
            options.dry_run,
            &mut summary.errors,
            throttle,
        );
        if !options.dry_run
            && summary.errors[prev_err_len..]
                .iter()
                .any(|e| e.contains("Operation not permitted") || e.contains("chmod"))
            && runner
                .run(
                    &CommandSpec::new("chattr")
                        .args(["-R", "-i", &container.to_string_lossy()])
                        .timeout(Duration::from_secs(3600)),
                )
                .is_ok()
        {
            summary.errors.truncate(prev_err_len);
            repaired += repair_container_permissions(
                container,
                is_cifs,
                options.dry_run,
                &mut summary.errors,
                throttle,
            );
        }
        summary.permissions_repaired += repaired;
    }

    let container_fs: Vec<Option<ContainerFsInfo>> = containers
        .iter()
        .map(|c| query_container_fs(runner, c))
        .collect();

    // 2 y 3. Recolectar archivos en orden canónico (newest snapshot_* primero) con cota estricta
    // de RAM (particionado multi-pasada si la tarea supera `max_records_in_ram`) y compactación
    // inmediata antes de leer o calcular SHA-256.
    let max_cache_entries = ResourceBudget::detect()
        .dedup_max_entries_in_memory
        .max(1024);
    let mut reclaimed_inodes: HashSet<(u64, u64)> = HashSet::new();
    let mut seq = 0u64;
    let mut seq_sha_buf = vec![0u8; 64 * 1024];
    let mut collect_budget = CollectBudget {
        is_first_walk: true,
        divisor: 1,
        remainder: 0,
        max_records_in_ram: max_records_in_ram.max(1),
        is_cifs,
        total_scanned: 0,
        pending_subpartitions: VecDeque::from([(1u64, 0u64)]),
    };

    while let Some((divisor, remainder)) = collect_budget.pending_subpartitions.pop_front() {
        collect_budget.divisor = divisor;
        collect_budget.remainder = remainder;
        let mut all_files = Vec::new();
        for (c_idx, container) in containers.iter().enumerate() {
            if container_writable[c_idx] {
                collect_files_in_container_partitioned(
                    c_idx,
                    container,
                    &mut all_files,
                    &mut collect_budget,
                    throttle,
                );
            }
        }
        if collect_budget.is_first_walk {
            summary.files_scanned = collect_budget.total_scanned;
            collect_budget.is_first_walk = false;
        }

        // Agrupar por `(tamaño > 0, MetaKey)` para descartar archivos únicos antes de hashear.
        let mut by_size_meta: HashMap<(u64, MetaKey), Vec<usize>> = HashMap::new();
        for (idx, rec) in all_files.iter().enumerate() {
            if rec.size > 0 {
                by_size_meta
                    .entry((rec.size, rec.meta_key(is_cifs)))
                    .or_default()
                    .push(idx);
            }
        }

        let mut candidate_buckets: Vec<(u64, u64, Vec<usize>)> = Vec::new();
        for ((size, _mk), indices) in by_size_meta {
            let unique_inodes: HashSet<(u64, u64)> = indices
                .iter()
                .map(|&i| (all_files[i].dev, all_files[i].ino))
                .collect();
            if unique_inodes.len() < 2 {
                continue;
            }
            let potential = size.saturating_mul((unique_inodes.len() - 1) as u64);
            candidate_buckets.push((potential, size, indices));
        }
        candidate_buckets.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

        // Liberar todos los FileMetaRecord sin duplicados potenciales de la RAM antes de I/O.
        let all_files = compact_candidate_records(all_files, &mut candidate_buckets);

        let mut partial_cache: HashMap<(u64, u64), Option<PartialSig>> = HashMap::new();
        let mut sha_cache: HashMap<(u64, u64), Option<[u8; 32]>> = HashMap::new();

        for (_potential, size, indices) in candidate_buckets {
            if throttle.tick(1) == PressureAction::PauseCritical {
                partial_cache.clear();
                sha_cache.clear();
            }

            if workers > 1 {
                let mut seen_missing = HashSet::new();
                let mut missing_items = Vec::new();
                for &idx in &indices {
                    let rec = &all_files[idx];
                    let key = (rec.dev, rec.ino);
                    if !partial_cache.contains_key(&key) && seen_missing.insert(key) {
                        missing_items.push((key, rec.full_path(&containers)));
                    }
                }
                if missing_items.len() >= 4 {
                    for (key, sig) in compute_partial_sigs_parallel(missing_items, size, workers) {
                        if partial_cache.len() < max_cache_entries {
                            partial_cache.insert(key, sig);
                        }
                    }
                }
            }

            // Sub-agrupar por firma rápida (4 KiB inicio + 4 KiB final).
            let mut by_partial: HashMap<PartialSig, Vec<usize>> = HashMap::new();
            for &idx in &indices {
                let rec = &all_files[idx];
                let key = (rec.dev, rec.ino);
                let sig = if let Some(cached) = partial_cache.get(&key) {
                    *cached
                } else {
                    let path = rec.full_path(&containers);
                    let computed = read_partial_sig(&path, size).ok();
                    if partial_cache.len() < max_cache_entries {
                        partial_cache.insert(key, computed);
                    }
                    computed
                };
                if throttle.tick(1) == PressureAction::PauseCritical {
                    partial_cache.clear();
                    sha_cache.clear();
                }
                if let Some(s) = sig {
                    by_partial.entry(s).or_default().push(idx);
                }
            }

            for (_psig, p_indices) in by_partial {
                let unique_p: HashSet<(u64, u64)> = p_indices
                    .iter()
                    .map(|&i| (all_files[i].dev, all_files[i].ino))
                    .collect();
                if unique_p.len() < 2 {
                    continue;
                }

                if workers > 1 {
                    let mut seen_missing = HashSet::new();
                    let mut missing_sha = Vec::new();
                    for &idx in &p_indices {
                        let rec = &all_files[idx];
                        let key = (rec.dev, rec.ino);
                        if !sha_cache.contains_key(&key) && seen_missing.insert(key) {
                            missing_sha.push((key, rec.full_path(&containers)));
                        }
                    }
                    if missing_sha.len() >= 4 || (missing_sha.len() >= 2 && size >= 256 * 1024) {
                        let (computed_list, saw_critical) =
                            compute_sha256_parallel(missing_sha, workers);
                        if saw_critical {
                            partial_cache.clear();
                            sha_cache.clear();
                        }
                        for (key, digest) in computed_list {
                            if sha_cache.len() < max_cache_entries {
                                sha_cache.insert(key, digest);
                            }
                        }
                    }
                }

                // Verificación criptográfica completa SHA-256.
                let mut by_sha: HashMap<[u8; 32], Vec<usize>> = HashMap::new();
                for &idx in &p_indices {
                    let rec = &all_files[idx];
                    let key = (rec.dev, rec.ino);
                    let digest = if let Some(cached) = sha_cache.get(&key) {
                        *cached
                    } else {
                        let path = rec.full_path(&containers);
                        let (computed, saw_critical) =
                            match sha256_file_with_buf(&path, &mut seq_sha_buf, throttle) {
                                Ok((digest, saw_critical)) => (Some(digest), saw_critical),
                                Err(_) => (None, false),
                            };
                        if saw_critical {
                            partial_cache.clear();
                            sha_cache.clear();
                        } else if sha_cache.len() < max_cache_entries {
                            sha_cache.insert(key, computed);
                        }
                        computed
                    };
                    if throttle.tick(1) == PressureAction::PauseCritical {
                        partial_cache.clear();
                        sha_cache.clear();
                    }
                    if let Some(d) = digest {
                        by_sha.entry(d).or_default().push(idx);
                    }
                }

                for (_sha, meta_indices) in by_sha {
                    if meta_indices.len() < 2 {
                        continue;
                    }
                    let canon_idx = meta_indices[0];
                    let canon_container_idx = all_files[canon_idx].container_idx;
                    let canon_dev = all_files[canon_idx].dev;
                    let canon_ino = all_files[canon_idx].ino;
                    let canon_path = all_files[canon_idx].full_path(&containers);

                    for &dup_idx in &meta_indices[1..] {
                        if throttle.tick(1) == PressureAction::PauseCritical {
                            partial_cache.clear();
                            sha_cache.clear();
                        }
                        let dup = &all_files[dup_idx];
                        if (dup.dev, dup.ino) == (canon_dev, canon_ino) {
                            continue;
                        }
                        let dup_path = dup.full_path(&containers);
                        let cross_dev = dup.dev != canon_dev;
                        if cross_dev {
                            let same_btrfs_fs = match (
                                &container_fs[canon_container_idx],
                                &container_fs[dup.container_idx],
                            ) {
                                (Some(cfs), Some(dfs)) => {
                                    cfs.fsid == dfs.fsid && cfs.fstype == "btrfs"
                                }
                                _ => false,
                            };
                            if !same_btrfs_fs
                                || files_share_physical_extents(runner, &canon_path, &dup_path)
                            {
                                continue;
                            }
                        }

                        if options.dry_run {
                            if cross_dev {
                                summary.reflinks_created += 1;
                            } else {
                                summary.hardlinks_created += 1;
                            }
                            if reclaimed_inodes.len() >= max_records_in_ram
                                || reclaimed_inodes.insert((dup.dev, dup.ino))
                            {
                                summary.bytes_reclaimed =
                                    summary.bytes_reclaimed.saturating_add(dup.size);
                            }
                        } else {
                            seq += 1;
                            match replace_with_link_or_reflink(runner, &canon_path, &dup_path, seq)
                            {
                                Ok(LinkOutcome::Hardlinked) => {
                                    summary.hardlinks_created += 1;
                                    if reclaimed_inodes.len() >= max_records_in_ram
                                        || reclaimed_inodes.insert((dup.dev, dup.ino))
                                    {
                                        summary.bytes_reclaimed =
                                            summary.bytes_reclaimed.saturating_add(dup.size);
                                    }
                                }
                                Ok(LinkOutcome::Reflinked) => {
                                    summary.reflinks_created += 1;
                                    if reclaimed_inodes.len() >= max_records_in_ram
                                        || reclaimed_inodes.insert((dup.dev, dup.ino))
                                    {
                                        summary.bytes_reclaimed =
                                            summary.bytes_reclaimed.saturating_add(dup.size);
                                    }
                                }
                                Err(err) => summary.errors.push(err),
                            }
                        }
                    }
                }
            }

            // Liberar cachés por cubo `(size, MetaKey)` para mantener la RAM acotada.
            partial_cache.clear();
            sha_cache.clear();
        }
    }

    // 4. Restaurar inmutabilidad únicamente en los contenedores raíz (sin -R ni chmod -R a-w),
    // y restaurar propiedad `ro=true` en subvolúmenes Btrfs que originalmente eran read-only.
    protection_guard.restore_now();
    if !options.dry_run
        && (summary.hardlinks_created > 0
            || summary.reflinks_created > 0
            || summary.permissions_repaired > 0)
    {
        let log_path = options.log_dir.join(format!("backup_{task_id}.log"));
        if let Some(parent) = log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut f) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            use std::io::Write;
            let now = chrono::Local::now().format("%F %T");
            let msg = format!(
                "[{now}] [{task_id}] [DEDUP] Recuperación completada: {} permisos reparados, {} hardlinks, {} reflinks, {} bytes recuperados\n",
                summary.permissions_repaired,
                summary.hardlinks_created,
                summary.reflinks_created,
                summary.bytes_reclaimed
            );
            let _ = f.write_all(msg.as_bytes());
        }
    }

    summary
}

/// Ejecuta la reparación y deduplicación segura sobre todas las tareas encontradas.
pub fn deduplicate_backups(
    runner: &Runner,
    options: &DeduplicateOptions,
) -> NasResult<DeduplicateReport> {
    let roots = if options.roots.is_empty() {
        discover_backup_roots()
    } else {
        options.roots.clone()
    };

    let mut report = DeduplicateReport {
        dry_run: options.dry_run,
        ..Default::default()
    };

    for pair in &roots {
        let task_ids = collect_task_dirs(pair, options.task_filter.as_deref());
        for task_id in task_ids {
            let (pressure, overloaded) = live_pressure_probe();
            if pressure == MemoryPressure::Critical {
                std::thread::sleep(THROTTLE_PAUSE_CRITICAL);
            } else if overloaded {
                std::thread::sleep(THROTTLE_PAUSE_OVERLOADED);
            }
            let summary = deduplicate_task(runner, pair, &task_id, options);
            if summary.skipped_locked {
                report.tasks_skipped += 1;
            }
            report.total_hardlinks = report
                .total_hardlinks
                .saturating_add(summary.hardlinks_created);
            report.total_reflinks = report
                .total_reflinks
                .saturating_add(summary.reflinks_created);
            report.total_permissions_repaired = report
                .total_permissions_repaired
                .saturating_add(summary.permissions_repaired);
            report.total_bytes_reclaimed = report
                .total_bytes_reclaimed
                .saturating_add(summary.bytes_reclaimed);
            report.errors.extend(summary.errors.iter().cloned());
            report.tasks.push(summary);
        }
    }

    Ok(report)
}

/// Ejecuta la migración de reparación + deduplicación una sola vez de forma idempotente.
pub fn run_dedup_migration_if_needed(
    runner: &Runner,
    options: &MigrationOptions,
) -> NasResult<MigrationReport> {
    let marker = options.state_dir.join(DEDUP_MIGRATION_MARKER);
    let runners = repair_runners(runner, &options.dedup.runner_dir)?;

    if !options.force && marker.is_file() {
        return Ok(MigrationReport {
            already_completed: true,
            runners,
            dedup: None,
            marker_path: Some(marker.display().to_string()),
        });
    }

    let _migration_lock = if options.dedup.use_flock {
        let lock_path = options.dedup.lock_dir.join("nas-backup-dedup.lock");
        Some(TaskLock::acquire(&lock_path)?)
    } else {
        None
    };

    if !options.dedup.dry_run {
        let probe_path = options
            .dedup
            .roots
            .first()
            .map(|r| r.hist_root.as_path())
            .unwrap_or_else(|| Path::new("/srv/nas"));
        if probe_path.exists() {
            let health = crate::storage::check_path_storage_health(runner, probe_path);
            if !health.healthy {
                return Err(NasError::Denied(format!(
                    "migración de deduplicación abortada por salud de almacenamiento: {}",
                    health.detail
                )));
            }
        }
    }

    // Re-comprobar tras adquirir el bloqueo por si otra instancia acaba de completarla.
    if !options.force && marker.is_file() {
        return Ok(MigrationReport {
            already_completed: true,
            runners,
            dedup: None,
            marker_path: Some(marker.display().to_string()),
        });
    }

    let dedup = deduplicate_backups(runner, &options.dedup)?;
    let mut marker_written = None;

    if !options.dedup.dry_run
        && dedup.tasks_skipped == 0
        && dedup.errors.is_empty()
        && runners.errors.is_empty()
    {
        if let Some(parent) = marker.parent() {
            let _ = fs::create_dir_all(parent);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o755));
            }
        }
        let completed_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let payload = serde_json::json!({
            "completed_at_epoch": completed_at,
            "runners_updated": runners.updated,
            "total_hardlinks": dedup.total_hardlinks,
            "total_reflinks": dedup.total_reflinks,
            "total_permissions_repaired": dedup.total_permissions_repaired,
            "total_bytes_reclaimed": dedup.total_bytes_reclaimed,
        });
        if let Ok(json_txt) = serde_json::to_string_pretty(&payload) {
            if crate::helpers::samba::atomic_install_bytes(
                &marker,
                format!("{json_txt}\n").as_bytes(),
                0o644,
            )
            .is_ok()
            {
                marker_written = Some(marker.display().to_string());
            }
        }
    }

    Ok(MigrationReport {
        already_completed: false,
        runners,
        dedup: Some(dedup),
        marker_path: marker_written,
    })
}

#[cfg(test)]
mod tests;
