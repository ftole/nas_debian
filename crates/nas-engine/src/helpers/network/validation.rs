//! Validadores y renderizado seguro de configuración de red e interfaces Debian.

use std::net::Ipv4Addr;
use std::path::Path;

use nas_core::{NasError, NasResult};

use serde::{Deserialize, Serialize};

use super::{
    is_valid_rollback_unit, privileged_state_dir, reject_symlink_with_ancestors, PENDING_FILE,
};
use crate::network::telemetry::is_safe_iface_name;

/// Estado de un cambio de interfaz de red pendiente de confirmación manual.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingNetworkChange {
    /// Interfaz modificada.
    pub iface: String,
    /// Resumen legible del cambio aplicado.
    pub summary: String,
    /// Ruta del respaldo de `/etc/network/interfaces`.
    pub backup_path: String,
    /// Archivo de interfaces objetivo (por defecto `/etc/network/interfaces`).
    pub interfaces_path: String,
    /// Nombre de la unidad `systemd-run` que ejecutará el rollback si vence el plazo.
    pub unit_name: String,
    /// Marca UNIX de creación.
    pub created_at: i64,
    /// Marca UNIX de expiración tras la cual se revierte automáticamente.
    pub expires_at: i64,
}

/// Valida que una interfaz pueda gestionarse desde el panel (excluye `lo` y virtuales).
pub fn validate_managed_interface(iface: &str) -> NasResult<String> {
    let clean = iface.trim();
    if !is_safe_iface_name(clean) {
        return Err(NasError::Invalid(format!(
            "nombre de interfaz inválido: '{clean}'"
        )));
    }
    let lower = clean.to_ascii_lowercase();
    if lower == "lo"
        || lower.starts_with("docker")
        || lower.starts_with("veth")
        || lower.starts_with("virbr")
        || lower.starts_with("br-")
        || lower.starts_with("tun")
        || lower.starts_with("tap")
        || lower.starts_with("wg")
        || lower.starts_with("tailscale")
    {
        return Err(NasError::Denied(format!(
            "la interfaz '{clean}' está protegida y no puede modificarse desde el panel"
        )));
    }
    Ok(clean.to_string())
}

/// Valida una lista de servidores DNS IPv4 (1 a 3 servidores unicast).
pub fn parse_dns_servers(raw: &str) -> NasResult<Vec<String>> {
    let mut out = Vec::new();
    for token in raw.split(|c: char| c == ',' || c.is_whitespace()) {
        let t = token.trim();
        if t.is_empty() {
            continue;
        }
        let ip: Ipv4Addr = t
            .parse()
            .map_err(|_| NasError::Invalid(format!("servidor DNS IPv4 inválido: '{t}'")))?;
        if ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast() {
            return Err(NasError::Invalid(format!(
                "dirección DNS no permitida: '{t}'"
            )));
        }
        let s = ip.to_string();
        if !out.iter().any(|x| x == &s) {
            out.push(s);
        }
    }
    if out.is_empty() || out.len() > 3 {
        return Err(NasError::Invalid(
            "indica entre 1 y 3 servidores DNS IPv4 válidos".into(),
        ));
    }
    Ok(out)
}

/// Valida un nombre de Workgroup NetBIOS seguro.
pub fn validate_workgroup(raw: &str) -> NasResult<String> {
    let clean = raw.trim();
    if clean.is_empty() || clean.len() > 15 {
        return Err(NasError::Invalid(
            "el Workgroup debe tener entre 1 y 15 caracteres".into(),
        ));
    }
    if !clean
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(NasError::Invalid(
            "el Workgroup solo admite caracteres alfanuméricos, '-', '_' y '.'".into(),
        ));
    }
    Ok(clean.to_string())
}

/// Valida una IPv4 con prefijo CIDR (`10.10.1.222/24`).
pub fn parse_ipv4_cidr(raw: &str) -> NasResult<(Ipv4Addr, u8)> {
    let clean = raw.trim();
    let Some((ip_str, prefix_str)) = clean.split_once('/') else {
        return Err(NasError::Invalid(
            "indica la dirección en formato CIDR, por ejemplo 10.10.1.222/24".into(),
        ));
    };
    let ip: Ipv4Addr = ip_str
        .trim()
        .parse()
        .map_err(|_| NasError::Invalid(format!("dirección IPv4 inválida: '{ip_str}'")))?;
    let prefix: u8 = prefix_str
        .trim()
        .parse()
        .map_err(|_| NasError::Invalid(format!("prefijo CIDR inválido: '{prefix_str}'")))?;
    if !(1..=30).contains(&prefix) {
        return Err(NasError::Invalid(
            "el prefijo CIDR debe estar entre /1 y /30".into(),
        ));
    }
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast() {
        return Err(NasError::Invalid(format!(
            "dirección IPv4 reservada no permitida: '{ip}'"
        )));
    }
    let ip_u32 = u32::from(ip);
    let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
    let net_addr = ip_u32 & mask;
    let bcast_addr = net_addr | !mask;
    if ip_u32 == net_addr || ip_u32 == bcast_addr {
        return Err(NasError::Invalid(
            "la IP no puede ser la dirección de red ni de broadcast de la subred".into(),
        ));
    }
    Ok((ip, prefix))
}

/// Valida que la puerta de enlace pertenezca a la subred de `ip/prefix` y no colisione.
pub fn validate_gateway_in_subnet(ip: Ipv4Addr, prefix: u8, raw_gw: &str) -> NasResult<Ipv4Addr> {
    let gw: Ipv4Addr = raw_gw
        .trim()
        .parse()
        .map_err(|_| NasError::Invalid(format!("puerta de enlace IPv4 inválida: '{raw_gw}'")))?;
    if gw.is_loopback() || gw.is_unspecified() || gw.is_multicast() || gw.is_broadcast() {
        return Err(NasError::Invalid(format!(
            "puerta de enlace reservada no permitida: '{gw}'"
        )));
    }
    let ip_u32 = u32::from(ip);
    let gw_u32 = u32::from(gw);
    let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
    let net_addr = ip_u32 & mask;
    let bcast_addr = net_addr | !mask;
    if (gw_u32 & mask) != net_addr {
        return Err(NasError::Invalid(format!(
            "la puerta de enlace {gw} no pertenece a la subred {ip}/{prefix}; cambio rechazado para evitar incomunicar el servidor"
        )));
    }
    if gw_u32 == ip_u32 || gw_u32 == net_addr || gw_u32 == bcast_addr {
        return Err(NasError::Invalid(
            "la puerta de enlace no puede coincidir con la IP del host, red o broadcast".into(),
        ));
    }
    Ok(gw)
}

/// Lee el estado de cambio de interfaz pendiente de confirmación (si existe y no expiró).
pub fn read_pending_change_info(state_dir: &Path) -> Option<PendingNetworkChange> {
    let priv_dir = privileged_state_dir(state_dir);
    let path = priv_dir.join(PENDING_FILE);
    if reject_symlink_with_ancestors(&path).is_err() {
        return None;
    }
    let raw = std::fs::read_to_string(path).ok()?;
    let pending: PendingNetworkChange = serde_json::from_str(&raw).ok()?;
    if validate_managed_interface(&pending.iface).is_err()
        || !is_valid_rollback_unit(&pending.unit_name)
    {
        return None;
    }
    Some(pending)
}

/// Reescribe `/etc/resolv.conf` preservando directivas no-`nameserver`.
pub fn render_resolv_conf(current: &str, servers: &[String]) -> String {
    let mut lines: Vec<String> = current
        .lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            !trimmed.starts_with("nameserver ") && trimmed != "nameserver"
        })
        .map(ToString::to_string)
        .collect();
    for srv in servers {
        lines.push(format!("nameserver {srv}"));
    }
    let mut out = lines.join("\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Actualiza `dns-nameservers` en `/etc/network/interfaces` sobre la primera estrofa `static` no-`lo`.
pub fn update_interfaces_dns(raw: &str, servers: &[String]) -> Option<String> {
    let dns_line = format!("    dns-nameservers {}", servers.join(" "));
    let lines: Vec<&str> = raw.lines().collect();
    let mut out = Vec::with_capacity(lines.len() + 1);
    let mut in_static_iface = false;
    let mut inserted_dns = false;
    let mut touched_any_static = false;

    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with("iface ") {
            if in_static_iface && !inserted_dns {
                out.push(dns_line.clone());
                inserted_dns = true;
            }
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            in_static_iface =
                parts.len() >= 4 && parts[1] != "lo" && parts[2] == "inet" && parts[3] == "static";
            if in_static_iface {
                touched_any_static = true;
                inserted_dns = false;
            }
            out.push(line.to_string());
            continue;
        }
        if trimmed.starts_with("auto ")
            || trimmed.starts_with("allow-")
            || trimmed.starts_with("source")
        {
            if in_static_iface && !inserted_dns {
                out.push(dns_line.clone());
                inserted_dns = true;
            }
            in_static_iface = false;
            out.push(line.to_string());
            continue;
        }
        if in_static_iface && trimmed.starts_with("dns-nameservers") {
            if !inserted_dns {
                out.push(dns_line.clone());
                inserted_dns = true;
            }
            continue;
        }
        out.push(line.to_string());
    }
    if in_static_iface && !inserted_dns {
        out.push(dns_line);
    }

    if !touched_any_static {
        return None;
    }
    let mut rendered = out.join("\n");
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    Some(rendered)
}

/// Actualiza o inserta una estrofa `iface <name> inet static|dhcp` en `/etc/network/interfaces`.
pub fn rewrite_interfaces_stanza(
    raw: &str,
    iface: &str,
    mode: &str,
    cidr: Option<&str>,
    gateway: Option<&str>,
    mtu: Option<u32>,
    existing_dns: &[String],
) -> NasResult<String> {
    let iface = validate_managed_interface(iface)?;
    let mut new_stanza = vec![format!("auto {iface}")];
    let mut preserved_dns: Option<String> = None;

    // Extraer dns-nameservers previo de esa misma estrofa si existía.
    let mut scanning_target = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("iface ") {
            let target_name = rest.split_whitespace().next().unwrap_or("");
            scanning_target = target_name == iface;
        } else if trimmed.starts_with("auto ")
            || trimmed.starts_with("allow-")
            || trimmed.starts_with("source")
        {
            scanning_target = false;
        } else if scanning_target && trimmed.starts_with("dns-nameservers") {
            preserved_dns = Some(trimmed.to_string());
        }
    }

    match mode {
        "static" => {
            let cidr_val = cidr.ok_or_else(|| {
                NasError::Invalid("la configuración estática requiere dirección CIDR".into())
            })?;
            new_stanza.push(format!("iface {iface} inet static"));
            new_stanza.push(format!("    address {cidr_val}"));
            if let Some(gw) = gateway.filter(|g| !g.trim().is_empty()) {
                new_stanza.push(format!("    gateway {}", gw.trim()));
            }
            if let Some(dns_line) = preserved_dns {
                new_stanza.push(format!("    {dns_line}"));
            } else if !existing_dns.is_empty() {
                new_stanza.push(format!("    dns-nameservers {}", existing_dns.join(" ")));
            }
            if let Some(m) = mtu {
                new_stanza.push(format!("    mtu {m}"));
            }
        }
        "dhcp" => {
            new_stanza.push(format!("iface {iface} inet dhcp"));
            if let Some(m) = mtu {
                new_stanza.push(format!("    mtu {m}"));
            }
        }
        other => {
            return Err(NasError::Invalid(format!(
                "modo de interfaz inválido: '{other}' (usa 'static' o 'dhcp')"
            )));
        }
    }

    let mut out = Vec::new();
    let mut skip_iface_block = false;
    let mut replaced = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == format!("auto {iface}") || trimmed == format!("allow-hotplug {iface}") {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("iface ") {
            let name = rest.split_whitespace().next().unwrap_or("");
            if name == iface {
                skip_iface_block = true;
                if !replaced {
                    out.extend(new_stanza.iter().cloned());
                    replaced = true;
                }
                continue;
            }
            skip_iface_block = false;
        } else if trimmed.starts_with("auto ")
            || trimmed.starts_with("allow-")
            || trimmed.starts_with("source")
        {
            skip_iface_block = false;
        }

        if !skip_iface_block {
            out.push(line.to_string());
        }
    }

    if !replaced {
        if !out.is_empty() && !out.last().is_some_and(|l| l.is_empty()) {
            out.push(String::new());
        }
        out.extend(new_stanza);
    }

    let mut rendered = out.join("\n");
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    Ok(rendered)
}
