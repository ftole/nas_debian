//! Gestión segura de paquetes del sistema instalados (`dpkg`/`apt`) y actualizaciones
//! controladas sin `autoremove` ni sobrescritura de configuraciones locales del NAS.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::time::Duration;

use nas_core::{NasError, NasPaths, NasResult};
use nas_exec::{CommandSpec, Runner};
use serde::{Deserialize, Serialize};

use crate::helpers::network::{
    ensure_privileged_dir, privileged_state_dir, reject_symlink_with_ancestors,
};
use crate::helpers::samba::atomic_install_bytes;

const PKG_STATE_FILE: &str = "packages-state.json";
const PKG_UNIT_NAME: &str = "nas-pkg-manage";

const CORE_PLATFORM_PACKAGES: &[(&str, &str)] = &[
    ("samba", "Compartición de archivos SMB/CIFS"),
    ("wsdd2", "Descubrimiento de red Windows (WSD)"),
    ("nginx", "Proxy inverso HTTPS del panel web"),
    ("ufw", "Cortafuegos de red"),
    ("fail2ban", "Prevención de intrusiones por fuerza bruta"),
    ("auditd", "Auditoría de seguridad del kernel"),
    ("aide", "Verificación criptográfica de integridad"),
    ("lynis", "Auditoría de endurecimiento del sistema"),
    ("ethtool", "Diagnóstico físico de tarjetas de red"),
    ("btrfs-progs", "Herramientas del sistema de archivos Btrfs"),
    ("lvm2", "Gestión de volúmenes lógicos LVM"),
    ("smartmontools", "Monitoreo S.M.A.R.T. de discos"),
    ("sssd", "Autenticación e integración Active Directory"),
    ("realmd", "Descubrimiento y unión a dominio AD"),
    ("acl", "Listas de control de acceso POSIX"),
    (
        "unattended-upgrades",
        "Parches automáticos de seguridad Debian",
    ),
    ("openssh-server", "Acceso administrativo remoto SSH"),
    ("openssl", "Biblioteca criptográfica TLS"),
    ("curl", "Cliente de descarga y verificación HTTP"),
    ("hdparm", "Control de caché y energía de discos"),
    ("parted", "Particionado de almacenamiento"),
    ("cron", "Programador de tareas del sistema"),
    ("tmux", "Sesiones persistentes de terminal"),
];

/// Paquete instalado o con actualización disponible en Debian 13.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemPackageItem {
    /// Nombre del paquete Debian.
    pub name: String,
    /// Versión instalada actualmente.
    pub installed_version: String,
    /// Versión candidata disponible si existe actualización.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_version: Option<String>,
    /// Arquitectura del paquete (`amd64`, `all`, etc.).
    pub arch: String,
    /// Resumen descriptivo corto.
    pub summary: String,
    /// Indica si forma parte de los componentes clave del NAS/seguridad.
    pub is_core: bool,
    /// Indica si hay actualización pendiente.
    pub upgradable: bool,
    /// Indica si la actualización proviene del repositorio de seguridad.
    pub security_update: bool,
}

/// Estado persistido de comprobaciones/actualizaciones APT en curso o pasadas.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageTaskState {
    /// Indica si hay una tarea `check` o `upgrade` corriendo en segundo plano.
    #[serde(default)]
    pub running: bool,
    /// Acción activa (`check`, `upgrade_one`, `upgrade_all`).
    #[serde(default)]
    pub active_mode: Option<String>,
    /// Paquete objetivo cuando `active_mode == "upgrade_one"`.
    #[serde(default)]
    pub target_package: Option<String>,
    /// Marca UNIX de última comprobación (`apt-get update`).
    #[serde(default)]
    pub last_checked_at: Option<i64>,
    /// Marca UNIX de última actualización aplicada.
    #[serde(default)]
    pub last_updated_at: Option<i64>,
    /// Inicio UNIX de la tarea actual.
    #[serde(default)]
    pub started_at: Option<i64>,
    /// Último resumen legible de operación.
    #[serde(default)]
    pub last_summary: Option<String>,
    /// Último error operativo registrado.
    #[serde(default)]
    pub last_error: Option<String>,
}

/// Inventario completo de programas instalados y actualizaciones disponibles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackagesOverview {
    /// Total de paquetes instalados en el sistema.
    pub total_installed: usize,
    /// Total de paquetes con actualización disponible.
    pub upgradable_count: usize,
    /// Subconjunto marcado como actualización de seguridad.
    pub security_updates_count: usize,
    /// Indica si hay una comprobación o actualización ejecutándose.
    pub running: bool,
    /// Modo activo si `running == true`.
    #[serde(default)]
    pub active_mode: Option<String>,
    /// Paquete objetivo actual si aplica.
    #[serde(default)]
    pub target_package: Option<String>,
    /// Última comprobación `apt-get update`.
    #[serde(default)]
    pub last_checked_at: Option<i64>,
    /// Última actualización aplicada desde la web.
    #[serde(default)]
    pub last_updated_at: Option<i64>,
    /// Resumen legible de la última operación.
    #[serde(default)]
    pub last_summary: Option<String>,
    /// Error más reciente, si existió.
    #[serde(default)]
    pub last_error: Option<String>,
    /// Lista ordenada de paquetes (pendientes primero, luego esenciales NAS, luego alfabético).
    pub packages: Vec<SystemPackageItem>,
}

/// Valida estrictamente un nombre de paquete Debian sin banderas ni metacaracteres.
pub fn validate_package_name(raw: &str) -> NasResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(NasError::Invalid(
            "nombre de paquete inválido (longitud permitida: 1 a 128 caracteres)".into(),
        ));
    }
    let bytes = trimmed.as_bytes();
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return Err(NasError::Invalid(format!(
            "nombre de paquete inválido: '{trimmed}'"
        )));
    }
    if trimmed.contains("..")
        || !trimmed.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.')
        })
    {
        return Err(NasError::Invalid(format!(
            "nombre de paquete contiene caracteres no permitidos: '{trimmed}'"
        )));
    }
    Ok(trimmed.to_string())
}

fn core_description_map() -> BTreeMap<&'static str, &'static str> {
    CORE_PLATFORM_PACKAGES.iter().copied().collect()
}

/// Parsea la salida tabular de `dpkg-query -W -f=${Package}\t${Version}\t${Architecture}\t${Status}\t${binary:Summary}\n`.
pub fn parse_dpkg_query_output(raw: &str) -> Vec<SystemPackageItem> {
    let core_map = core_description_map();
    let mut out = Vec::new();
    for line in raw.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.splitn(5, '\t').collect();
        if parts.len() < 4 {
            continue;
        }
        let name = parts[0].trim();
        let version = parts[1].trim();
        let arch = parts[2].trim();
        let status = parts[3].trim();
        if !status.contains("installed") || name.is_empty() || version.is_empty() {
            continue;
        }
        let is_core = core_map.contains_key(name);
        let raw_summary = parts.get(4).map(|s| s.trim()).unwrap_or("");
        let summary = core_map
            .get(name)
            .map(|s| (*s).to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if raw_summary.is_empty() {
                    "Paquete del sistema operativo Debian".to_string()
                } else {
                    raw_summary.to_string()
                }
            });
        out.push(SystemPackageItem {
            name: name.to_string(),
            installed_version: version.to_string(),
            candidate_version: None,
            arch: arch.to_string(),
            summary,
            is_core,
            upgradable: false,
            security_update: false,
        });
    }
    out
}

/// Parsea líneas de `apt list --upgradable` devolviendo `(paquete, version_candidata, es_seguridad)`.
pub fn parse_apt_upgradable_output(raw: &str) -> BTreeMap<String, (String, bool)> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("Listing") || t.starts_with("Listando") {
            continue;
        }
        let Some((pkg_part, rest)) = t.split_once('/') else {
            continue;
        };
        let pkg = pkg_part.trim();
        if validate_package_name(pkg).is_err() {
            continue;
        }
        let mut tokens = rest.split_whitespace();
        let suite = tokens.next().unwrap_or("");
        let candidate = tokens.next().unwrap_or("").trim();
        if candidate.is_empty() {
            continue;
        }
        let security = suite.to_ascii_lowercase().contains("security")
            || rest.to_ascii_lowercase().contains("-security");
        map.insert(pkg.to_string(), (candidate.to_string(), security));
    }
    map
}

fn load_task_state(state_dir: &Path) -> PackageTaskState {
    let path = privileged_state_dir(state_dir).join(PKG_STATE_FILE);
    if reject_symlink_with_ancestors(&path).is_err() {
        return PackageTaskState::default();
    }
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_task_state(state_dir: &Path, st: &PackageTaskState) -> NasResult<()> {
    let dir = ensure_privileged_dir(state_dir)?;
    let path = dir.join(PKG_STATE_FILE);
    reject_symlink_with_ancestors(&path)?;
    let bytes = serde_json::to_vec_pretty(st).map_err(|e| NasError::Invalid(e.to_string()))?;
    atomic_install_bytes(&path, &bytes, 0o644)
}

fn unit_is_running(runner: &Runner) -> bool {
    runner
        .run(
            &CommandSpec::new("systemctl")
                .args(["is-active", &format!("{PKG_UNIT_NAME}.service")])
                .timeout(Duration::from_secs(5)),
        )
        .map(|o| matches!(o.stdout.trim(), "active" | "activating"))
        .unwrap_or(false)
}

/// Recolecta paquetes instalados y actualizaciones disponibles en caché local (solo lectura).
pub fn collect_packages_overview(runner: &Runner, paths: &NasPaths) -> PackagesOverview {
    let mut state = load_task_state(&paths.state_dir);
    if state.running && Path::new("/run/systemd/system").exists() && !unit_is_running(runner) {
        let age = chrono::Utc::now().timestamp() - state.started_at.unwrap_or(0);
        if age > 5 {
            state.running = false;
            state.active_mode = None;
            state.target_package = None;
        }
    }

    let dpkg_out = runner
        .run(
            &CommandSpec::new("dpkg-query")
                .args([
                    "-W",
                    "-f=${Package}\\t${Version}\\t${Architecture}\\t${Status}\\t${binary:Summary}\\n",
                ])
                .timeout(Duration::from_secs(10)),
        )
        .ok()
        .filter(|o| o.is_success())
        .map(|o| o.stdout)
        .unwrap_or_default();

    let apt_out = runner
        .run(
            &CommandSpec::new("apt")
                .args(["list", "--upgradable"])
                .env("LANG", "C.UTF-8")
                .timeout(Duration::from_secs(15)),
        )
        .ok()
        .filter(|o| o.is_success())
        .map(|o| o.stdout)
        .unwrap_or_default();

    let upgradable_map = parse_apt_upgradable_output(&apt_out);
    let mut packages = parse_dpkg_query_output(&dpkg_out);
    let mut seen_names = HashSet::with_capacity(packages.len());
    for item in &mut packages {
        seen_names.insert(item.name.clone());
        if let Some((candidate, security)) = upgradable_map.get(&item.name) {
            item.upgradable = true;
            item.candidate_version = Some(candidate.clone());
            item.security_update = *security;
        }
    }

    packages.sort_by(|a, b| {
        b.upgradable
            .cmp(&a.upgradable)
            .then_with(|| b.security_update.cmp(&a.security_update))
            .then_with(|| b.is_core.cmp(&a.is_core))
            .then_with(|| a.name.cmp(&b.name))
    });

    let total_installed = packages.len();
    let upgradable_count = packages.iter().filter(|p| p.upgradable).count();
    let security_updates_count = packages.iter().filter(|p| p.security_update).count();

    PackagesOverview {
        total_installed,
        upgradable_count,
        security_updates_count,
        running: state.running,
        active_mode: state.active_mode,
        target_package: state.target_package,
        last_checked_at: state.last_checked_at,
        last_updated_at: state.last_updated_at,
        last_summary: state.last_summary,
        last_error: state.last_error,
        packages,
    }
}

/// Lanza una comprobación (`check`), actualización individual (`upgrade_one`) o global (`upgrade_all`)
/// mediante `systemd-run` con prioridad baja de CPU/I/O.
pub fn launch_package_action(
    runner: &Runner,
    paths: &NasPaths,
    raw_mode: &str,
    package: Option<&str>,
) -> NasResult<PackagesOverview> {
    let mode = raw_mode.trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "check" | "upgrade_one" | "upgrade_all") {
        return Err(NasError::Invalid(format!(
            "modo inválido: '{mode}' (usa 'check', 'upgrade_one' o 'upgrade_all')"
        )));
    }

    let pkg_arg = if mode == "upgrade_one" {
        let pkg = validate_package_name(package.unwrap_or(""))?;
        let installed_check = runner.run(
            &CommandSpec::new("dpkg-query")
                .args(["-W", "-f=${Status}", &pkg])
                .timeout(Duration::from_secs(5)),
        )?;
        if !installed_check.is_success() || !installed_check.stdout.contains("installed") {
            return Err(NasError::NotFound(format!(
                "el paquete '{pkg}' no está instalado en el sistema"
            )));
        }
        Some(pkg)
    } else {
        None
    };

    let mut state = load_task_state(&paths.state_dir);
    if state.running && Path::new("/run/systemd/system").exists() && unit_is_running(runner) {
        return Err(NasError::Invalid(
            "ya hay una operación de paquetes en ejecución en segundo plano".into(),
        ));
    }

    state.running = true;
    state.active_mode = Some(mode.clone());
    state.target_package = pkg_arg.clone();
    state.started_at = Some(chrono::Utc::now().timestamp());
    state.last_error = None;
    save_task_state(&paths.state_dir, &state)?;

    if Path::new("/run/systemd/system").exists() {
        let unit_service = format!("{PKG_UNIT_NAME}.service");
        let _ = runner.run(
            &CommandSpec::new("systemctl")
                .args(["reset-failed", &unit_service])
                .timeout(Duration::from_secs(5)),
        );
        let mut args = vec![
            "--unit".to_string(),
            PKG_UNIT_NAME.to_string(),
            "--collect".to_string(),
            "--property=Nice=19".to_string(),
            "--property=IOSchedulingClass=idle".to_string(),
            "--property=IOWeight=10".to_string(),
            "--property=MemoryHigh=256M".to_string(),
            "--property=MemoryMax=512M".to_string(),
            "--property=TasksMax=64".to_string(),
            "--setenv=NAS_ESCAPED=1".to_string(),
            "/usr/local/bin/nas".to_string(),
            "helper".to_string(),
            "package-manage".to_string(),
            "worker".to_string(),
            mode.clone(),
        ];
        if let Some(pkg) = pkg_arg.as_deref() {
            args.push(pkg.to_string());
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = runner.run(
            &CommandSpec::new("/usr/bin/systemd-run")
                .args(arg_refs)
                .timeout(Duration::from_secs(20)),
        )?;
        if !out.is_success() {
            state.running = false;
            state.active_mode = None;
            state.target_package = None;
            state.last_error = Some("no se pudo lanzar la tarea APT en systemd-run".to_string());
            let _ = save_task_state(&paths.state_dir, &state);
            return Err(NasError::Denied(format!(
                "no se pudo lanzar actualización de paquetes: {}",
                if out.stderr.trim().is_empty() {
                    out.stdout.trim()
                } else {
                    out.stderr.trim()
                }
            )));
        }
        return Ok(collect_packages_overview(runner, paths));
    }

    execute_package_worker(runner, paths, &mode, pkg_arg.as_deref())
}

/// Ejecuta en primer/segundo plano la operación APT solicitada respetando configuraciones locales.
pub fn execute_package_worker(
    runner: &Runner,
    paths: &NasPaths,
    raw_mode: &str,
    package: Option<&str>,
) -> NasResult<PackagesOverview> {
    let mode = raw_mode.trim().to_ascii_lowercase();
    let now = chrono::Utc::now().timestamp();
    let result: NasResult<String> = match mode.as_str() {
        "check" => {
            let out = runner.run(
                &CommandSpec::new("apt-get")
                    .args(["update", "-qq"])
                    .env("DEBIAN_FRONTEND", "noninteractive")
                    .timeout(Duration::from_secs(180)),
            )?;
            if out.is_success() {
                Ok("Lista de paquetes sincronizada con los repositorios Debian.".to_string())
            } else {
                Err(NasError::Denied(format!(
                    "falló apt-get update: {}",
                    if out.stderr.trim().is_empty() {
                        out.stdout.trim()
                    } else {
                        out.stderr.trim()
                    }
                )))
            }
        }
        "upgrade_one" => {
            let pkg = validate_package_name(package.unwrap_or(""))?;
            let out = runner.run(
                &CommandSpec::new("apt-get")
                    .args([
                        "install",
                        "-y",
                        "-qq",
                        "--only-upgrade",
                        "--no-install-recommends",
                        "-o",
                        "Dpkg::Options::=--force-confdef",
                        "-o",
                        "Dpkg::Options::=--force-confold",
                        &pkg,
                    ])
                    .env("DEBIAN_FRONTEND", "noninteractive")
                    .timeout(Duration::from_secs(600)),
            )?;
            if out.is_success() {
                Ok(format!(
                    "Paquete '{pkg}' actualizado conservando la configuración local del servidor."
                ))
            } else {
                Err(NasError::Denied(format!(
                    "falló al actualizar '{pkg}': {}",
                    if out.stderr.trim().is_empty() {
                        out.stdout.trim()
                    } else {
                        out.stderr.trim()
                    }
                )))
            }
        }
        "upgrade_all" => {
            let out = runner.run(
                &CommandSpec::new("apt-get")
                    .args([
                        "upgrade",
                        "-y",
                        "-qq",
                        "--no-install-recommends",
                        "-o",
                        "Dpkg::Options::=--force-confdef",
                        "-o",
                        "Dpkg::Options::=--force-confold",
                    ])
                    .env("DEBIAN_FRONTEND", "noninteractive")
                    .timeout(Duration::from_secs(900)),
            )?;
            if out.is_success() {
                Ok(
                    "Actualizaciones disponibles aplicadas sin eliminar paquetes ni sobrescribir configuraciones del NAS."
                        .to_string(),
                )
            } else {
                Err(NasError::Denied(format!(
                    "falló la actualización global de paquetes: {}",
                    if out.stderr.trim().is_empty() {
                        out.stdout.trim()
                    } else {
                        out.stderr.trim()
                    }
                )))
            }
        }
        _ => Err(NasError::Invalid(format!("modo desconocido: '{mode}'"))),
    };

    let mut state = load_task_state(&paths.state_dir);
    state.running = false;
    state.active_mode = None;
    state.target_package = None;
    match &result {
        Ok(summary) => {
            state.last_error = None;
            state.last_summary = Some(summary.clone());
            if mode == "check" {
                state.last_checked_at = Some(now);
            } else {
                state.last_updated_at = Some(now);
            }
        }
        Err(err) => {
            state.last_error = Some(err.to_string());
        }
    }
    let _ = save_task_state(&paths.state_dir, &state);
    result.map(|_| collect_packages_overview(runner, paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valida_nombres_paquetes_debian_rechazando_inyeccion() {
        assert_eq!(validate_package_name("samba").unwrap(), "samba");
        assert_eq!(validate_package_name("g++-14").unwrap(), "g++-14");
        assert_eq!(validate_package_name("btrfs-progs").unwrap(), "btrfs-progs");
        assert!(validate_package_name("").is_err());
        assert!(validate_package_name("-y").is_err());
        assert!(validate_package_name("--force-yes").is_err());
        assert!(validate_package_name("samba; rm -rf /").is_err());
        assert!(validate_package_name("../evil").is_err());
        assert!(validate_package_name("Samba").is_err());
    }

    #[test]
    fn parsea_dpkg_y_apt_upgradable_detectando_seguridad() {
        let dpkg_raw = "\
samba\t2:4.22.0+dfsg-1\tamd64\tinstall ok installed\tSMB/CIFS file server
oldpkg\t1.0\tamd64\tdeinstall ok config-files\told removed package
openssl\t3.5.0-1\tamd64\tinstall ok installed\tSecure Sockets Layer toolkit
";
        let apt_raw = "\
Listing... Done
openssl/stable-security 3.5.1-1 amd64 [upgradable from: 3.5.0-1]
samba/stable 2:4.22.1+dfsg-1 amd64 [upgradable from: 2:4.22.0+dfsg-1]
";
        let up = parse_apt_upgradable_output(apt_raw);
        let mut pkgs = parse_dpkg_query_output(dpkg_raw);
        assert_eq!(pkgs.len(), 2);
        for item in &mut pkgs {
            if let Some((cand, sec)) = up.get(&item.name) {
                item.upgradable = true;
                item.candidate_version = Some(cand.clone());
                item.security_update = *sec;
            }
        }
        let ssl = pkgs.iter().find(|p| p.name == "openssl").unwrap();
        assert!(ssl.upgradable);
        assert!(ssl.security_update);
        assert_eq!(ssl.candidate_version.as_deref(), Some("3.5.1-1"));

        let smb = pkgs.iter().find(|p| p.name == "samba").unwrap();
        assert!(smb.upgradable);
        assert!(!smb.security_update);
        assert!(smb.is_core);
    }
}
