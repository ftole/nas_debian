//! Detección rotacional (sysfs/lsblk) y salud preventiva S.M.A.R.T. / solo lectura.

use std::collections::HashSet;
use std::path::Path;

use nas_exec::{CommandSpec, Runner, SudoMode};
use serde::{Deserialize, Serialize};

use super::parsers::{mount_source_from_proc_mounts, path_is_mounted_readonly};
use super::pools::{findmnt_value, resolve_target_device};
use super::write_cache::is_euid_root;
use super::{clean_block_source, is_valid_device, parent_disk};

/// Interpreta una bandera booleana de rotación (`0`/`1`, `true`/`false`, `yes`/`no`).
pub fn parse_rotational_flag(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" => Some(true),
        "0" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn resolve_sysfs_rotational(
    sys_root: &Path,
    dev_name: &str,
    visited: &mut HashSet<String>,
    depth: usize,
) -> Option<bool> {
    if depth >= 8 || dev_name.is_empty() || !visited.insert(dev_name.to_string()) {
        return None;
    }

    // 1. Dispositivos apilados (LVM, dm-crypt, MD RAID): recorrer `/sys/.../slaves/*`.
    let mut saw_stacked_slaves = false;
    for slaves_dir in [
        sys_root.join("class/block").join(dev_name).join("slaves"),
        sys_root.join("block").join(dev_name).join("slaves"),
    ] {
        if let Ok(entries) = std::fs::read_dir(&slaves_dir) {
            let mut saw_slave = false;
            let mut any_non_rotational = false;
            for entry in entries.flatten() {
                saw_slave = true;
                saw_stacked_slaves = true;
                let slave_name = entry.file_name().to_string_lossy().to_string();
                match resolve_sysfs_rotational(sys_root, &slave_name, visited, depth + 1) {
                    Some(true) => return Some(true),
                    Some(false) => any_non_rotational = true,
                    None => {}
                }
            }
            if saw_slave && any_non_rotational {
                return Some(false);
            }
        }
    }

    // En `dm-*` / `md*` con esclavos reales cuyo `queue/rotational` no pudo leerse,
    // no confiar en `dm-*/queue/rotational` porque el kernel lo deja en `1` por defecto.
    if saw_stacked_slaves && (dev_name.starts_with("dm-") || dev_name.starts_with("md")) {
        return None;
    }

    // 2. Cola directa del dispositivo en sysfs (`queue/rotational`).
    for rota_path in [
        sys_root
            .join("class/block")
            .join(dev_name)
            .join("queue/rotational"),
        sys_root
            .join("block")
            .join(dev_name)
            .join("queue/rotational"),
    ] {
        if let Ok(raw) = std::fs::read_to_string(&rota_path) {
            if let Some(flag) = parse_rotational_flag(&raw) {
                return Some(flag);
            }
        }
    }

    // 3. Partición: resolver hacia el disco padre mediante enlace sysfs o nombre de partición.
    let class_entry = sys_root.join("class/block").join(dev_name);
    if let Ok(canon) = std::fs::canonicalize(&class_entry) {
        if let Some(parent_name) = canon
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
        {
            if parent_name != dev_name && parent_name != "block" {
                if let Some(flag) =
                    resolve_sysfs_rotational(sys_root, parent_name, visited, depth + 1)
                {
                    return Some(flag);
                }
            }
        }
    }

    if let Some(parent_name) = parent_disk(dev_name) {
        if parent_name != dev_name {
            if let Some(flag) = resolve_sysfs_rotational(sys_root, &parent_name, visited, depth + 1)
            {
                return Some(flag);
            }
        }
    }

    None
}

/// Detecta si un dispositivo de bloque es rotacional recorriendo `slaves/*` en un árbol sysfs.
pub fn detect_rotational_in_sysfs(sys_root: &Path, device_or_name: &str) -> Option<bool> {
    let trimmed = clean_block_source(device_or_name);
    if trimmed.is_empty() {
        return None;
    }

    let resolved = if sys_root == Path::new("/sys") && trimmed.starts_with("/dev/") {
        std::fs::canonicalize(trimmed)
            .ok()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| trimmed.to_string())
    } else {
        trimmed.to_string()
    };

    let dev_name = resolved
        .trim_start_matches("/dev/")
        .trim_end_matches('/')
        .to_string();
    let mut visited = HashSet::new();
    if let Some(flag) = resolve_sysfs_rotational(sys_root, &dev_name, &mut visited, 0) {
        return Some(flag);
    }

    if let Some(last) = dev_name.rsplit('/').next().filter(|s| *s != dev_name) {
        let mut visited_last = HashSet::new();
        if let Some(flag) = resolve_sysfs_rotational(sys_root, last, &mut visited_last, 0) {
            return Some(flag);
        }
    }

    if dev_name.contains('/') {
        let sysfs_bang = dev_name.replace('/', "!");
        let mut visited_bang = HashSet::new();
        return resolve_sysfs_rotational(sys_root, &sysfs_bang, &mut visited_bang, 0);
    }

    None
}

fn resolve_sysfs_discard_max(
    sys_root: &Path,
    dev_name: &str,
    visited: &mut HashSet<String>,
    depth: usize,
) -> Option<u64> {
    if depth >= 8 || dev_name.is_empty() || !visited.insert(dev_name.to_string()) {
        return None;
    }

    for slaves_dir in [
        sys_root.join("class/block").join(dev_name).join("slaves"),
        sys_root.join("block").join(dev_name).join("slaves"),
    ] {
        if let Ok(entries) = std::fs::read_dir(&slaves_dir) {
            let mut min_nonzero: Option<u64> = None;
            let mut saw_slave = false;
            for entry in entries.flatten() {
                saw_slave = true;
                let slave_name = entry.file_name().to_string_lossy().to_string();
                match resolve_sysfs_discard_max(sys_root, &slave_name, visited, depth + 1) {
                    Some(0) => return Some(0),
                    Some(val) => {
                        min_nonzero = Some(min_nonzero.map_or(val, |cur| cur.min(val)));
                    }
                    None => {}
                }
            }
            if saw_slave {
                if let Some(val) = min_nonzero {
                    return Some(val);
                }
            }
        }
    }

    for disc_path in [
        sys_root
            .join("class/block")
            .join(dev_name)
            .join("queue/discard_max_bytes"),
        sys_root
            .join("block")
            .join(dev_name)
            .join("queue/discard_max_bytes"),
    ] {
        if let Ok(raw) = std::fs::read_to_string(&disc_path) {
            if let Ok(val) = raw.trim().parse::<u64>() {
                return Some(val);
            }
        }
    }

    if let Some(parent_name) = parent_disk(dev_name) {
        if parent_name != dev_name {
            return resolve_sysfs_discard_max(sys_root, &parent_name, visited, depth + 1);
        }
    }

    None
}

/// Detecta `queue/discard_max_bytes` de un dispositivo (`0` = sin soporte TRIM).
pub fn detect_device_discard_max_bytes(runner: &Runner, device: &str) -> Option<u64> {
    let device = clean_block_source(device);
    if device.is_empty() {
        return None;
    }
    let resolved = if device.starts_with("/dev/") {
        std::fs::canonicalize(device)
            .ok()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| device.to_string())
    } else {
        device.to_string()
    };
    let dev_name = resolved
        .trim_start_matches("/dev/")
        .trim_end_matches('/')
        .replace('/', "!");
    let mut visited = HashSet::new();
    if let Some(val) = resolve_sysfs_discard_max(Path::new("/sys"), &dev_name, &mut visited, 0) {
        return Some(val);
    }

    for args in [
        ["-nso", "DISC-MAX", "-b", device],
        ["-ndo", "DISC-MAX", "-b", device],
    ] {
        if let Ok(out) = runner.run(
            &CommandSpec::new("lsblk")
                .args(args)
                .timeout(std::time::Duration::from_secs(5)),
        ) {
            if out.is_success() {
                let mut min_nonzero: Option<u64> = None;
                for line in out.stdout.lines() {
                    if let Ok(val) = line.trim().parse::<u64>() {
                        if val == 0 {
                            return Some(0);
                        }
                        min_nonzero = Some(min_nonzero.map_or(val, |cur| cur.min(val)));
                    }
                }
                if min_nonzero.is_some() {
                    return min_nonzero;
                }
            }
        }
    }
    None
}

/// Detecta el transporte del dispositivo (`nvme`, `sata`, `usb`, `sas`, ...) mediante `lsblk`.
pub fn detect_device_transport(runner: &Runner, device: &str) -> Option<String> {
    let device = clean_block_source(device);
    if device.is_empty() {
        return None;
    }
    let base_name = device.trim_start_matches("/dev/");
    if base_name.starts_with("nvme") {
        return Some("nvme".to_string());
    }
    for args in [["-nso", "TRAN", device], ["-ndo", "TRAN", device]] {
        if let Ok(out) = runner.run(
            &CommandSpec::new("lsblk")
                .args(args)
                .timeout(std::time::Duration::from_secs(5)),
        ) {
            if out.is_success() {
                for line in out.stdout.lines() {
                    let t = line.trim().to_ascii_lowercase();
                    if !t.is_empty() {
                        return Some(t);
                    }
                }
            }
        }
    }
    None
}

/// Clasifica un dispositivo físico/lógico como etiqueta legible y booleano flash.
pub fn classify_media_type(runner: &Runner, device: &str) -> (&'static str, Option<bool>) {
    let clean = clean_block_source(device);
    let target = resolve_target_device(clean);
    let probe = target.as_deref().unwrap_or(clean);
    let rota = detect_device_rotational(runner, probe).or_else(|| {
        if probe.contains("nvme") {
            Some(false)
        } else {
            None
        }
    });
    let label = match rota {
        Some(false) => {
            if probe.contains("nvme")
                || detect_device_transport(runner, probe).as_deref() == Some("nvme")
            {
                "NVMe (Flash)"
            } else {
                "SSD (Flash)"
            }
        }
        Some(true) => "HDD (Mecánico)",
        None => "Desconocido",
    };
    (label, rota)
}

/// Detecta de forma robusta si un dispositivo (`/dev/...`, LVM, MD RAID o VM) es rotacional.
pub fn detect_device_rotational(runner: &Runner, device: &str) -> Option<bool> {
    let device = clean_block_source(device);
    if device.is_empty() {
        return None;
    }
    if let Some(flag) = detect_rotational_in_sysfs(Path::new("/sys"), device) {
        return Some(flag);
    }

    // `lsblk -nso ROTA` recorre toda la pila inversa (`slaves`) hasta discos físicos.
    for args in [["-nso", "ROTA", device], ["-ndo", "ROTA", device]] {
        if let Ok(out) = runner.run(
            &CommandSpec::new("lsblk")
                .args(args)
                .timeout(std::time::Duration::from_secs(5)),
        ) {
            if out.is_success() {
                let mut saw_false = false;
                for line in out.stdout.lines() {
                    if let Some(flag) = parse_rotational_flag(line) {
                        if flag {
                            return Some(true);
                        }
                        saw_false = true;
                    }
                }
                if saw_false {
                    return Some(false);
                }
            }
        }
    }

    None
}

/// Resultado de comprobación preventiva S.M.A.R.T. y de montaje.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskHealthCheck {
    /// `false` únicamente cuando se detecta un fallo explícito (`ro` o SMART FAILED).
    pub healthy: bool,
    /// `true` cuando `smartctl` devolvió un estado evaluable del dispositivo.
    pub smart_available: bool,
    /// Detalle legible del diagnóstico.
    pub detail: String,
}

/// Interpreta la salida de `smartctl -H` (`Some(true)` = sano, `Some(false)` = fallo explícito).
pub fn parse_smartctl_health(output: &str) -> Option<bool> {
    for line in output.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("overall-health self-assessment test result:")
            || lower.contains("smart health status:")
        {
            if lower.contains("failed") || lower.contains("error") {
                return Some(false);
            }
            if lower.contains("passed") || lower.ends_with(": ok") || lower.contains(": ok ") {
                return Some(true);
            }
        }
    }
    None
}

fn resolve_smart_probe_device(device: &str) -> String {
    let cleaned = clean_block_source(device);
    let target_dev = resolve_target_device(cleaned).unwrap_or_else(|| cleaned.to_string());
    if target_dev.starts_with("/dev/mapper/") || target_dev.starts_with("/dev/dm-") {
        target_dev
    } else if let Some(parent) = parent_disk(&target_dev) {
        format!("/dev/{parent}")
    } else {
        target_dev
    }
}

/// Evalúa directamente la salud S.M.A.R.T. vía `smartctl -H` (sin elevación `sudo`).
pub fn check_block_health_direct(runner: &Runner, device: &str) -> DiskHealthCheck {
    let probe = resolve_smart_probe_device(device);
    if !is_valid_device(&probe) {
        return DiskHealthCheck {
            healthy: true,
            smart_available: false,
            detail: format!("dispositivo no evaluable por SMART ({device})"),
        };
    }

    let spec = CommandSpec::new("smartctl")
        .args(["-H", &probe])
        .timeout(std::time::Duration::from_secs(10));
    match runner.run(&spec) {
        Ok(out) => {
            let combined = format!("{}\n{}", out.stdout, out.stderr);
            match parse_smartctl_health(&combined) {
                Some(true) => DiskHealthCheck {
                    healthy: true,
                    smart_available: true,
                    detail: format!("{probe}: SMART PASSED"),
                },
                Some(false) => DiskHealthCheck {
                    healthy: false,
                    smart_available: true,
                    detail: format!("{probe}: S.M.A.R.T. reporta fallo de hardware (FAILED)"),
                },
                None => DiskHealthCheck {
                    healthy: true,
                    smart_available: false,
                    detail: format!("{probe}: SMART no soportado o sin veredicto"),
                },
            }
        }
        Err(_) => DiskHealthCheck {
            healthy: true,
            smart_available: false,
            detail: "smartctl no disponible en el sistema".to_string(),
        },
    }
}

/// Evalúa la salud S.M.A.R.T. de un dispositivo de bloque (degrada sin error si `smartctl` no existe;
/// bajo proceso sin privilegios como `nas-web` usa respaldo `sudo` acotado vía `nas helper storage-apply`).
pub fn check_block_health(runner: &Runner, device: &str) -> DiskHealthCheck {
    let direct = check_block_health_direct(runner, device);
    if direct.smart_available || !direct.healthy || is_euid_root() {
        return direct;
    }

    let probe = resolve_smart_probe_device(device);
    if is_valid_device(&probe) {
        let spec = CommandSpec::new("/usr/local/bin/nas")
            .args(["helper", "storage-apply", "smart-health", &probe])
            .sudo(SudoMode::Passwordless)
            .timeout(std::time::Duration::from_secs(12));
        if let Ok(out) = runner.run(&spec) {
            if out.is_success() {
                if let Ok(parsed) = serde_json::from_str::<DiskHealthCheck>(out.stdout.trim()) {
                    return parsed;
                }
            }
        }
    }

    direct
}

/// Comprueba estado `ro` y salud S.M.A.R.T. del volumen que aloja `path`.
pub fn check_path_storage_health(runner: &Runner, path: &Path) -> DiskHealthCheck {
    if path_is_mounted_readonly(path) {
        return DiskHealthCheck {
            healthy: false,
            smart_available: false,
            detail: format!(
                "{}: sistema de archivos montado en solo lectura (ro)",
                path.display()
            ),
        };
    }
    let Some(source) = findmnt_value(runner, &path.to_string_lossy(), "SOURCE")
        .filter(|s| s.starts_with("/dev/"))
        .or_else(|| mount_source_from_proc_mounts(path))
    else {
        return DiskHealthCheck {
            healthy: true,
            smart_available: false,
            detail: format!("{}: sin dispositivo de bloque asociado", path.display()),
        };
    };
    check_block_health(runner, &source)
}

/// Detecta si el volumen que aloja `path` reside sobre almacenamiento rotacional.
pub fn detect_path_rotational(runner: &Runner, path: &Path) -> Option<bool> {
    let mut existing = path;
    while !existing.exists() {
        let Some(parent) = existing.parent() else {
            break;
        };
        if parent.as_os_str().is_empty() {
            existing = Path::new("/");
            break;
        }
        existing = parent;
    }

    let source = findmnt_value(runner, &existing.to_string_lossy(), "SOURCE")
        .filter(|s| s.starts_with("/dev/"))
        .or_else(|| mount_source_from_proc_mounts(existing))?;
    detect_device_rotational(runner, &source)
}

fn volume_member_devices(runner: &Runner, path: &str) -> Vec<String> {
    let fstype = findmnt_value(runner, path, "FSTYPE").unwrap_or_default();
    let source = findmnt_value(runner, path, "SOURCE")
        .filter(|s| s.starts_with("/dev/"))
        .or_else(|| mount_source_from_proc_mounts(Path::new(path)));
    let mut members = Vec::new();
    if let Some(src) = &source {
        let clean = clean_block_source(src);
        if fstype.eq_ignore_ascii_case("btrfs") {
            if let Ok(lsblk_devs) = super::pools::lsblk_devices_with_uuid(runner) {
                let pools = super::parsers::btrfs_pools_from_lsblk(&lsblk_devs);
                if let Some(found) = pools.into_iter().find(|p| {
                    p.mountpoint.as_deref() == Some(path) || p.devices.iter().any(|d| d == clean)
                }) {
                    members = found.devices;
                }
            }
        }
        if members.is_empty() && clean.starts_with("/dev/") {
            members.push(clean.to_string());
        }
    }
    members
}

/// Verifica si un volumen montado es elegible para TRIM (`fstrim`) sin arriesgar HDDs ni controladores incompatibles.
pub fn check_trim_eligible(runner: &Runner, path: &str) -> nas_core::NasResult<()> {
    let fstype = findmnt_value(runner, path, "FSTYPE").ok_or_else(|| {
        nas_core::NasError::NotFound(format!("el volumen {path} no está montado"))
    })?;
    if path_is_mounted_readonly(Path::new(path)) {
        return Err(nas_core::NasError::Denied(format!(
            "TRIM bloqueado: {path} está montado en modo solo lectura (ro)"
        )));
    }
    let members = volume_member_devices(runner, path);
    if members.is_empty() {
        return Err(nas_core::NasError::Invalid(format!(
            "TRIM no disponible: no se pudo identificar el dispositivo físico de {path} ({fstype})"
        )));
    }
    for dev in &members {
        let target = resolve_target_device(dev);
        let probe = target.as_deref().unwrap_or(dev.as_str());
        match detect_device_rotational(runner, probe) {
            Some(false) => {}
            Some(true) => {
                return Err(nas_core::NasError::Invalid(format!(
                    "TRIM no permitido: el volumen {path} usa disco mecánico HDD ({probe}); TRIM es exclusivo para SSD/NVMe"
                )));
            }
            None => {
                return Err(nas_core::NasError::Invalid(format!(
                    "TRIM bloqueado por seguridad: no se pudo verificar si {probe} es SSD o HDD"
                )));
            }
        }
        if detect_device_discard_max_bytes(runner, probe) == Some(0) {
            return Err(nas_core::NasError::Invalid(format!(
                "TRIM no soportado: el disco o controlador de {probe} reporta discard_max_bytes = 0"
            )));
        }
    }
    Ok(())
}

/// Verifica si un volumen montado es elegible para `btrfs scrub` (Btrfs sano, no `ro` y sin SMART FAILED).
pub fn check_btrfs_scrub_eligible(runner: &Runner, path: &str) -> nas_core::NasResult<()> {
    let fstype = findmnt_value(runner, path, "FSTYPE").ok_or_else(|| {
        nas_core::NasError::NotFound(format!("el volumen {path} no está montado"))
    })?;
    if !fstype.eq_ignore_ascii_case("btrfs") {
        return Err(nas_core::NasError::Invalid(format!(
            "Scrub Btrfs no disponible: {path} utiliza {fstype}, no Btrfs"
        )));
    }
    let health = check_path_storage_health(runner, Path::new(path));
    if !health.healthy {
        return Err(nas_core::NasError::Denied(format!(
            "Scrub bloqueado por salud de almacenamiento: {}",
            health.detail
        )));
    }
    if let Ok(out) = runner.run(
        &CommandSpec::new("btrfs")
            .args(["scrub", "status", path])
            .timeout(std::time::Duration::from_secs(10)),
    ) {
        if out.is_success() {
            let parsed = crate::parsers::scrub::parse_scrub_status(&out.stdout);
            if parsed.running {
                return Err(nas_core::NasError::Invalid(format!(
                    "Ya hay un scrub Btrfs en ejecución sobre {path}"
                )));
            }
        }
    }
    Ok(())
}
