//! Explorador de archivos confinado al directorio de datos.
//!
//! Todas las rutas son relativas a la raíz (`/srv/nas`). Se rechazan rutas
//! absolutas, componentes `..` y enlaces simbólicos que escapen de la raíz.

mod stream;
mod trash;
mod util;
mod zip;

use std::path::{Component, Path, PathBuf};

use nas_core::{NasError, NasResult};
use serde::Serialize;

pub use stream::{
    parse_range, ByteRange, CleaningReaderStream, RangeError, ReaderStream, TempFile,
};
pub use trash::TrashEntry;
pub use util::{
    compute_real_dir_sizes, dir_size_recursive, dir_size_recursive_bounded, sanitize_filename,
    set_file_permissions,
};
use util::{entry_metadata, posix_tuple, set_dir_permissions};
pub use zip::{clean_stale_staging_files_in, free_and_total_bytes_at, ZIP_MAX_BYTES};

/// Entrada de un directorio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// Nombre del archivo o carpeta.
    pub name: String,
    /// Ruta relativa a la raíz.
    pub path: String,
    /// Indica si es un directorio.
    pub is_dir: bool,
    /// Tamaño en bytes (0 para directorios).
    pub size: u64,
    /// Fecha de modificación (segundos UNIX).
    pub modified: i64,
    /// Permisos (`mode`, `uid`, `gid`) ya extraídos del `stat()` inicial.
    #[serde(skip_serializing)]
    pub posix: Option<(u32, u32, u32)>,
}

/// Raíz confinada del explorador.
#[derive(Debug, Clone)]
pub struct FileRoot {
    root: PathBuf,
}

impl FileRoot {
    /// Crea la raíz y la canonicaliza.
    pub fn new(root: impl Into<PathBuf>) -> NasResult<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root).map_err(|e| NasError::io(&root, e))?;
        let canonical = std::fs::canonicalize(&root).map_err(|e| NasError::io(&root, e))?;
        Ok(Self { root: canonical })
    }

    /// Raíz canónica.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resuelve una ruta relativa sin permitir escapes.
    pub fn resolve(&self, relative: &str) -> NasResult<PathBuf> {
        let relative = relative.trim();
        if relative.starts_with('/') {
            return Err(NasError::Denied(
                "la ruta debe ser relativa al almacenamiento".to_string(),
            ));
        }
        let candidate = Path::new(relative);

        for component in candidate.components() {
            match component {
                Component::Normal(_) | Component::CurDir => {}
                Component::ParentDir => {
                    return Err(NasError::Denied(
                        "la ruta no puede contener '..'".to_string(),
                    ))
                }
                Component::RootDir | Component::Prefix(_) => {
                    return Err(NasError::Denied(
                        "la ruta debe ser relativa al almacenamiento".to_string(),
                    ))
                }
            }
        }

        let joined = if relative.is_empty() {
            self.root.clone()
        } else {
            // Rechazar cualquier enlace simbólico intra-raíz en los segmentos existentes.
            let mut cur = self.root.clone();
            for component in candidate.components() {
                if let Component::Normal(part) = component {
                    cur.push(part);
                    match std::fs::symlink_metadata(&cur) {
                        Ok(meta) if meta.file_type().is_symlink() => {
                            return Err(NasError::Denied(
                                "la ruta contiene un enlace simbólico no permitido".to_string(),
                            ));
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
            }
            self.root.join(relative)
        };

        // Canonicaliza el ancestro existente más cercano y recompone el resto,
        // de modo que se puedan crear rutas anidadas sin escapar de la raíz.
        // Usamos `symlink_metadata` para no saltar sobre enlaces simbólicos rotos.
        let mut existing = joined.clone();
        let mut remaining: Vec<std::ffi::OsString> = Vec::new();

        while std::fs::symlink_metadata(&existing).is_err() {
            let Some(name) = existing.file_name().map(|name| name.to_os_string()) else {
                break;
            };
            remaining.push(name);
            let Some(parent) = existing.parent() else {
                break;
            };
            existing = parent.to_path_buf();
        }

        let base = match std::fs::symlink_metadata(&existing) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    std::fs::canonicalize(&existing).map_err(|_| {
                        NasError::Denied(
                            "la ruta contiene un enlace simbólico roto o inaccesible".to_string(),
                        )
                    })?
                } else {
                    std::fs::canonicalize(&existing).map_err(|e| NasError::io(&existing, e))?
                }
            }
            Err(_) => self.root.clone(),
        };

        let mut resolved = base;
        for name in remaining.iter().rev() {
            resolved.push(name);
        }

        if resolved.starts_with(&self.root) {
            Ok(resolved)
        } else {
            Err(NasError::Denied(
                "la ruta escapa del almacenamiento confinado".to_string(),
            ))
        }
    }

    /// Determina si una ruta dentro de la raíz pertenece a un subsistema protegido de solo lectura
    /// (como respaldos históricos inmutables contra ransomware, registros o papelera interna).
    pub fn is_protected_path(&self, relative: &str) -> Option<&'static str> {
        let root_name = self.root.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if root_name == "BACKUPS_HISTORICOS" || root_name == "BACKUPS_PERMANENTES" {
            return Some("los respaldos (inmutables contra ransomware)");
        }
        if root_name == "LOGS_BACKUP" {
            return Some("los registros de respaldo del sistema");
        }
        if root_name == ".trash" {
            return Some("la papelera de reciclaje interna");
        }
        if root_name == ".nas_staging" {
            return Some("el área temporal interna (.nas_staging)");
        }
        if root_name == ".tmp_zip" {
            return Some("el área temporal de compresión (.tmp_zip)");
        }

        let clean = relative
            .trim_matches(['/', '\\'].as_ref())
            .replace('\\', "/");
        let comps: Vec<&str> = clean
            .split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();
        let protected_desc = |seg: &str| match seg {
            "BACKUPS_HISTORICOS" => Some("los respaldos históricos (inmutables contra ransomware)"),
            "BACKUPS_PERMANENTES" => {
                Some("los respaldos permanentes (inmutables contra ransomware)")
            }
            "LOGS_BACKUP" => Some("los registros de respaldo del sistema (LOGS_BACKUP)"),
            ".trash" => Some("la papelera de reciclaje interna (.trash)"),
            ".nas_staging" => Some("el área temporal interna (.nas_staging)"),
            ".tmp_zip" => Some("el área temporal de compresión (.tmp_zip)"),
            _ => None,
        };
        if let Some(first) = comps.first() {
            if let Some(desc) = protected_desc(first) {
                return Some(desc);
            }
            if *first == "unidades" {
                if comps.len() <= 2 {
                    return Some("el contenedor y raíces de unidades adicionales");
                }
                if let Some(third) = comps.get(2) {
                    if let Some(desc) = protected_desc(third) {
                        return Some(desc);
                    }
                }
            }
        }
        None
    }

    pub(crate) fn check_resolved_not_protected(
        &self,
        resolved: &Path,
        action: &str,
    ) -> NasResult<()> {
        let Ok(canon_rel) = resolved.strip_prefix(&self.root) else {
            return Err(NasError::Denied(format!(
                "operación denegada: ruta fuera de la raíz permitida ({action})"
            )));
        };
        if let Some(desc) = self.is_protected_path(&canon_rel.to_string_lossy()) {
            return Err(NasError::Denied(format!(
                "operación denegada: {desc} están protegidos contra {action}"
            )));
        }
        Ok(())
    }

    /// Determina si una ruta apunta a un directorio o temporal interno oculto
    /// (`.trash`, `.nas_staging`, `.tmp_zip`, `LOGS_BACKUP`, temporales de subida/ZIP).
    pub fn is_internal_hidden_path(&self, relative: &str) -> Option<&'static str> {
        let hidden_desc = |seg: &str| -> Option<&'static str> {
            match seg {
                ".trash" => Some("la papelera de reciclaje interna (.trash)"),
                ".nas_staging" => Some("el área temporal interna (.nas_staging)"),
                ".tmp_zip" => Some("el área temporal de compresión (.tmp_zip)"),
                "LOGS_BACKUP" => Some("los registros de respaldo del sistema (LOGS_BACKUP)"),
                ".freeze_meta.json" => Some("metadatos internos de congelación"),
                s if s.starts_with(".upload-")
                    || (s.starts_with("zip_") && s.ends_with(".tmp")) =>
                {
                    Some("archivos temporales internos")
                }
                _ => None,
            }
        };
        let root_name = self.root.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if let Some(desc) = hidden_desc(root_name) {
            return Some(desc);
        }
        let clean = relative
            .trim_matches(['/', '\\'].as_ref())
            .replace('\\', "/");
        for comp in clean.split('/').filter(|s| !s.is_empty() && *s != ".") {
            if let Some(desc) = hidden_desc(comp) {
                return Some(desc);
            }
        }
        None
    }

    /// Resuelve `relative` rechazando rutas o symlinks hacia áreas internas ocultas.
    pub fn resolve_readable(&self, relative: &str) -> NasResult<PathBuf> {
        if let Some(desc) = self.is_internal_hidden_path(relative) {
            return Err(NasError::Denied(format!(
                "acceso denegado: {desc} es un directorio interno protegido"
            )));
        }
        let resolved = self.resolve(relative)?;
        let Ok(canon_rel) = resolved.strip_prefix(&self.root) else {
            return Err(NasError::Denied(
                "acceso denegado: ruta fuera de la raíz permitida".into(),
            ));
        };
        if let Some(desc) = self.is_internal_hidden_path(&canon_rel.to_string_lossy()) {
            return Err(NasError::Denied(format!(
                "acceso denegado: {desc} es un directorio interno protegido"
            )));
        }
        Ok(resolved)
    }

    /// Lista el contenido de un directorio (ordenado: carpetas primero).
    pub fn list(&self, relative: &str) -> NasResult<Vec<Entry>> {
        let dir = self.resolve_readable(relative)?;
        if !dir.is_dir() {
            return Err(NasError::NotFound(format!(
                "no es un directorio: {relative}"
            )));
        }

        let mut entries = Vec::new();
        for item in std::fs::read_dir(&dir).map_err(|e| NasError::io(&dir, e))? {
            let item = item.map_err(|e| NasError::io(&dir, e))?;
            let name = item.file_name().to_string_lossy().to_string();
            if name == ".trash"
                || name == ".nas_staging"
                || name == ".tmp_zip"
                || name == "LOGS_BACKUP"
                || name.starts_with(".upload-")
                || (name.starts_with("zip_") && name.ends_with(".tmp"))
            {
                continue;
            }
            let metadata = entry_metadata(&item);
            let rel = if relative.is_empty() {
                name.clone()
            } else {
                format!("{relative}/{name}")
            };
            entries.push(Entry {
                name,
                path: rel,
                is_dir: metadata.0,
                size: metadata.1,
                modified: metadata.2,
                posix: metadata.3,
            });
        }

        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
        Ok(entries)
    }

    /// Busca archivos y carpetas de forma recursiva bajo `relative` sin seguir symlinks.
    pub fn search(
        &self,
        relative: &str,
        query: &str,
        max_results: usize,
        max_visited: usize,
        timeout: std::time::Duration,
    ) -> NasResult<(Vec<Entry>, bool)> {
        let start_dir = self.resolve_readable(relative)?;
        if !start_dir.is_dir() {
            return Err(NasError::NotFound(format!(
                "no es un directorio: {relative}"
            )));
        }

        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Ok((Vec::new(), false));
        }

        let base_rel = relative.trim_matches('/').to_string();
        let started = std::time::Instant::now();
        let mut queue = std::collections::VecDeque::new();
        queue.push_back((start_dir, base_rel));

        let mut results = Vec::new();
        let mut visited = 0usize;
        let mut truncated = false;

        while let Some((dir, rel_prefix)) = queue.pop_front() {
            if started.elapsed() >= timeout
                || visited >= max_visited
                || results.len() >= max_results
            {
                truncated = true;
                break;
            }
            let Ok(iter) = std::fs::read_dir(&dir) else {
                continue;
            };
            for item in iter.flatten() {
                if started.elapsed() >= timeout
                    || visited >= max_visited
                    || results.len() >= max_results
                {
                    truncated = true;
                    break;
                }
                let name = item.file_name().to_string_lossy().to_string();
                if name == ".trash"
                    || name == ".nas_staging"
                    || name == ".tmp_zip"
                    || name == "LOGS_BACKUP"
                    || name == ".freeze_meta.json"
                    || name.starts_with(".upload-")
                    || (name.starts_with("zip_") && name.ends_with(".tmp"))
                {
                    continue;
                }
                let full_path = item.path();
                let Ok(meta) = std::fs::symlink_metadata(&full_path) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                visited += 1;
                let is_dir = meta.is_dir();
                let rel = if rel_prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{rel_prefix}/{name}")
                };

                if name.to_lowercase().contains(&needle) {
                    let modified = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_secs() as i64);
                    let size = if is_dir { 0 } else { meta.len() };
                    results.push(Entry {
                        name,
                        path: rel.clone(),
                        is_dir,
                        size,
                        modified,
                        posix: posix_tuple(&meta),
                    });
                }

                if is_dir {
                    queue.push_back((full_path, rel));
                }
            }
        }

        results.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
        Ok((results, truncated))
    }

    /// Crea un directorio (y sus padres) con permisos de grupo Samba (`2770`).
    pub fn mkdir(&self, relative: &str) -> NasResult<PathBuf> {
        if let Some(desc) = self.is_protected_path(relative) {
            return Err(NasError::Denied(format!(
                "operación denegada: {desc} están protegidos contra escritura"
            )));
        }
        let path = self.resolve(relative)?;
        self.check_resolved_not_protected(&path, "escritura")?;
        std::fs::create_dir_all(&path).map_err(|e| NasError::io(&path, e))?;
        set_dir_permissions(&path);
        Ok(path)
    }

    /// Renombra o mueve un elemento dentro de la raíz.
    pub fn rename(&self, from: &str, to: &str) -> NasResult<PathBuf> {
        if let Some(desc) = self.is_protected_path(from) {
            return Err(NasError::Denied(format!(
                "operación denegada: {desc} están protegidos contra escritura e inmutables (chattr +i); no se pueden renombrar ni mover"
            )));
        }
        if let Some(desc) = self.is_protected_path(to) {
            return Err(NasError::Denied(format!(
                "operación denegada: {desc} están protegidos contra escritura; no admiten modificaciones"
            )));
        }
        let source = self.resolve(from)?;
        let target = self.resolve(to)?;
        self.check_resolved_not_protected(&source, "modificaciones")?;
        self.check_resolved_not_protected(&target, "modificaciones")?;
        if source == self.root || target == self.root {
            return Err(NasError::Denied("no se puede mover la raíz".into()));
        }
        if !source.exists() {
            return Err(NasError::NotFound(format!("no existe: {from}")));
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| NasError::io(parent, e))?;
        }
        std::fs::rename(&source, &target).map_err(|e| {
            if e.raw_os_error() == Some(1) {
                NasError::Denied(format!(
                    "operación no permitida (EPERM): el elemento '{from}' o su contenedor es inmutable o de solo lectura"
                ))
            } else if e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(13) {
                NasError::Denied(format!(
                    "permiso denegado: el servicio web no tiene permisos suficientes para renombrar o mover '{from}'"
                ))
            } else {
                NasError::io(&source, e)
            }
        })?;
        Ok(target)
    }

    /// Elimina definitivamente un archivo o carpeta sin pasar por la papelera.
    pub fn delete_permanent(&self, relative: &str) -> NasResult<()> {
        if let Some(desc) = self.is_protected_path(relative) {
            return Err(NasError::Denied(format!(
                "operación denegada: {desc} están protegidos contra escritura e inmutables (chattr +i); no se pueden eliminar definitivamente desde el explorador. Para gestionar o depurar copias de seguridad, utilice el módulo Respaldos"
            )));
        }
        let target = self.resolve(relative)?;
        self.check_resolved_not_protected(&target, "eliminación")?;
        if target == self.root {
            return Err(NasError::Denied("no se puede eliminar la raíz".into()));
        }
        if !target.exists() {
            return Err(NasError::NotFound(format!("no existe: {relative}")));
        }
        if target.is_dir() {
            std::fs::remove_dir_all(&target).map_err(|e| {
                if e.raw_os_error() == Some(1) {
                    NasError::Denied(format!(
                        "operación no permitida (EPERM): el directorio '{relative}' es inmutable o de solo lectura"
                    ))
                } else if e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(13) {
                    NasError::Denied(format!(
                        "permiso denegado: el servicio web no tiene permisos suficientes para eliminar '{relative}'"
                    ))
                } else {
                    NasError::io(&target, e)
                }
            })
        } else {
            std::fs::remove_file(&target).map_err(|e| {
                if e.raw_os_error() == Some(1) {
                    NasError::Denied(format!(
                        "operación no permitida (EPERM): el archivo '{relative}' es inmutable o de solo lectura"
                    ))
                } else if e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(13) {
                    NasError::Denied(format!(
                        "permiso denegado: el servicio web no tiene permisos suficientes para eliminar '{relative}'"
                    ))
                } else {
                    NasError::io(&target, e)
                }
            })
        }
    }

    /// Resuelve y valida que la ruta corresponda a un archivo regular existente confinado.
    pub fn resolve_file(&self, relative: &str) -> NasResult<(PathBuf, u64)> {
        let path = self.resolve_readable(relative)?;
        let metadata = std::fs::metadata(&path).map_err(|e| NasError::io(&path, e))?;
        if !metadata.is_file() {
            return Err(NasError::Invalid(format!("no es un archivo: {relative}")));
        }
        Ok((path, metadata.len()))
    }

    /// Lee un archivo con límite de tamaño.
    pub fn read(&self, relative: &str, max_bytes: u64) -> NasResult<Vec<u8>> {
        let path = self.resolve_readable(relative)?;
        let metadata = std::fs::metadata(&path).map_err(|e| NasError::io(&path, e))?;
        if !metadata.is_file() {
            return Err(NasError::Invalid(format!("no es un archivo: {relative}")));
        }
        if metadata.len() > max_bytes {
            return Err(NasError::Denied(format!(
                "el archivo supera el límite de {max_bytes} bytes"
            )));
        }
        std::fs::read(&path).map_err(|e| NasError::io(&path, e))
    }

    /// Directorio validado para recibir una subida.
    pub fn resolve_dir(&self, relative: &str) -> NasResult<PathBuf> {
        if let Some(desc) = self.is_protected_path(relative) {
            return Err(NasError::Denied(format!(
                "operación denegada: {desc} están protegidos contra escritura y subidas"
            )));
        }
        let dir = self.resolve(relative)?;
        self.check_resolved_not_protected(&dir, "escritura y subidas")?;
        if !dir.is_dir() {
            return Err(NasError::NotFound(format!(
                "no es un directorio: {relative}"
            )));
        }
        Ok(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::{sanitize_filename, FileRoot};

    struct TestFileRoot(FileRoot);

    impl std::ops::Deref for TestFileRoot {
        type Target = FileRoot;

        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl Drop for TestFileRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.root());
        }
    }

    fn unique_root(tag: &str) -> TestFileRoot {
        let dir = std::env::temp_dir().join(format!(
            "nas-files-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        TestFileRoot(FileRoot::new(dir).expect("root"))
    }

    #[test]
    fn rechaza_rutas_con_parent_dir() {
        let root = unique_root("traversal");
        assert!(root.resolve("../etc/passwd").is_err());
        assert!(root.resolve("docs/../../etc").is_err());
        assert!(root.resolve("/etc/passwd").is_err());
        assert!(root.resolve("docs/../ok").is_err());
        assert!(root.resolve("").is_ok());
        let _ = std::fs::remove_dir_all(root.root());
    }

    #[test]
    fn confina_al_directorio_raiz() {
        let root = unique_root("confinado");
        root.mkdir("SISTEMAS/2026").expect("mkdir");
        let resolved = root.resolve("SISTEMAS/2026").expect("ruta");
        assert!(resolved.starts_with(root.root()));
        let _ = std::fs::remove_dir_all(root.root());
    }

    #[test]
    fn lista_ordenando_carpetas_primero() {
        let root = unique_root("listado");
        root.mkdir("carpeta").expect("mkdir");
        std::fs::write(root.root().join("carpeta/archivo.txt"), b"123456").expect("write");
        std::fs::write(root.root().join("b.txt"), b"hola").expect("write");
        std::fs::write(root.root().join("a.txt"), b"mundo").expect("write");

        let entries = root.list("").expect("list");
        assert_eq!(entries[0].name, "carpeta");
        assert!(entries[0].is_dir);
        assert_eq!(entries[0].size, 6);
        assert_eq!(entries[1].name, "a.txt");
        assert_eq!(entries[1].size, 5);
        assert_eq!(entries[2].name, "b.txt");
        let _ = std::fs::remove_dir_all(root.root());
    }

    #[test]
    fn omite_recorrido_recursivo_en_subarboles_de_respaldo() {
        let root = unique_root("omision-pesados");
        root.mkdir("NORMAL").expect("mkdir");
        std::fs::write(root.root().join("NORMAL/doc.txt"), b"12345").expect("write");
        let hist = root.root().join("BACKUPS_HISTORICOS/t1/snapshot_1");
        std::fs::create_dir_all(&hist).expect("mkdir hist");
        std::fs::write(hist.join("blob.bin"), vec![1u8; 4096]).expect("write hist");

        let entries = root.list("").expect("list");
        let normal = entries.iter().find(|e| e.name == "NORMAL").expect("normal");
        let backups = entries
            .iter()
            .find(|e| e.name == "BACKUPS_HISTORICOS")
            .expect("backups");
        assert_eq!(normal.size, 5);
        assert_eq!(backups.size, 0);
        let _ = std::fs::remove_dir_all(root.root());
    }

    #[test]
    fn renombra_y_envia_a_papelera() {
        let root = unique_root("operaciones");
        std::fs::write(root.root().join("original.txt"), b"x").expect("write");

        let moved = root
            .rename("original.txt", "renombrado.txt")
            .expect("rename");
        assert!(moved.exists());

        let trashed = root.trash("renombrado.txt").expect("trash");
        assert!(trashed.exists());
        assert!(trashed.starts_with(root.root().join(".trash")));
        assert!(!root.root().join("renombrado.txt").exists());
        assert!(root.list("").expect("list").is_empty());

        let _ = std::fs::remove_dir_all(root.root());
    }

    #[test]
    fn rechaza_eliminar_la_raiz() {
        let root = unique_root("raiz");
        assert!(root.trash("").is_err());
        let _ = std::fs::remove_dir_all(root.root());
    }

    #[test]
    fn papelera_privilegiada_no_se_elimina_ni_restaura_desde_la_web() {
        let root = unique_root("papelera-priv");
        std::fs::write(root.root().join("secreto.txt"), b"x").expect("write");
        let trashed = root.trash("secreto.txt").expect("trash");
        let id = trashed
            .file_name()
            .and_then(|n| n.to_str())
            .expect("id")
            .to_string();
        let meta_dir = root.root().join(".trash").join(".meta");
        std::fs::create_dir_all(&meta_dir).expect("meta dir");
        std::fs::write(
            meta_dir.join(&id),
            r#"{"original_path":"secreto.txt","filename":"secreto.txt","privileged":true}"#,
        )
        .expect("meta");

        assert!(root.delete_trash(&id).is_err());
        assert!(root.restore_trash(&id).is_err());
        assert!(trashed.exists(), "el elemento privilegiado debe permanecer");

        // Uso legítimo: un elemento normal sí puede restaurarse.
        std::fs::write(root.root().join("normal.txt"), b"y").expect("write");
        let normal = root.trash("normal.txt").expect("trash normal");
        let normal_id = normal
            .file_name()
            .and_then(|n| n.to_str())
            .expect("id")
            .to_string();
        assert!(root.restore_trash(&normal_id).is_ok());
        let _ = std::fs::remove_dir_all(root.root());
    }

    #[test]
    fn lee_con_limite_de_tamano() {
        let root = unique_root("lectura");
        std::fs::write(root.root().join("grande.bin"), vec![0u8; 2048]).expect("write");

        assert!(root.read("grande.bin", 1024).is_err());
        assert_eq!(root.read("grande.bin", 4096).expect("lectura").len(), 2048);
        let _ = std::fs::remove_dir_all(root.root());
    }

    #[test]
    fn sanea_nombres_de_subida() {
        assert!(sanitize_filename("informe.pdf").is_ok());
        assert!(sanitize_filename("../../etc/passwd").is_err());
        assert!(sanitize_filename("carpeta/archivo.txt").is_err());
        assert!(sanitize_filename("..").is_err());
        assert!(sanitize_filename("").is_err());
    }

    #[tokio::test]
    async fn resuelve_archivo_y_hace_streaming() {
        use http_body_util::BodyExt;

        let root = unique_root("stream");
        std::fs::write(
            root.root().join("video.mp4"),
            b"contenido de video de prueba",
        )
        .expect("write");

        let (path, size) = root.resolve_file("video.mp4").expect("resolve_file");
        assert_eq!(size, 28);
        assert!(root.resolve_file("inexistente.bin").is_err());
        assert!(root.resolve_file("").is_err());

        let file = tokio::fs::File::open(&path).await.expect("open");
        let stream = super::ReaderStream::with_capacity(file, 8);
        let body = axum::body::Body::from_stream(stream);
        let collected = body.collect().await.expect("collect").to_bytes();
        assert_eq!(&collected[..], b"contenido de video de prueba");

        let _ = std::fs::remove_dir_all(root.root());
    }

    #[cfg(unix)]
    #[test]
    fn rechaza_enlaces_simbolicos_rotos_o_externos() {
        let root = unique_root("symlinks");
        let dangling = root.root().join("roto");
        std::os::unix::fs::symlink("/tmp/destino_inexistente_nas_test", &dangling)
            .expect("symlink");
        assert!(
            root.resolve("roto").is_err(),
            "symlink roto debe rechazarse"
        );
        assert!(
            root.resolve("roto/subarchivo.txt").is_err(),
            "ruta bajo symlink roto debe rechazarse"
        );

        let external = root.root().join("externo");
        std::os::unix::fs::symlink("/etc", &external).expect("symlink externo");
        assert!(
            root.resolve("externo/passwd").is_err(),
            "symlink fuera de la raíz debe rechazarse"
        );

        std::fs::create_dir_all(root.root().join(".trash/.meta")).expect("mkdir .trash");
        let internal_link = root.root().join("atajo_trash");
        std::os::unix::fs::symlink(root.root().join(".trash"), &internal_link).expect("symlink");
        assert!(root.resolve_dir("atajo_trash/.meta").is_err());
        assert!(root.write("atajo_trash/evil.txt", "x").is_err());
        assert!(root.mkdir("atajo_trash/sub").is_err());
        assert!(root.trash("atajo_trash/.meta").is_err());
        assert!(root.delete_permanent("atajo_trash/.meta").is_err());

        std::fs::create_dir_all(root.root().join("compartida/carpeta_real")).expect("mkdir real");
        std::fs::write(root.root().join("compartida/carpeta_real/doc.txt"), b"ok").expect("write");
        let intra_link = root.root().join("compartida/atajo_local");
        std::os::unix::fs::symlink(root.root().join("compartida/carpeta_real"), &intra_link)
            .expect("intra symlink");
        assert!(root.resolve("compartida/atajo_local").is_err());
        assert!(root.resolve("compartida/atajo_local/doc.txt").is_err());
        assert!(root.write("compartida/atajo_local/evil.txt", "x").is_err());
        assert!(root
            .rename("compartida/atajo_local/doc.txt", "compartida/movido.txt")
            .is_err());
        assert!(root.trash("compartida/atajo_local/doc.txt").is_err());
        assert!(root.delete_permanent("compartida/atajo_local").is_err());
        assert!(root.resolve("compartida/carpeta_real/doc.txt").is_ok());

        assert!(root.is_protected_path(".tmp_zip").is_some());
        assert!(root.is_protected_path(".tmp_zip/a.zip").is_some());
        assert!(root.is_protected_path("unidades").is_some());
        assert!(root.is_protected_path("unidades/disco1").is_some());
        assert!(root
            .is_protected_path("unidades/disco1/compartida")
            .is_none());
        assert!(root
            .is_protected_path("unidades/disco1/BACKUPS_HISTORICOS")
            .is_some());

        let _ = std::fs::remove_dir_all(root.root());
    }

    #[test]
    fn resolve_readable_bloquea_rutas_internas_y_permite_backups() {
        let root = unique_root("readable-internal");
        std::fs::create_dir_all(root.root().join(".trash/.meta")).expect("trash");
        std::fs::create_dir_all(root.root().join(".nas_staging")).expect("staging");
        std::fs::create_dir_all(root.root().join(".tmp_zip")).expect("tmp_zip");
        std::fs::create_dir_all(root.root().join("LOGS_BACKUP")).expect("logs");
        std::fs::create_dir_all(root.root().join("BACKUPS_HISTORICOS/tarea1")).expect("bkp");
        std::fs::write(root.root().join(".trash/.meta/meta.json"), "{}").expect("write");
        std::fs::write(root.root().join("LOGS_BACKUP/run.log"), "ok").expect("write");
        std::fs::write(root.root().join(".freeze_meta.json"), "{}").expect("write");
        std::fs::write(
            root.root().join("BACKUPS_HISTORICOS/tarea1/doc.txt"),
            "hola",
        )
        .expect("write");

        for blocked in [
            ".trash",
            ".trash/.meta/meta.json",
            ".nas_staging",
            ".tmp_zip",
            "LOGS_BACKUP",
            "LOGS_BACKUP/run.log",
            ".freeze_meta.json",
            ".upload-tmp-1",
            "zip_123.tmp",
        ] {
            assert!(
                root.resolve_readable(blocked).is_err(),
                "resolve_readable debe bloquear {blocked}"
            );
            assert!(root.list(blocked).is_err(), "list debe bloquear {blocked}");
            assert!(
                root.read(blocked, 1024).is_err(),
                "read debe bloquear {blocked}"
            );
        }

        assert!(root.resolve_readable("BACKUPS_HISTORICOS/tarea1").is_ok());
        assert!(root.list("BACKUPS_HISTORICOS/tarea1").is_ok());
        assert_eq!(
            root.read("BACKUPS_HISTORICOS/tarea1/doc.txt", 1024)
                .expect("read bkp"),
            b"hola"
        );
        let (hits, _) = root
            .search("", "meta", 20, 1000, std::time::Duration::from_secs(2))
            .expect("search");
        assert!(
            hits.is_empty(),
            "search no debe exponer archivos internos: {hits:?}"
        );

        let _ = std::fs::remove_dir_all(root.root());
    }
}
