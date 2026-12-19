//! Helper privilegiado para gestión segura de red con protección anti-rotura
//! y reversión automática (*Confirm-or-Revert* en 90 segundos).

use std::path::Path;
use std::time::Duration;

use nas_core::{NasError, NasPaths, NasResult};
use nas_exec::{CommandSpec, Runner};

pub use crate::helpers::fs::{
    atomic_install_bytes, create_unique_temp_in_dir, ensure_privileged_dir, privileged_state_dir,
    reject_symlink_with_ancestors,
};
use crate::network::telemetry::detect_ad_joined;

const PENDING_FILE: &str = "network_pending.json";
const BACKUP_FILE: &str = "network_interfaces.bak";
const ROLLBACK_TIMEOUT_SECS: i64 = 90;

pub(super) fn is_valid_rollback_unit(unit_name: &str) -> bool {
    unit_name
        .strip_prefix("nas-net-rollback-")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
}

/// Estado de un cambio de interfaz de red pendiente de confirmación manual.
mod firewall;
mod validation;

pub use firewall::{
    default_port_description, is_protected_port, list_firewall_rules, open_firewall_port,
    parse_ufw_status_output, remove_firewall_port, validate_firewall_comment, FirewallRule,
    FirewallRulesStatus,
};
pub use validation::{
    parse_dns_servers, parse_ipv4_cidr, read_pending_change_info, render_resolv_conf,
    rewrite_interfaces_stanza, update_interfaces_dns, validate_gateway_in_subnet,
    validate_managed_interface, validate_workgroup, PendingNetworkChange,
};

pub(super) fn reject_symlink(path: &Path) -> NasResult<()> {
    reject_symlink_with_ancestors(path)
}

/// Actualiza los servidores DNS en `/etc/resolv.conf` y `/etc/network/interfaces` de forma atómica.
pub fn set_dns_servers(paths: &NasPaths, raw_servers: &str) -> NasResult<String> {
    let servers = parse_dns_servers(raw_servers)?;
    let resolv_path = Path::new("/etc/resolv.conf");
    reject_symlink(resolv_path)?;

    let current_resolv = std::fs::read_to_string(resolv_path).unwrap_or_default();
    let updated_resolv = render_resolv_conf(&current_resolv, &servers);
    atomic_install_bytes(resolv_path, updated_resolv.as_bytes(), 0o644)?;

    let interfaces_path = Path::new("/etc/network/interfaces");
    if interfaces_path.is_file() {
        reject_symlink(interfaces_path)?;
        if let Ok(raw_ifaces) = std::fs::read_to_string(interfaces_path) {
            if let Some(updated_ifaces) = update_interfaces_dns(&raw_ifaces, &servers) {
                atomic_install_bytes(interfaces_path, updated_ifaces.as_bytes(), 0o644)?;
            }
        }
    }
    let _ = paths;
    Ok(format!(
        "Servidores DNS actualizados: {}",
        servers.join(", ")
    ))
}

/// Actualiza el parámetro `workgroup` en `smb.conf` tras validar con `testparm -s`.
/// Bloquea el cambio si el servidor está unido a Active Directory.
pub fn set_workgroup(runner: &Runner, paths: &NasPaths, raw_workgroup: &str) -> NasResult<String> {
    let wg = validate_workgroup(raw_workgroup)?;
    if detect_ad_joined(runner, &paths.samba_conf) {
        return Err(NasError::Denied(
            "el Workgroup está bloqueado porque el servidor está unido a Active Directory".into(),
        ));
    }

    reject_symlink(&paths.samba_conf)?;
    let current = std::fs::read_to_string(&paths.samba_conf).map_err(|e| {
        NasError::Denied(format!(
            "no se pudo leer {}: {e}",
            paths.samba_conf.display()
        ))
    })?;

    let mut out = Vec::new();
    let mut in_global = false;
    let mut updated = false;
    for line in current.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_global && !updated {
                out.push(format!("   workgroup = {wg}"));
                updated = true;
            }
            in_global = trimmed.eq_ignore_ascii_case("[global]");
            out.push(line.to_string());
            continue;
        }
        if in_global && trimmed.to_ascii_lowercase().starts_with("workgroup") {
            let is_kv = trimmed
                .split_once('=')
                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("workgroup"));
            if is_kv {
                if !updated {
                    out.push(format!("   workgroup = {wg}"));
                    updated = true;
                }
                continue;
            }
        }
        out.push(line.to_string());
    }
    if in_global && !updated {
        out.push(format!("   workgroup = {wg}"));
    }
    let mut rendered = out.join("\n");
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }

    let parent = paths
        .samba_conf
        .parent()
        .unwrap_or_else(|| Path::new("/etc/samba"));
    let tmp = create_unique_temp_in_dir(parent, "smb.conf", rendered.as_bytes(), 0o644)?;
    let tmp_str = tmp.to_string_lossy().to_string();
    let check = runner.run(
        &CommandSpec::new("testparm")
            .args(["-s", &tmp_str])
            .timeout(Duration::from_secs(20)),
    );
    match check {
        Ok(o) if o.is_success() => {}
        Ok(o) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(NasError::Invalid(format!(
                "testparm rechazó el Workgroup: {}",
                if o.stderr.is_empty() {
                    o.stdout
                } else {
                    o.stderr
                }
            )));
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    let _ = std::fs::remove_file(&tmp);

    atomic_install_bytes(&paths.samba_conf, rendered.as_bytes(), 0o644)?;
    for svc in ["smbd", "nmbd"] {
        let _ = runner.run(
            &CommandSpec::new("systemctl")
                .args(["reload-or-restart", svc])
                .timeout(Duration::from_secs(15)),
        );
    }
    Ok(format!("Workgroup SMB actualizado a '{wg}'"))
}

/// Controla únicamente servicios no críticos de descubrimiento (`wsdd2` y `nmbd`).
pub fn control_discovery_service(
    runner: &Runner,
    service: &str,
    action: &str,
) -> NasResult<String> {
    let svc = service.trim();
    if svc != "wsdd2" && svc != "nmbd" {
        return Err(NasError::Denied(format!(
            "servicio protegido o no gestionable desde Redes: '{svc}' (solo se permite 'wsdd2' y 'nmbd')"
        )));
    }
    let act = action.trim();
    let cmds: &[&[&str]] = match act {
        "restart" => &[&["restart"]],
        "enable" => &[&["enable", "--now"]],
        "disable" => &[&["disable", "--now"]],
        other => {
            return Err(NasError::Invalid(format!(
                "acción inválida para servicio de descubrimiento: '{other}'"
            )));
        }
    };

    for base_args in cmds {
        let mut args: Vec<&str> = base_args.to_vec();
        args.push(svc);
        let out = runner.run(
            &CommandSpec::new("systemctl")
                .args(args)
                .timeout(Duration::from_secs(20)),
        )?;
        if !out.is_success() {
            let detail = if out.stderr.trim().is_empty() {
                out.stdout.trim()
            } else {
                out.stderr.trim()
            };
            return Err(NasError::Denied(format!(
                "fallo al ejecutar '{act}' sobre {svc}: {detail}"
            )));
        }
    }

    Ok(format!(
        "Servicio de descubrimiento '{svc}' actualizado ({act})"
    ))
}

/// Parámetros de configuración segura de interfaz de red.
#[derive(Debug, Clone)]
pub struct ApplyInterfaceRequest<'a> {
    /// Nombre de la interfaz (`eno1`, `eth0`, etc.).
    pub iface: &'a str,
    /// Modo (`static` o `dhcp`).
    pub mode: &'a str,
    /// Dirección IPv4 con prefijo CIDR si `mode == "static"`.
    pub address: Option<&'a str>,
    /// Puerta de enlace IPv4 opcional si `mode == "static"`.
    pub gateway: Option<&'a str>,
    /// MTU opcional (`576..=9000`).
    pub mtu: Option<u32>,
}

/// Aplica configuración de interfaz con respaldo previo y temporizador de auto-reversión en 90 s.
pub fn apply_interface_config(
    runner: &Runner,
    paths: &NasPaths,
    req: ApplyInterfaceRequest<'_>,
) -> NasResult<PendingNetworkChange> {
    let iface = validate_managed_interface(req.iface)?;
    if !Path::new(&format!("/sys/class/net/{iface}")).exists() {
        return Err(NasError::NotFound(format!(
            "la interfaz '{iface}' no existe en /sys/class/net"
        )));
    }
    if read_pending_change_info(&paths.state_dir).is_some() {
        return Err(NasError::Invalid(
            "ya existe un cambio de red pendiente de confirmar; confírmalo o reviértelo antes"
                .into(),
        ));
    }

    let mode = req.mode.trim().to_ascii_lowercase();
    if let Some(mtu_val) = req.mtu {
        if !(576..=9000).contains(&mtu_val) {
            return Err(NasError::Invalid(
                "el valor MTU debe estar entre 576 y 9000".into(),
            ));
        }
    }

    let (validated_cidr, validated_gw, summary) = match mode.as_str() {
        "static" => {
            let raw_addr = req.address.unwrap_or("").trim();
            let (ip, prefix) = parse_ipv4_cidr(raw_addr)?;
            let gw = match req.gateway.map(str::trim).filter(|g| !g.is_empty()) {
                Some(raw_gw) => Some(validate_gateway_in_subnet(ip, prefix, raw_gw)?.to_string()),
                None => None,
            };
            let cidr = format!("{ip}/{prefix}");
            let sum = format!(
                "{iface}: IP estática {cidr}{}{}",
                gw.as_deref()
                    .map(|g| format!(" · GW {g}"))
                    .unwrap_or_default(),
                req.mtu.map(|m| format!(" · MTU {m}")).unwrap_or_default()
            );
            (Some(cidr), gw, sum)
        }
        "dhcp" => {
            let sum = format!(
                "{iface}: DHCP automático{}",
                req.mtu.map(|m| format!(" · MTU {m}")).unwrap_or_default()
            );
            (None, None, sum)
        }
        other => {
            return Err(NasError::Invalid(format!(
                "modo no soportado: '{other}' (usa 'static' o 'dhcp')"
            )));
        }
    };

    let interfaces_dir = Path::new("/etc/network/interfaces.d");
    if interfaces_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(interfaces_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() {
                    if let Ok(content) = std::fs::read_to_string(&p) {
                        let defines_iface = content.lines().any(|line| {
                            line.trim()
                                .strip_prefix("iface ")
                                .and_then(|rest| rest.split_whitespace().next())
                                == Some(iface.as_str())
                        });
                        if defines_iface {
                            return Err(NasError::Invalid(format!(
                                "la interfaz '{iface}' ya está definida en '{}'; edítala allí para evitar duplicados",
                                p.display()
                            )));
                        }
                    }
                }
            }
        }
    }

    let interfaces_path = Path::new("/etc/network/interfaces");
    reject_symlink(interfaces_path)?;
    let raw_interfaces = std::fs::read_to_string(interfaces_path).unwrap_or_else(|_| {
        "source /etc/network/interfaces.d/*\n\nauto lo\niface lo inet loopback\n".to_string()
    });

    let current_dns = std::fs::read_to_string("/etc/resolv.conf")
        .ok()
        .map(|txt| crate::parsers::resolv::parse_nameservers(&txt))
        .unwrap_or_default();

    let updated_interfaces = rewrite_interfaces_stanza(
        &raw_interfaces,
        &iface,
        &mode,
        validated_cidr.as_deref(),
        validated_gw.as_deref(),
        req.mtu,
        &current_dns,
    )?;

    let priv_dir = ensure_privileged_dir(&paths.state_dir)?;
    let backup_path = priv_dir.join(BACKUP_FILE);
    reject_symlink(&backup_path)?;
    atomic_install_bytes(&backup_path, raw_interfaces.as_bytes(), 0o600)?;
    atomic_install_bytes(interfaces_path, updated_interfaces.as_bytes(), 0o644)?;

    // Validación previa con ifup --no-act antes de aplicar cambios reales.
    let dry_run = runner.run(
        &CommandSpec::new("ifup")
            .args(["--no-act", &iface])
            .timeout(Duration::from_secs(10)),
    );
    if let Ok(out) = dry_run {
        if !out.is_success() {
            let _ = atomic_install_bytes(interfaces_path, raw_interfaces.as_bytes(), 0o644);
            let _ = std::fs::remove_file(&backup_path);
            let detail = if out.stderr.trim().is_empty() {
                out.stdout.trim()
            } else {
                out.stderr.trim()
            };
            return Err(NasError::Invalid(format!(
                "validación ifup --no-act rechazó la configuración (revertido sin cambios): {detail}"
            )));
        }
    }

    let now = chrono::Utc::now().timestamp();
    let unit_name = format!("nas-net-rollback-{now}");
    let pending = PendingNetworkChange {
        iface: iface.clone(),
        summary,
        backup_path: backup_path.display().to_string(),
        interfaces_path: interfaces_path.display().to_string(),
        unit_name: unit_name.clone(),
        created_at: now,
        expires_at: now + ROLLBACK_TIMEOUT_SECS,
    };

    let pending_bytes =
        serde_json::to_vec_pretty(&pending).map_err(|e| NasError::Invalid(e.to_string()))?;
    let pending_path = priv_dir.join(PENDING_FILE);
    reject_symlink(&pending_path)?;
    atomic_install_bytes(&pending_path, &pending_bytes, 0o644)?;

    // Programar temporizador de reversión automática (90 s) antes de tocar la interfaz.
    if Path::new("/run/systemd/system").exists() {
        let timer_out = runner.run(
            &CommandSpec::new("/usr/bin/systemd-run")
                .args([
                    "--unit",
                    &unit_name,
                    "--collect",
                    "--on-active=90s",
                    "--description=Auto-reversión de red NAS si no se confirma",
                    "/usr/local/bin/nas",
                    "helper",
                    "network-manage",
                    "rollback-pending",
                ])
                .timeout(Duration::from_secs(15)),
        )?;
        if !timer_out.is_success() {
            let _ = atomic_install_bytes(interfaces_path, raw_interfaces.as_bytes(), 0o644);
            let _ = std::fs::remove_file(&pending_path);
            let _ = std::fs::remove_file(&backup_path);
            return Err(NasError::Denied(
                "no se pudo programar el temporizador de auto-reversión; cambio abortado por seguridad".into(),
            ));
        }
    }

    // Aplicar recarga sobre la interfaz; si falla de inmediato, revertir al instante.
    let _ = runner.run(
        &CommandSpec::new("ifdown")
            .args(["--force", &iface])
            .timeout(Duration::from_secs(15)),
    );
    let up_out = runner.run(
        &CommandSpec::new("ifup")
            .arg(&iface)
            .timeout(Duration::from_secs(20)),
    );
    if !up_out.as_ref().is_ok_and(|o| o.is_success()) {
        let _ = rollback_pending_network(runner, paths);
        return Err(NasError::Denied(format!(
            "falló al levantar '{iface}' con la nueva configuración; se revirtió automáticamente al estado anterior"
        )));
    }

    Ok(pending)
}

/// Cancela el temporizador de reversión y consolida el cambio pendiente de red.
pub fn confirm_pending_network(runner: &Runner, paths: &NasPaths) -> NasResult<String> {
    let priv_dir = privileged_state_dir(&paths.state_dir);
    let pending_path = priv_dir.join(PENDING_FILE);
    let backup_path = priv_dir.join(BACKUP_FILE);
    reject_symlink(&pending_path)?;
    reject_symlink(&backup_path)?;
    let Some(pending) = read_pending_change_info(&paths.state_dir) else {
        return Err(NasError::NotFound(
            "no hay ningún cambio de red pendiente de confirmar".into(),
        ));
    };

    for suffix in ["timer", "service"] {
        let unit = format!("{}.{suffix}", pending.unit_name);
        let _ = runner.run(
            &CommandSpec::new("systemctl")
                .args(["stop", &unit])
                .timeout(Duration::from_secs(10)),
        );
    }
    let _ = std::fs::remove_file(&pending_path);
    let _ = std::fs::remove_file(&backup_path);

    Ok(format!(
        "Configuración de red confirmada y consolidada ({})",
        pending.summary
    ))
}

/// Revierte el cambio de red pendiente restaurando el respaldo de `/etc/network/interfaces`.
pub fn rollback_pending_network(runner: &Runner, paths: &NasPaths) -> NasResult<String> {
    let priv_dir = privileged_state_dir(&paths.state_dir);
    let pending_path = priv_dir.join(PENDING_FILE);
    let backup_path = priv_dir.join(BACKUP_FILE);
    reject_symlink(&pending_path)?;
    reject_symlink(&backup_path)?;
    let Some(pending) = read_pending_change_info(&paths.state_dir) else {
        return Ok("Sin cambio de red pendiente para revertir".to_string());
    };
    let iface = validate_managed_interface(&pending.iface)?;

    for suffix in ["timer", "service"] {
        let unit = format!("{}.{suffix}", pending.unit_name);
        let _ = runner.run(
            &CommandSpec::new("systemctl")
                .args(["stop", &unit])
                .timeout(Duration::from_secs(10)),
        );
    }

    let interfaces_path = Path::new("/etc/network/interfaces");
    reject_symlink(interfaces_path)?;

    if backup_path.is_file() {
        let prev = std::fs::read(&backup_path).map_err(|e| NasError::io(&backup_path, e))?;
        atomic_install_bytes(interfaces_path, &prev, 0o644)?;
        let _ = runner.run(
            &CommandSpec::new("ifdown")
                .args(["--force", &iface])
                .timeout(Duration::from_secs(15)),
        );
        let _ = runner.run(
            &CommandSpec::new("ifup")
                .arg(&iface)
                .timeout(Duration::from_secs(20)),
        );
        let _ = std::fs::remove_file(&backup_path);
    }
    let _ = std::fs::remove_file(&pending_path);

    Ok(format!(
        "Se revirtió la interfaz '{iface}' a su configuración anterior"
    ))
}

#[cfg(test)]
mod tests;
