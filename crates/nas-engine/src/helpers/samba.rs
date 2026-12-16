//! Helper para aplicación atómica y validada de configuraciones de Samba.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nas_core::{NasError, NasResult};
use nas_exec::{CommandSpec, Runner};

/// Crea un archivo temporal `O_EXCL` en `dir` con permisos `mode`, escribe `bytes` y
/// sincroniza a disco (`sync_all`), devolviendo la ruta del temporal creado.
pub fn create_unique_temp_in_dir(
    dir: &Path,
    prefix: &str,
    bytes: &[u8],
    mode: u32,
) -> NasResult<std::path::PathBuf> {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    let mut tmp_path = None;
    let mut file = None;
    for attempt in 0..32u32 {
        let candidate = dir.join(format!(".{prefix}.tmp.{pid}.{nanos}.{attempt}"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode);
        }
        match opts.open(&candidate) {
            Ok(f) => {
                tmp_path = Some(candidate);
                file = Some(f);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(NasError::Denied(format!(
                    "no se pudo crear temporal atómico en {}: {e}",
                    dir.display()
                )));
            }
        }
    }

    let (Some(tmp), Some(mut f)) = (tmp_path, file) else {
        return Err(NasError::Denied(format!(
            "no se pudo asignar temporal atómico en {}",
            dir.display()
        )));
    };

    if let Err(e) = f.write_all(bytes).and_then(|()| f.sync_all()) {
        drop(f);
        let _ = std::fs::remove_file(&tmp);
        return Err(NasError::Denied(format!(
            "error al escribir temporal {}: {e}",
            tmp.display()
        )));
    }
    drop(f);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode));
    }

    Ok(tmp)
}

/// Escribe `bytes` en un temporal `O_EXCL` en el mismo directorio que `target`, sincroniza
/// a disco (`sync_all`) y reemplaza `target` mediante `rename` atómico POSIX.
pub fn atomic_install_bytes(target: &Path, bytes: &[u8], mode: u32) -> NasResult<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("/"));
    let base = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = create_unique_temp_in_dir(parent, base, bytes, mode)?;

    if let Err(e) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(NasError::Denied(format!(
            "error al reemplazar atómicamente {}: {e}",
            target.display()
        )));
    }

    if let Ok(dir) = std::fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

fn create_staged_root_temp(
    target: &Path,
    bytes: &[u8],
    mode: u32,
) -> NasResult<std::path::PathBuf> {
    let parent = target.parent().unwrap_or_else(|| Path::new("/"));
    let base = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    for attempt in 0..32u32 {
        let candidate = parent.join(format!(".{base}.tmp.{pid}.{nanos}.{attempt}"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode);
        }
        match opts.open(&candidate) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(bytes).and_then(|_| f.sync_all()) {
                    let _ = std::fs::remove_file(&candidate);
                    return Err(NasError::Denied(format!(
                        "fallo al escribir temporal de {}: {e}",
                        target.display()
                    )));
                }
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(NasError::Denied(format!(
                    "no se pudo crear temporal atómico para {}: {e}",
                    target.display()
                )));
            }
        }
    }
    Err(NasError::Denied(format!(
        "no se pudo reservar nombre temporal único para {}",
        target.display()
    )))
}

/// Aplica de forma atómica una configuración preparada en staging para Samba.
///
/// Valida la ruta (prefijo `/var/lib/nas/staging/smbconf_`), ausencia de `..`,
/// rechazo de symlinks y confinamiento `canonicalize`, copia a temporal `O_EXCL`
/// en `/etc/samba/`, valida ese temporal con `testparm -s`, respalda
/// `/etc/samba/smb.conf`, renombra atómicamente y recarga `smbd`.
pub fn apply_staged_samba(runner: &Runner, staged: &Path) -> NasResult<String> {
    let path_str = staged.to_string_lossy();
    if !path_str.starts_with("/var/lib/nas/staging/smbconf_") || path_str.contains("..") {
        return Err(NasError::Denied(format!(
            "ruta no permitida para configuración staged: {path_str}"
        )));
    }
    let meta = std::fs::symlink_metadata(staged)
        .map_err(|_| NasError::NotFound(format!("archivo staged no existe: {path_str}")))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(NasError::Denied(format!(
            "configuración staged debe ser un archivo regular (symlinks rechazados): {path_str}"
        )));
    }
    if meta.len() > 1024 * 1024 {
        return Err(NasError::Invalid(
            "configuración staged excede el tamaño máximo permitido (1 MiB)".into(),
        ));
    }

    let canon_root = std::fs::canonicalize("/var/lib/nas/staging")
        .map_err(|e| NasError::Denied(format!("no se pudo resolver staging de Samba: {e}")))?;
    let canon_staged = std::fs::canonicalize(staged)
        .map_err(|e| NasError::NotFound(format!("no se pudo resolver {path_str}: {e}")))?;
    if !canon_staged.starts_with(&canon_root) {
        return Err(NasError::Denied(format!(
            "configuración staged escapa del directorio permitido: {path_str}"
        )));
    }

    let staged_bytes = std::fs::read(&canon_staged)
        .map_err(|e| NasError::Denied(format!("no se pudo leer {path_str}: {e}")))?;

    let current_conf = Path::new("/etc/samba/smb.conf");
    let root_tmp = create_staged_root_temp(current_conf, &staged_bytes, 0o644)?;
    let root_tmp_str = root_tmp.to_string_lossy().to_string();

    // 1. Validar sintaxis con testparm sobre el temporal propiedad de root (sin TOCTOU)
    let test_out = runner.run(
        &CommandSpec::new("testparm")
            .args(["-s", &root_tmp_str])
            .timeout(Duration::from_secs(30)),
    );
    match test_out {
        Ok(out) if out.is_success() => {}
        Ok(out) => {
            let _ = std::fs::remove_file(&root_tmp);
            let err_msg = if out.stderr.is_empty() {
                out.stdout
            } else {
                out.stderr
            };
            return Err(NasError::Invalid(format!(
                "testparm rechazó la configuración: {err_msg}"
            )));
        }
        Err(err) => {
            let _ = std::fs::remove_file(&root_tmp);
            return Err(err);
        }
    }

    // 2. Respaldo preventivo del smb.conf actual (crítico: sin respaldo no se fija)
    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S").to_string();
    let backup_path = format!("/etc/samba/smb.conf.bak.{stamp}");
    let prev_bytes = if current_conf.exists() {
        let existing = match std::fs::read(current_conf) {
            Ok(bytes) => bytes,
            Err(e) => {
                let _ = std::fs::remove_file(&root_tmp);
                return Err(NasError::Denied(format!(
                    "no se pudo leer /etc/samba/smb.conf actual: {e}"
                )));
            }
        };
        if let Err(e) = atomic_install_bytes(Path::new(&backup_path), &existing, 0o644) {
            let _ = std::fs::remove_file(&root_tmp);
            return Err(e);
        }
        Some(existing)
    } else {
        None
    };

    // 3. Instalación atómica de la configuración validada mediante rename
    if let Err(e) = std::fs::rename(&root_tmp, current_conf) {
        let _ = std::fs::remove_file(&root_tmp);
        return Err(NasError::Denied(format!(
            "no se pudo reemplazar /etc/samba/smb.conf: {e}"
        )));
    }

    let _ = std::fs::remove_file(&canon_staged);

    // 4. Recarga de Samba con reversión automática si falla
    let reload = runner.run(
        &CommandSpec::new("systemctl")
            .args(["reload", "smbd"])
            .timeout(Duration::from_secs(30)),
    )?;
    if let Err(reload_err) = reload.ensure_success() {
        if let Some(prev) = prev_bytes {
            let _ = atomic_install_bytes(current_conf, &prev, 0o644);
        }
        return Err(reload_err);
    }

    Ok(format!("smb.conf aplicado (respaldo: {backup_path})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rechaza_rutas_fuera_de_staging() {
        let runner = Runner::new();
        let err = apply_staged_samba(&runner, Path::new("/tmp/smbconf_1234")).unwrap_err();
        assert!(err.to_string().contains("ruta no permitida"));
    }

    #[test]
    fn rechaza_rutas_con_salto_de_directorio() {
        let runner = Runner::new();
        let err = apply_staged_samba(
            &runner,
            Path::new("/var/lib/nas/staging/smbconf_../etc/passwd"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("ruta no permitida"));
    }

    #[test]
    fn rechaza_archivo_inexistente() {
        let runner = Runner::new();
        let err = apply_staged_samba(
            &runner,
            Path::new("/var/lib/nas/staging/smbconf_inexistente_99999"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("no existe"));
    }

    #[test]
    fn atomic_install_bytes_reemplaza_y_no_deja_temporales() {
        let dir = std::env::temp_dir().join(format!(
            "nas_samba_atomic_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let target = dir.join("smb.conf");
        std::fs::write(&target, b"[global]\nworkgroup = OLD\n").expect("seed");

        atomic_install_bytes(&target, b"[global]\nworkgroup = NEW\n", 0o644)
            .expect("atomic install");

        assert_eq!(
            std::fs::read_to_string(&target).expect("read"),
            "[global]\nworkgroup = NEW\n"
        );
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .expect("readdir")
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
