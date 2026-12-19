//! Utilidades compartidas de sistema de archivos para helpers `root`:
//! creación atómica `O_EXCL`, instalación por `rename`, rechazo de symlinks en ancestros
//! y aislamiento del directorio de estado privilegiado.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nas_core::{NasError, NasResult};
use nas_exec::{CommandSpec, Runner};

/// Directorio aislado controlado por `root` para estado privilegiado de red, auditoría y paquetes.
///
/// En producción (`/var/lib/nas`) usa `/var/lib/nas-root`, fuera del árbol propiedad de `nas-web`.
pub fn privileged_state_dir(state_dir: &Path) -> PathBuf {
    if state_dir == Path::new("/var/lib/nas") {
        PathBuf::from("/var/lib/nas-root")
    } else {
        state_dir.join("root-state")
    }
}

/// Garantiza que el directorio privilegiado existe sin symlinks y con permisos `0755`.
pub fn ensure_privileged_dir(state_dir: &Path) -> NasResult<PathBuf> {
    let dir = privileged_state_dir(state_dir);
    reject_symlink_with_ancestors(&dir)?;
    std::fs::create_dir_all(&dir).map_err(|e| NasError::io(&dir, e))?;
    reject_symlink_with_ancestors(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let needs_chmod = std::fs::symlink_metadata(&dir)
            .map(|m| !m.file_type().is_symlink() && (m.permissions().mode() & 0o777) != 0o755)
            .unwrap_or(false);
        if needs_chmod {
            reject_symlink_with_ancestors(&dir)?;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| NasError::io(&dir, e))?;
        }
    }
    Ok(dir)
}

/// Rechaza symlinks tanto en la ruta objetivo como en cualquiera de sus ancestros existentes.
pub fn reject_symlink_with_ancestors(path: &Path) -> NasResult<()> {
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() || ancestor == Path::new("/") {
            break;
        }
        if let Ok(meta) = std::fs::symlink_metadata(ancestor) {
            if meta.file_type().is_symlink() {
                return Err(NasError::Denied(format!(
                    "se rechaza enlace simbólico en ruta crítica: {}",
                    ancestor.display()
                )));
            }
        }
    }
    if let Some(parent) = path.parent() {
        if parent.exists() {
            let canon = std::fs::canonicalize(parent).map_err(|e| NasError::io(parent, e))?;
            if canon != parent {
                return Err(NasError::Denied(format!(
                    "ruta padre no canónica (posible symlink): {}",
                    parent.display()
                )));
            }
        }
    }
    Ok(())
}

/// Crea un archivo temporal `O_EXCL` en `dir` con permisos `mode`, escribe `bytes` y
/// sincroniza a disco (`sync_all`), devolviendo la ruta del temporal creado.
pub fn create_unique_temp_in_dir(
    dir: &Path,
    prefix: &str,
    bytes: &[u8],
    mode: u32,
) -> NasResult<PathBuf> {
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

    if let Err(e) = f.write_all(bytes).and_then(|()| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        }
        f.sync_all()
    }) {
        drop(f);
        let _ = std::fs::remove_file(&tmp);
        return Err(NasError::Denied(format!(
            "error al escribir temporal {}: {e}",
            tmp.display()
        )));
    }
    drop(f);

    Ok(tmp)
}

/// Escribe `bytes` en un temporal `O_EXCL` en el mismo directorio que `target`, sincroniza
/// a disco (`sync_all`) y reemplaza `target` mediante `rename` atómico POSIX.
pub fn atomic_install_bytes(target: &Path, bytes: &[u8], mode: u32) -> NasResult<()> {
    reject_symlink_with_ancestors(target)?;
    let parent = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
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

/// Determina si un archivo estilo `/etc/ufw/ufw.conf` declara `ENABLED=yes`.
pub fn parse_ufw_conf_enabled(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|raw| {
        raw.lines().any(|line| {
            line.split_once('=').is_some_and(|(k, v)| {
                k.trim().eq_ignore_ascii_case("ENABLED") && v.trim().eq_ignore_ascii_case("yes")
            })
        })
    })
}

/// Evalúa en una sola invocación `systemctl is-active` el estado de múltiples unidades.
pub fn systemctl_active_batch(runner: &Runner, units: &[&str]) -> Vec<bool> {
    if units.is_empty() {
        return Vec::new();
    }
    let parsed = runner
        .run(
            &CommandSpec::new("systemctl")
                .arg("is-active")
                .args(units.iter().copied())
                .timeout(Duration::from_secs(5)),
        )
        .map(|o| {
            o.stdout
                .lines()
                .map(|l| l.trim() == "active")
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    (0..units.len())
        .map(|idx| parsed.get(idx).copied().unwrap_or(false))
        .collect()
}

/// Indica si una unidad systemd transitoria se encuentra `active` o `activating`.
pub fn systemd_unit_is_running(runner: &Runner, unit_name: &str) -> bool {
    let unit_service = if unit_name.ends_with(".service") {
        unit_name.to_string()
    } else {
        format!("{unit_name}.service")
    };
    runner
        .run(
            &CommandSpec::new("systemctl")
                .args(["is-active", &unit_service])
                .timeout(Duration::from_secs(5)),
        )
        .map(|o| matches!(o.stdout.trim(), "active" | "activating"))
        .unwrap_or(false)
}

/// Lanza un worker de `/usr/local/bin/nas helper ...` aislado en una unidad `systemd-run` con límites cgroup.
pub fn launch_cgroup_helper_unit(
    runner: &Runner,
    unit_name: &str,
    helper_args: &[&str],
) -> NasResult<nas_exec::CommandOutput> {
    let unit_service = if unit_name.ends_with(".service") {
        unit_name.to_string()
    } else {
        format!("{unit_name}.service")
    };
    let _ = runner.run(
        &CommandSpec::new("systemctl")
            .args(["reset-failed", &unit_service])
            .timeout(Duration::from_secs(5)),
    );
    let mut args = vec![
        "--unit",
        unit_name,
        "--collect",
        "--property=Nice=19",
        "--property=IOSchedulingClass=idle",
        "--property=IOWeight=10",
        "--property=MemoryHigh=256M",
        "--property=MemoryMax=512M",
        "--property=TasksMax=64",
        "--setenv=NAS_ESCAPED=1",
        "/usr/local/bin/nas",
        "helper",
    ];
    args.extend_from_slice(helper_args);
    runner.run(
        &CommandSpec::new("/usr/bin/systemd-run")
            .args(args)
            .timeout(Duration::from_secs(20)),
    )
}

/// Indica si la salida de `lsattr -d` reporta el atributo inmutable (`+i`).
pub fn parse_lsattr_has_immutable(stdout: &str) -> bool {
    stdout.lines().any(|line| {
        line.split_whitespace()
            .next()
            .is_some_and(|flags| flags.contains('i'))
    })
}

/// Consulta mediante `lsattr -d` si un archivo o directorio tiene atributo `+i`.
pub fn has_immutable_flag(runner: &Runner, path: &Path) -> bool {
    let Ok(out) = runner.run(
        &CommandSpec::new("lsattr")
            .args(["-d", "--", &path.to_string_lossy()])
            .timeout(Duration::from_secs(5)),
    ) else {
        return false;
    };
    out.is_success() && parse_lsattr_has_immutable(&out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn temp_fs_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("nas-fs-{name}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn atomic_install_preserva_permisos_y_rechaza_symlink() {
        let dir = temp_fs_dir("atomic");
        let target = dir.join("conf.txt");
        atomic_install_bytes(&target, b"hola\n", 0o600).expect("instalacion inicial");
        #[cfg(unix)]
        assert_eq!(
            std::fs::metadata(&target)
                .expect("meta")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        #[cfg(unix)]
        {
            let link = dir.join("link.txt");
            std::os::unix::fs::symlink(&target, &link).expect("symlink");
            let err = atomic_install_bytes(&link, b"x", 0o600).unwrap_err();
            assert!(err.to_string().contains("enlace simbólico"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parsea_ufw_conf_y_systemctl_multi_unidad() {
        let dir = temp_fs_dir("ufw");
        let conf = dir.join("ufw.conf");
        std::fs::write(&conf, "# comentario\nENABLED = yes\n").expect("ufw");
        assert!(parse_ufw_conf_enabled(&conf));
        std::fs::write(&conf, "ENABLED=no\n").expect("ufw no");
        assert!(!parse_ufw_conf_enabled(&conf));
        let _ = std::fs::remove_dir_all(&dir);

        let runner = Runner::new();
        let states =
            systemctl_active_batch(&runner, &["systemd-journald", "nas-unidad-inexistente-xyz"]);
        assert_eq!(states.len(), 2);
        assert!(!states[1]);
    }
}
