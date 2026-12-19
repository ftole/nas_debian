//! Helper privilegiado para gestión segura de red con protección anti-rotura
//! y reversión automática (*Confirm-or-Revert* en 90 segundos).

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nas_core::{NasError, NasPaths, NasResult};
use nas_exec::{CommandSpec, Runner};
use serde::{Deserialize, Serialize};

use crate::helpers::samba::{atomic_install_bytes, create_unique_temp_in_dir};
use crate::network::telemetry::{detect_ad_joined, is_safe_iface_name};

const PENDING_FILE: &str = "network_pending.json";
const BACKUP_FILE: &str = "network_interfaces.bak";
const ROLLBACK_TIMEOUT_SECS: i64 = 90;

/// Directorio aislado controlado por `root` para estado privilegiado de red y auditoría.
/// En producción usa `/var/lib/nas-root` (fuera de `/var/lib/nas`, propiedad de `nas-web`).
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
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| NasError::io(&dir, e))?;
    }
    Ok(dir)
}

fn is_valid_rollback_unit(unit_name: &str) -> bool {
    unit_name
        .strip_prefix("nas-net-rollback-")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
}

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

fn reject_symlink(path: &Path) -> NasResult<()> {
    reject_symlink_with_ancestors(path)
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

/// Regla individual de cortafuegos (UFW) con descripción funcional.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallRule {
    /// Puerto de red.
    pub port: u16,
    /// Protocolo (`tcp` o `udp`).
    pub proto: String,
    /// Acción (`ALLOW`, `DENY`, `REJECT`, `LIMIT`).
    pub action: String,
    /// Origen autorizado (`Anywhere` o subred CIDR).
    pub from: String,
    /// Comentario o descripción legible de su función.
    pub comment: String,
    /// Indica si la regla pertenece a servicios críticos protegidos contra eliminación.
    pub protected: bool,
}

/// Estado y reglas vigentes del cortafuegos UFW.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallRulesStatus {
    /// Indica si el cortafuegos está activo.
    pub active: bool,
    /// Indica si el binario `ufw` está instalado en el sistema.
    pub ufw_installed: bool,
    /// Lista de reglas activas configuradas.
    pub rules: Vec<FirewallRule>,
}

/// Devuelve `true` para puertos esenciales cuyo cierre dejaría inaccesible el servidor.
pub fn is_protected_port(port: u16) -> bool {
    matches!(port, 22 | 80 | 443 | 137 | 138 | 139 | 445 | 3702 | 5355)
}

/// Devuelve la descripción funcional estándar de puertos conocidos del NAS.
pub fn default_port_description(port: u16) -> &'static str {
    match port {
        22 => "Consola administrativa remota SSH (protegido)",
        80 => "Redirección automática web HTTP a HTTPS (protegido)",
        443 => "Portal web administrativo seguro HTTPS (protegido)",
        137 | 138 => "Resolución de nombres NetBIOS Samba (protegido)",
        139 | 445 => "Compartición de archivos Windows SMB (protegido)",
        3702 | 5355 => "Descubrimiento automático en Windows WSDD2 (protegido)",
        53 => "Resolución de nombres DNS",
        123 => "Sincronización horaria NTP",
        8080 => "Servicio interno nas-web (solo loopback)",
        _ => "Regla personalizada de cortafuegos",
    }
}

/// Valida un comentario funcional para reglas UFW (3..=64 caracteres sin metacaracteres).
pub fn validate_firewall_comment(raw: &str) -> NasResult<String> {
    let clean = raw.trim();
    if clean.chars().count() < 3 || clean.chars().count() > 64 {
        return Err(NasError::Invalid(
            "el comentario debe tener entre 3 y 64 caracteres explicando la función del puerto"
                .into(),
        ));
    }
    let valid = clean
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | ',' | '_' | '-' | '/' | '(' | ')'));
    if !valid {
        return Err(NasError::Invalid(
            "el comentario contiene caracteres no permitidos (usa letras, números, espacios o . , _ - / ( ))"
                .into(),
        ));
    }
    Ok(clean.to_string())
}

fn validate_port_proto(port: u16, raw_proto: &str) -> NasResult<String> {
    if port == 0 {
        return Err(NasError::Invalid(
            "el puerto debe estar entre 1 y 65535".into(),
        ));
    }
    let proto = raw_proto.trim().to_ascii_lowercase();
    if proto != "tcp" && proto != "udp" {
        return Err(NasError::Invalid(
            "el protocolo debe ser 'tcp' o 'udp'".into(),
        ));
    }
    Ok(proto)
}

/// Parsea la salida de `ufw status` en estado activo y lista de reglas IPv4.
pub fn parse_ufw_status_output(raw: &str) -> (bool, Vec<FirewallRule>) {
    let active = raw
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case("Status: active"));
    let mut rules = Vec::new();
    let mut in_table = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("--") {
            in_table = true;
            continue;
        }
        if !in_table || trimmed.is_empty() {
            continue;
        }
        if trimmed.contains("(v6)") {
            continue;
        }

        let (main_part, raw_comment) = match trimmed.split_once('#') {
            Some((left, right)) => (left.trim(), Some(right.trim().to_string())),
            None => (trimmed, None),
        };
        let cols: Vec<&str> = main_part.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let target = cols[0];
        let Some((port_str, proto_str)) = target.split_once('/') else {
            continue;
        };
        let Ok(port) = port_str.parse::<u16>() else {
            continue;
        };
        let proto = proto_str.to_ascii_lowercase();
        if proto != "tcp" && proto != "udp" {
            continue;
        }

        let action = cols[1].to_string();
        let from = cols.last().copied().unwrap_or("Anywhere").to_string();
        let comment = raw_comment
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| default_port_description(port).to_string());
        let protected = is_protected_port(port)
            || comment.to_ascii_lowercase().contains("anti-lockout")
            || comment.to_ascii_lowercase().contains("nas-");

        if !rules
            .iter()
            .any(|r: &FirewallRule| r.port == port && r.proto == proto && r.from == from)
        {
            rules.push(FirewallRule {
                port,
                proto,
                action,
                from,
                comment,
                protected,
            });
        }
    }

    (active, rules)
}

fn find_ufw_binary() -> Option<&'static str> {
    ["/usr/sbin/ufw", "/usr/bin/ufw", "/sbin/ufw"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
}

/// Consulta el estado y las reglas actuales de UFW.
pub fn list_firewall_rules(runner: &Runner) -> FirewallRulesStatus {
    let ufw_bin = find_ufw_binary();
    if let Some(bin) = ufw_bin {
        if let Ok(out) = runner.run(
            &CommandSpec::new(bin)
                .arg("status")
                .timeout(Duration::from_secs(10)),
        ) {
            if out.is_success() || !out.stdout.is_empty() {
                let (active, rules) = parse_ufw_status_output(&out.stdout);
                return FirewallRulesStatus {
                    active,
                    ufw_installed: true,
                    rules,
                };
            }
        }
    }

    let enabled_file = std::fs::read_to_string("/etc/ufw/ufw.conf").is_ok_and(|raw| {
        raw.lines().any(|line| {
            line.split_once('=').is_some_and(|(k, v)| {
                k.trim().eq_ignore_ascii_case("ENABLED") && v.trim().eq_ignore_ascii_case("yes")
            })
        })
    });
    FirewallRulesStatus {
        active: enabled_file,
        ufw_installed: ufw_bin.is_some(),
        rules: Vec::new(),
    }
}

/// Abre un puerto TCP/UDP en UFW con comentario obligatorio explicando su función.
pub fn open_firewall_port(
    runner: &Runner,
    port: u16,
    raw_proto: &str,
    raw_comment: &str,
) -> NasResult<String> {
    let proto = validate_port_proto(port, raw_proto)?;
    let comment = validate_firewall_comment(raw_comment)?;

    let mut ufw_bin = find_ufw_binary().map(str::to_string);
    if ufw_bin.is_none() {
        crate::deploy::deps::ensure_packages(runner, &["ufw"], false)?;
        ufw_bin = find_ufw_binary().map(str::to_string);
    }
    let Some(bin) = ufw_bin else {
        return Err(NasError::NotFound(
            "el paquete 'ufw' no está disponible tras el aprovisionamiento".into(),
        ));
    };

    let rule_spec = format!("{port}/{proto}");
    let out = runner.run(
        &CommandSpec::new(&bin)
            .args(["allow", &rule_spec, "comment", &comment])
            .timeout(Duration::from_secs(15)),
    )?;
    if !out.is_success() {
        let detail = if out.stderr.trim().is_empty() {
            out.stdout.trim()
        } else {
            out.stderr.trim()
        };
        return Err(NasError::Denied(format!(
            "no se pudo registrar la regla UFW para {rule_spec}: {detail}"
        )));
    }

    Ok(format!("Puerto {rule_spec} habilitado ({comment})"))
}

/// Elimina una regla de puerto de UFW verificando que no pertenezca a servicios críticos.
pub fn remove_firewall_port(runner: &Runner, port: u16, raw_proto: &str) -> NasResult<String> {
    let proto = validate_port_proto(port, raw_proto)?;
    if is_protected_port(port) {
        return Err(NasError::Denied(format!(
            "el puerto {port}/{proto} pertenece a un servicio esencial del servidor y está protegido contra bloqueo o eliminación"
        )));
    }
    let Some(bin) = find_ufw_binary() else {
        return Err(NasError::NotFound("cortafuegos UFW no instalado".into()));
    };

    let rule_spec = format!("{port}/{proto}");
    let out = runner.run(
        &CommandSpec::new(bin)
            .args(["--force", "delete", "allow", &rule_spec])
            .timeout(Duration::from_secs(15)),
    )?;
    if !out.is_success() {
        let detail = if out.stderr.trim().is_empty() {
            out.stdout.trim()
        } else {
            out.stderr.trim()
        };
        return Err(NasError::Invalid(format!(
            "no se pudo eliminar la regla {rule_spec}: {detail}"
        )));
    }

    Ok(format!("Regla para puerto {rule_spec} eliminada"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protege_interfaces_y_servicios_criticos() {
        assert!(validate_managed_interface("eno1").is_ok());
        assert!(validate_managed_interface("enp3s0").is_ok());
        assert!(validate_managed_interface("lo").is_err());
        assert!(validate_managed_interface("docker0").is_err());
        assert!(validate_managed_interface("veth123").is_err());
        assert!(validate_managed_interface("../eth0").is_err());

        let runner = Runner::new();
        assert!(control_discovery_service(&runner, "sshd", "restart").is_err());
        assert!(control_discovery_service(&runner, "smbd", "disable").is_err());
        assert!(control_discovery_service(&runner, "nginx", "restart").is_err());
    }

    #[test]
    fn valida_dns_workgroup_cidr_y_gateway_en_subred() {
        assert_eq!(
            parse_dns_servers("10.16.0.23, 10.16.0.60").unwrap(),
            vec!["10.16.0.23", "10.16.0.60"]
        );
        assert!(parse_dns_servers("0.0.0.0").is_err());
        assert!(parse_dns_servers("1.1.1.1,2.2.2.2,3.3.3.3,4.4.4.4").is_err());

        assert!(validate_workgroup("TEAM-JOFRATO").is_ok());
        assert!(validate_workgroup("MAS_DE_QUINCE_CARACTERES").is_err());

        let (ip, prefix) = parse_ipv4_cidr("10.10.1.222/24").unwrap();
        assert!(validate_gateway_in_subnet(ip, prefix, "10.10.1.1").is_ok());
        assert!(validate_gateway_in_subnet(ip, prefix, "192.168.1.1").is_err());
        assert!(validate_gateway_in_subnet(ip, prefix, "10.10.1.222").is_err());
    }

    #[test]
    fn reescribe_interfaces_conservando_lo_y_comentarios() {
        let orig = "\
source /etc/network/interfaces.d/*

# Loopback
auto lo
iface lo inet loopback

# Primaria
auto eno1
iface eno1 inet static
    address 10.10.1.222/24
    gateway 10.10.1.1
    dns-nameservers 10.16.0.23 10.16.0.60
";
        let updated = rewrite_interfaces_stanza(
            orig,
            "eno1",
            "static",
            Some("10.10.1.225/24"),
            Some("10.10.1.1"),
            Some(1500),
            &[],
        )
        .unwrap();
        assert!(updated.contains("iface lo inet loopback"));
        assert!(updated.contains("address 10.10.1.225/24"));
        assert!(updated.contains("dns-nameservers 10.16.0.23 10.16.0.60"));
        assert!(updated.contains("mtu 1500"));
        assert!(!updated.contains("10.10.1.222/24"));

        let orig_with_comment = "\
auto eno1
iface eno1 inet static
    # antiguo gateway
    gateway 10.10.1.99
    address 10.10.1.222/24
";
        let updated_comment =
            rewrite_interfaces_stanza(orig_with_comment, "eno1", "dhcp", None, None, None, &[])
                .unwrap();
        assert!(!updated_comment.contains("10.10.1.99"));
        assert!(!updated_comment.contains("10.10.1.222/24"));
        assert!(updated_comment.contains("iface eno1 inet dhcp"));

        let dns_updated = update_interfaces_dns(orig, &["1.1.1.1".into()]).unwrap();
        assert!(dns_updated.contains("dns-nameservers 1.1.1.1"));
        assert!(!dns_updated.contains("10.16.0.23"));
    }

    #[test]
    fn parsea_reglas_ufw_y_protege_puertos_criticos() {
        let ufw_out = "\
Status: active

To                         Action      From
--                         ------      ----
22/tcp                     ALLOW       Anywhere                   # Acceso SSH
445/tcp                    ALLOW       10.10.1.0/24               # Samba LAN
8088/tcp                   ALLOW       Anywhere                   # Agente monitoreo
";
        let (active, rules) = parse_ufw_status_output(ufw_out);
        assert!(active);
        assert_eq!(rules.len(), 3);
        assert!(rules[0].protected);
        assert!(rules[1].protected);
        assert!(!rules[2].protected);
        assert_eq!(rules[2].comment, "Agente monitoreo");

        assert!(validate_firewall_comment("Agente de respaldo NAS").is_ok());
        assert!(validate_firewall_comment("a").is_err());
        assert!(validate_firewall_comment("test; rm -rf /").is_err());
        assert!(validate_firewall_comment("test 'quote'").is_err());

        let runner = Runner::new();
        assert!(remove_firewall_port(&runner, 22, "tcp").is_err());
        assert!(remove_firewall_port(&runner, 443, "tcp").is_err());
        assert!(remove_firewall_port(&runner, 445, "tcp").is_err());
    }
}
