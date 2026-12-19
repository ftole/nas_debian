//! Telemetría avanzada de red (contadores, vecinos, conexiones y sondeo activo).

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::Path;
use std::time::{Duration, Instant};

use nas_core::{NasError, NasResult};
use nas_exec::{CommandSpec, Runner};
use serde::{Deserialize, Serialize};

use crate::parsers::{ip, ss};

/// Vecino ARP/NDP detectado en la red local.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeighborEntry {
    /// Dirección IP del vecino.
    pub ip: String,
    /// Interfaz por la que se aprendió.
    pub iface: String,
    /// Dirección MAC si fue resuelta.
    #[serde(default)]
    pub mac: Option<String>,
    /// Estado NUD (`REACHABLE`, `STALE`, `DELAY`, `PROBE`, etc.).
    pub state: String,
}

/// Conexión TCP establecida hacia puertos críticos del NAS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveConnection {
    /// Puerto local del servicio NAS.
    pub local_port: u16,
    /// Servicio asociado (`smbd`, `sshd`, `nginx`, etc.).
    #[serde(default)]
    pub service: Option<String>,
    /// Dirección IP remota del cliente.
    pub remote_ip: String,
    /// Puerto remoto del cliente.
    pub remote_port: u16,
}

/// Resultado de un sondeo activo de conectividad (`ping` o resolución `dns`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetworkProbeResult {
    /// Indica si la prueba fue exitosa.
    pub ok: bool,
    /// Tipo de prueba ejecutada (`ping` o `dns`).
    pub kind: String,
    /// Objetivo validado de la prueba.
    pub target: String,
    /// Resumen legible para el administrador.
    pub summary: String,
    /// Latencia estimada en milisegundos, si aplica.
    #[serde(default)]
    pub latency_ms: Option<f64>,
    /// Direcciones resueltas (para `dns`).
    #[serde(default)]
    pub resolved: Vec<String>,
}

/// Resultado de comprobación en vivo de un servidor DNS candidato (formato, latencia y proveedor/hostname).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DnsServerCheckResult {
    /// IPv4 validada del servidor DNS consultado.
    pub ip: String,
    /// Indica si respondió a una consulta DNS real en el puerto 53 UDP.
    pub reachable: bool,
    /// Latencia medida en milisegundos, si respondió.
    #[serde(default)]
    pub latency_ms: Option<f64>,
    /// Nombre DNS inverso (PTR) resuelto, si existe.
    #[serde(default)]
    pub hostname: Option<String>,
    /// Proveedor o descripción legible (ej. `Google Public DNS`, `Servidor DNS local`).
    pub provider: String,
    /// Resumen legible en español.
    pub summary: String,
}

#[derive(Debug, Deserialize)]
struct RawNeighbor {
    #[serde(default)]
    dst: Option<String>,
    #[serde(default)]
    dev: Option<String>,
    #[serde(default)]
    lladdr: Option<String>,
    #[serde(default)]
    state: Vec<String>,
}

fn read_sysfs_u64(path: &str) -> Option<u64> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn read_sysfs_bool(path: &str) -> Option<bool> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| match s.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        })
}

/// Comprueba si `ethtool` está disponible en el sistema.
pub fn ethtool_available() -> bool {
    Path::new("/usr/sbin/ethtool").is_file()
        || Path::new("/sbin/ethtool").is_file()
        || Path::new("/usr/bin/ethtool").is_file()
}

/// Parsea `duplex`, `link_detected` y `wol` de la salida textual de `ethtool <iface>`.
pub fn parse_ethtool_output(text: &str) -> (Option<String>, Option<bool>, Option<String>) {
    let mut duplex = None;
    let mut link = None;
    let mut wol = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("Duplex:") {
            let v = val.trim();
            if !v.is_empty() && !v.eq_ignore_ascii_case("Unknown!") {
                duplex = Some(v.to_string());
            }
        } else if let Some(val) = trimmed.strip_prefix("Link detected:") {
            let v = val.trim();
            if v.eq_ignore_ascii_case("yes") {
                link = Some(true);
            } else if v.eq_ignore_ascii_case("no") {
                link = Some(false);
            }
        } else if let Some(val) = trimmed.strip_prefix("Wake-on:") {
            let v = val.trim();
            if !v.is_empty() {
                wol = Some(v.to_string());
            }
        }
    }

    (duplex, link, wol)
}

/// Enriquece una interfaz con estadísticas de `/sys/class/net` y `ethtool` (si existe).
pub fn populate_interface_telemetry(iface: &mut ip::Interface, runner: &Runner) {
    let name = &iface.name;
    if !is_safe_iface_name(name) {
        return;
    }

    let base = format!("/sys/class/net/{name}/statistics");
    iface.rx_bytes = read_sysfs_u64(&format!("{base}/rx_bytes"));
    iface.tx_bytes = read_sysfs_u64(&format!("{base}/tx_bytes"));
    iface.rx_errors = read_sysfs_u64(&format!("{base}/rx_errors"));
    iface.tx_errors = read_sysfs_u64(&format!("{base}/tx_errors"));
    iface.rx_dropped = read_sysfs_u64(&format!("{base}/rx_dropped"));
    iface.tx_dropped = read_sysfs_u64(&format!("{base}/tx_dropped"));
    iface.link_detected = read_sysfs_bool(&format!("/sys/class/net/{name}/carrier"));

    let is_virtual = name == "lo"
        || name.starts_with("docker")
        || name.starts_with("veth")
        || name.starts_with("virbr")
        || name.starts_with("br-")
        || name.starts_with("tun")
        || name.starts_with("tap")
        || name.starts_with("wg")
        || name.starts_with("tailscale");

    if !is_virtual && ethtool_available() {
        if let Ok(out) = runner.run(
            &CommandSpec::new("ethtool")
                .arg(name)
                .timeout(Duration::from_secs(4)),
        ) {
            if out.is_success() || !out.stdout.is_empty() {
                let (duplex, link, wol) = parse_ethtool_output(&out.stdout);
                if duplex.is_some() {
                    iface.duplex = duplex;
                }
                if link.is_some() {
                    iface.link_detected = link;
                }
                iface.wol = wol;
            }
        }
    }
}

/// Parsea `ip -j -4 neigh show` excluyendo entradas fallidas o sin dirección.
pub fn parse_neighbors_json(raw: &str) -> Vec<NeighborEntry> {
    let Ok(items) = serde_json::from_str::<Vec<RawNeighbor>>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(ip) = item.dst.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let Some(iface) = item.dev.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let state = item
            .state
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| "UNKNOWN".to_string());
        if state.eq_ignore_ascii_case("FAILED") || state.eq_ignore_ascii_case("NOARP") {
            continue;
        }
        out.push(NeighborEntry {
            ip,
            iface,
            mac: item.lladdr.filter(|m| !m.is_empty()),
            state,
        });
        if out.len() >= 32 {
            break;
        }
    }
    out
}

fn split_host_port(addr: &str) -> Option<(&str, u16)> {
    let clean = addr.trim().trim_start_matches('[');
    let (host_raw, port_raw) = clean.rsplit_once(':')?;
    let host = host_raw.trim_end_matches(']').split('%').next()?.trim();
    let port = port_raw.parse::<u16>().ok()?;
    Some((host, port))
}

/// Parsea `ss -H -tn state established` filtrando conexiones hacia puertos NAS relevantes.
pub fn parse_established_connections(raw: &str) -> Vec<ActiveConnection> {
    const RELEVANT_PORTS: &[u16] = &[22, 80, 139, 443, 445];
    let mut out = Vec::new();
    for line in raw.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let Some((_, local_port)) = split_host_port(cols[2]) else {
            continue;
        };
        if !RELEVANT_PORTS.contains(&local_port) {
            continue;
        }
        let Some((remote_ip, remote_port)) = split_host_port(cols[3]) else {
            continue;
        };
        if remote_ip.is_empty() || remote_ip == "127.0.0.1" || remote_ip == "::1" {
            continue;
        }
        out.push(ActiveConnection {
            local_port,
            service: ss::service_for_port(local_port).map(str::to_string),
            remote_ip: remote_ip.to_string(),
            remote_port,
        });
        if out.len() >= 40 {
            break;
        }
    }
    out
}

/// Detecta si el servidor está unido a Active Directory para bloquear ediciones de identidad.
pub fn detect_ad_joined(runner: &Runner, samba_conf_path: &Path) -> bool {
    if let Ok(text) = std::fs::read_to_string(samba_conf_path) {
        if text.lines().any(|line| {
            let clean = line.trim().to_ascii_lowercase();
            clean.starts_with("security") && clean.contains("ads")
        }) {
            return true;
        }
    }
    runner
        .run(
            &CommandSpec::new("realm")
                .arg("list")
                .timeout(Duration::from_secs(4)),
        )
        .ok()
        .is_some_and(|out| out.is_success() && !out.stdout.trim().is_empty())
}

pub(crate) fn is_safe_iface_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 15
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Valida un destino IPv4 o hostname RFC-1123 seguro para sondeos activos.
pub fn validate_probe_target(raw: &str) -> NasResult<String> {
    let target = raw.trim();
    if target.is_empty() || target.len() > 253 {
        return Err(NasError::Invalid(
            "destino de prueba vacío o demasiado largo".into(),
        ));
    }
    if target.starts_with('-') || target.contains("..") {
        return Err(NasError::Invalid(
            "destino de prueba inválido (sintaxis no permitida)".into(),
        ));
    }
    if target.parse::<Ipv4Addr>().is_ok() {
        return Ok(target.to_string());
    }
    let valid_host = target.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    });
    if !valid_host {
        return Err(NasError::Invalid(format!(
            "destino de prueba inválido: '{target}'"
        )));
    }
    Ok(target.to_string())
}

fn parse_ping_avg_ms(stdout: &str) -> Option<f64> {
    for line in stdout.lines() {
        if let Some(idx) = line.find('=') {
            if line.contains("rtt ") || line.contains("round-trip ") {
                let stats = line[idx + 1..].trim();
                let mut parts = stats.split('/');
                let _min = parts.next()?;
                let avg = parts.next()?;
                return avg.trim().parse::<f64>().ok();
            }
        }
    }
    None
}

/// Ejecuta un diagnóstico activo seguro (`ping` o `dns`) sin invocación de shell.
pub fn probe_connectivity(
    runner: &Runner,
    kind: &str,
    raw_target: &str,
) -> NasResult<NetworkProbeResult> {
    let target = validate_probe_target(raw_target)?;
    let kind_clean = kind.trim().to_ascii_lowercase();

    match kind_clean.as_str() {
        "ping" => {
            let start = Instant::now();
            let out = runner.run(
                &CommandSpec::new("ping")
                    .args(["-c", "3", "-W", "2", "-n", &target])
                    .timeout(Duration::from_secs(10)),
            )?;
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            let avg = parse_ping_avg_ms(&out.stdout);
            let ok = out.is_success();
            let summary = if ok {
                match avg {
                    Some(ms) => {
                        format!("Respuesta ICMP correcta hacia {target} ({ms:.1} ms promedio).")
                    }
                    None => format!("Respuesta ICMP correcta hacia {target}."),
                }
            } else {
                format!("Sin respuesta ICMP de {target} (100% paquetes perdidos o inalcanzable).")
            };
            Ok(NetworkProbeResult {
                ok,
                kind: "ping".to_string(),
                target,
                summary,
                latency_ms: avg.or(Some(elapsed_ms)),
                resolved: Vec::new(),
            })
        }
        "dns" => {
            let start = Instant::now();
            let out = runner.run(
                &CommandSpec::new("getent")
                    .args(["ahosts", &target])
                    .timeout(Duration::from_secs(8)),
            )?;
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            let mut resolved = Vec::new();
            for line in out.stdout.lines() {
                if let Some(ip) = line.split_whitespace().next() {
                    if !ip.is_empty() && !resolved.iter().any(|r| r == ip) {
                        resolved.push(ip.to_string());
                    }
                }
            }
            let ok = out.is_success() && !resolved.is_empty();
            let summary = if ok {
                format!(
                    "Resolución DNS correcta para {target}: {}",
                    resolved.join(", ")
                )
            } else {
                format!("No se pudo resolver el nombre '{target}' con el DNS actual.")
            };
            Ok(NetworkProbeResult {
                ok,
                kind: "dns".to_string(),
                target,
                summary,
                latency_ms: Some((elapsed_ms * 10.0).round() / 10.0),
                resolved,
            })
        }
        other => Err(NasError::Invalid(format!(
            "tipo de sondeo no soportado: '{other}' (usa 'ping' o 'dns')"
        ))),
    }
}

fn known_dns_provider(ip: Ipv4Addr) -> Option<(&'static str, &'static str)> {
    match ip.octets() {
        [8, 8, 8, 8] | [8, 8, 4, 4] => Some(("Google Public DNS", "dns.google")),
        [1, 1, 1, 1] | [1, 0, 0, 1] => Some(("Cloudflare DNS", "one.one.one.one")),
        [9, 9, 9, 9] | [149, 112, 112, 112] => Some(("Quad9 Security DNS", "dns.quad9.net")),
        [208, 67, 222, 222] | [208, 67, 220, 220] => {
            Some(("Cisco OpenDNS", "resolver1.opendns.com"))
        }
        _ => None,
    }
}

/// Construye una consulta DNS UDP mínima estándar (RFC 1035).
pub fn build_dns_query(txid: u16, qname: &str, qtype: u16) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(64);
    pkt.extend_from_slice(&txid.to_be_bytes());
    pkt.extend_from_slice(&0x0100u16.to_be_bytes()); // Recursion Desired
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT = 1
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT
    pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT

    if qname == "." || qname.is_empty() {
        pkt.push(0);
    } else {
        for label in qname.trim_end_matches('.').split('.') {
            let bytes = label.as_bytes();
            let len = bytes.len().min(63);
            pkt.push(len as u8);
            pkt.extend_from_slice(&bytes[..len]);
        }
        pkt.push(0);
    }

    pkt.extend_from_slice(&qtype.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QCLASS = IN
    pkt
}

fn read_dns_name(buf: &[u8], mut offset: usize, mut depth: u8) -> Option<(String, usize)> {
    if depth > 8 || offset >= buf.len() {
        return None;
    }
    let mut labels = Vec::new();
    let mut jumped = false;
    let mut next_after = offset;

    loop {
        if offset >= buf.len() {
            return None;
        }
        let len = buf[offset];
        if len == 0 {
            if !jumped {
                next_after = offset + 1;
            }
            break;
        }
        if (len & 0xC0) == 0xC0 {
            if offset + 1 >= buf.len() || depth >= 8 {
                return None;
            }
            let ptr = ((usize::from(len & 0x3F)) << 8) | usize::from(buf[offset + 1]);
            if !jumped {
                next_after = offset + 2;
            }
            depth += 1;
            offset = ptr;
            jumped = true;
            continue;
        }
        let label_len = usize::from(len);
        let start = offset + 1;
        let end = start + label_len;
        if end > buf.len() {
            return None;
        }
        let piece = std::str::from_utf8(&buf[start..end]).ok()?;
        labels.push(piece.to_string());
        offset = end;
        if !jumped {
            next_after = offset;
        }
    }

    Some((labels.join("."), next_after))
}

/// Extrae el primer nombre PTR de una respuesta DNS válida.
pub fn parse_dns_ptr_response(buf: &[u8], expected_txid: u16) -> Option<String> {
    if buf.len() < 12 {
        return None;
    }
    let txid = u16::from_be_bytes([buf[0], buf[1]]);
    if txid != expected_txid {
        return None;
    }
    let qdcount = u16::from_be_bytes([buf[4], buf[5]]);
    let ancount = u16::from_be_bytes([buf[6], buf[7]]);
    if ancount == 0 {
        return None;
    }
    let mut pos = 12usize;
    for _ in 0..qdcount {
        let (_, next) = read_dns_name(buf, pos, 0)?;
        pos = next.checked_add(4)?;
        if pos > buf.len() {
            return None;
        }
    }
    for _ in 0..ancount {
        let (_, next) = read_dns_name(buf, pos, 0)?;
        if next + 10 > buf.len() {
            return None;
        }
        let rtype = u16::from_be_bytes([buf[next], buf[next + 1]]);
        let rdlen = usize::from(u16::from_be_bytes([buf[next + 8], buf[next + 9]]));
        let rdata_start = next + 10;
        let rdata_end = rdata_start.checked_add(rdlen)?;
        if rdata_end > buf.len() {
            return None;
        }
        if rtype == 12 {
            let (name, _) = read_dns_name(buf, rdata_start, 0)?;
            if !name.is_empty() {
                return Some(name);
            }
        }
        pos = rdata_end;
    }
    None
}

fn udp_dns_exchange(
    server: Ipv4Addr,
    qname: &str,
    qtype: u16,
    txid: u16,
) -> Option<(Vec<u8>, f64)> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.set_read_timeout(Some(Duration::from_millis(1200)))
        .ok()?;
    sock.set_write_timeout(Some(Duration::from_millis(1200)))
        .ok()?;
    let addr = SocketAddr::from((server, 53));
    let query = build_dns_query(txid, qname, qtype);
    let start = Instant::now();
    sock.send_to(&query, addr).ok()?;
    let mut buf = [0u8; 512];
    let (n, _) = sock.recv_from(&mut buf).ok()?;
    let ms = (start.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0;
    if n < 12 || u16::from_be_bytes([buf[0], buf[1]]) != txid {
        return None;
    }
    Some((buf[..n].to_vec(), ms))
}

/// Verifica un servidor DNS candidato por UDP:53, mide latencia y resuelve proveedor/nombre inverso.
pub fn check_dns_server(runner: &Runner, raw_ip: &str) -> NasResult<DnsServerCheckResult> {
    let clean = raw_ip.trim();
    let ip: Ipv4Addr = clean
        .parse()
        .map_err(|_| NasError::Invalid(format!("IPv4 de servidor DNS inválida: '{clean}'")))?;
    if ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast() {
        return Err(NasError::Invalid(format!(
            "dirección IPv4 de DNS no permitida: '{clean}'"
        )));
    }

    let octets = ip.octets();
    let ptr_name = format!(
        "{}.{}.{}.{}.in-addr.arpa",
        octets[3], octets[2], octets[1], octets[0]
    );

    let mut reachable = false;
    let mut latency_ms = None;
    let mut hostname = None;

    if let Some((pkt, ms)) = udp_dns_exchange(ip, &ptr_name, 12, 0x4E41) {
        reachable = true;
        latency_ms = Some(ms);
        hostname = parse_dns_ptr_response(&pkt, 0x4E41);
    } else if let Some((_, ms)) = udp_dns_exchange(ip, ".", 2, 0x4E42) {
        reachable = true;
        latency_ms = Some(ms);
    }

    if hostname.is_none() {
        if let Ok(out) = runner.run(
            &CommandSpec::new("getent")
                .args(["hosts", &ip.to_string()])
                .timeout(Duration::from_secs(2)),
        ) {
            if out.is_success() {
                if let Some(name) = out.stdout.split_whitespace().nth(1) {
                    if !name.is_empty() && name != ip.to_string() {
                        hostname = Some(name.to_string());
                    }
                }
            }
        }
    }

    let known = known_dns_provider(ip);
    if hostname.is_none() {
        hostname = known.map(|(_, host)| host.to_string());
    }

    let provider = if let Some((prov, _)) = known {
        prov.to_string()
    } else if let Some(host) = &hostname {
        host.clone()
    } else if ip.is_private() || ip.is_loopback() {
        "Servidor DNS de red local".to_string()
    } else {
        "Servidor DNS público".to_string()
    };

    let summary = match (reachable, latency_ms, &hostname) {
        (true, Some(ms), Some(host)) => {
            format!("{provider} ({host}) · Responde en {ms:.1} ms")
        }
        (true, Some(ms), None) => {
            format!("{provider} · Responde en el puerto 53 ({ms:.1} ms)")
        }
        (true, None, Some(host)) => {
            format!("{provider} ({host}) · Responde en el puerto 53")
        }
        (true, None, None) => {
            format!("{provider} · Responde en el puerto 53")
        }
        (false, _, Some(host)) => {
            format!("{provider} ({host}) · Sin respuesta UDP:53 desde este servidor (posible entorno sin salida externa)")
        }
        (false, _, None) => {
            format!("{provider} · Formato IPv4 válido, sin respuesta UDP:53 en 1.2 s")
        }
    };

    Ok(DnsServerCheckResult {
        ip: ip.to_string(),
        reachable,
        latency_ms,
        hostname,
        provider,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsea_salida_ethtool_y_vecinos_y_conexiones() {
        let eth = "\
Settings for eno1:
\tSpeed: 1000Mb/s
\tDuplex: Full
\tWake-on: g
\tLink detected: yes
";
        let (duplex, link, wol) = parse_ethtool_output(eth);
        assert_eq!(duplex.as_deref(), Some("Full"));
        assert_eq!(link, Some(true));
        assert_eq!(wol.as_deref(), Some("g"));

        let neigh_raw = r#"[
          {"dst":"10.10.1.1","dev":"eno1","lladdr":"aa:bb:cc:dd:ee:ff","state":["REACHABLE"]},
          {"dst":"10.10.1.99","dev":"eno1","state":["FAILED"]}
        ]"#;
        let neigh = parse_neighbors_json(neigh_raw);
        assert_eq!(neigh.len(), 1);
        assert_eq!(neigh[0].ip, "10.10.1.1");
        assert_eq!(neigh[0].mac.as_deref(), Some("aa:bb:cc:dd:ee:ff"));

        let ss_raw = "\
0 0 10.10.1.222:445 10.10.1.55:51234
0 0 10.10.1.222:22 10.10.1.10:49100
0 0 127.0.0.1:8080 127.0.0.1:44000
";
        let conns = parse_established_connections(ss_raw);
        assert_eq!(conns.len(), 2);
        assert_eq!(conns[0].service.as_deref(), Some("smbd"));
        assert_eq!(conns[1].service.as_deref(), Some("sshd"));
    }

    #[test]
    fn valida_destinos_sondeo_rechazando_inyeccion() {
        assert!(validate_probe_target("10.10.1.1").is_ok());
        assert!(validate_probe_target("nas.local").is_ok());
        assert!(validate_probe_target("-c").is_err());
        assert!(validate_probe_target("10.10.1.1; rm -rf /").is_err());
        assert!(validate_probe_target("../etc/passwd").is_err());
        assert!(validate_probe_target("").is_err());
    }

    #[test]
    fn parsea_promedio_ping() {
        let out = "rtt min/avg/max/mdev = 0.211/0.345/0.512/0.098 ms\n";
        assert_eq!(parse_ping_avg_ms(out), Some(0.345));
    }

    #[test]
    fn construye_y_parsea_consulta_dns_ptr() {
        let query = build_dns_query(0x1234, "8.8.8.8.in-addr.arpa", 12);
        assert_eq!(&query[0..2], &[0x12, 0x34]);
        assert!(query.len() > 20);

        // Respuesta DNS sintética con ANCOUNT=1 PTR -> "dns.google"
        let mut resp = query.clone();
        resp[2] = 0x81;
        resp[3] = 0x80;
        resp[7] = 1; // ancount = 1
                     // NAME pointer al offset 12 (0xC00C)
        resp.extend_from_slice(&[0xC0, 0x0C]);
        resp.extend_from_slice(&12u16.to_be_bytes()); // TYPE PTR
        resp.extend_from_slice(&1u16.to_be_bytes()); // CLASS IN
        resp.extend_from_slice(&60u32.to_be_bytes()); // TTL
        let rdata: &[u8] = &[
            3, b'd', b'n', b's', 6, b'g', b'o', b'o', b'g', b'l', b'e', 0,
        ];
        resp.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        resp.extend_from_slice(rdata);

        let parsed = parse_dns_ptr_response(&resp, 0x1234);
        assert_eq!(parsed.as_deref(), Some("dns.google"));
        assert_eq!(
            known_dns_provider(Ipv4Addr::new(8, 8, 8, 8)).map(|x| x.0),
            Some("Google Public DNS")
        );
    }

    #[test]
    fn rechaza_bucle_puntero_compresion_dns() {
        let query = build_dns_query(0x5678, "1.1.1.1.in-addr.arpa", 12);
        let mut resp = query;
        resp[2] = 0x81;
        resp[3] = 0x80;
        resp[7] = 1;
        // Bucle directo al propio offset dentro de NAME (0xC00C en offset 12.. o puntero auto-referenciado).
        let loop_ptr_offset = resp.len();
        let hi = 0xC0 | ((loop_ptr_offset >> 8) as u8 & 0x3F);
        let lo = (loop_ptr_offset & 0xFF) as u8;
        resp.extend_from_slice(&[hi, lo]);
        assert_eq!(parse_dns_ptr_response(&resp, 0x5678), None);
    }
}
