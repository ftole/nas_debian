//! Vista agregada de red: interfaces, ruta, DNS, Samba, servicios, telemetría y puertos.

pub mod telemetry;

use std::collections::BTreeMap;
use std::time::Duration;

use nas_core::NasPaths;
use nas_exec::{CommandSpec, Runner, SudoMode};
use serde::Serialize;

use crate::helpers::network::{read_pending_change_info, PendingNetworkChange};
use crate::parsers::{ip, resolv, smb, ss};

pub use telemetry::{
    check_dns_server, detect_ad_joined, ethtool_available, parse_established_connections,
    parse_ethtool_output, parse_neighbors_json, populate_interface_telemetry, probe_connectivity,
    ActiveConnection, DnsServerCheckResult, NeighborEntry, NetworkProbeResult,
};

/// Estado del cortafuegos del servidor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FirewallStatus {
    /// Indica si UFW está habilitado.
    pub active: bool,
    /// Indica si las reglas pudieron leerse (requiere privilegios).
    pub rules_visible: bool,
    /// Archivo del que se obtuvo el estado.
    pub source: Option<String>,
}

/// Inventario completo de red consumido por la web y por la CLI.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NetworkOverview {
    /// Nombre del host.
    pub hostname: String,
    /// Nombre NetBIOS efectivo.
    pub netbios: String,
    /// Grupo de trabajo.
    pub workgroup: Option<String>,
    /// Interfaces detectadas.
    pub interfaces: Vec<ip::Interface>,
    /// IPv4 primaria.
    pub primary_ip: Option<String>,
    /// Puerta de enlace por defecto.
    pub gateway: Option<String>,
    /// Servidores DNS.
    pub dns: Vec<String>,
    /// Indica si la ruta por defecto proviene de DHCP.
    pub dhcp: bool,
    /// Configuración efectiva de Samba.
    pub samba: smb::SambaConfig,
    /// Estado de los demonios de red.
    pub services: BTreeMap<String, bool>,
    /// Puertos TCP/UDP en escucha.
    pub listening: Vec<ss::ListeningPort>,
    /// Estado del cortafuegos.
    pub firewall: FirewallStatus,
    /// Sesiones SMB activas, si se pudo consultar.
    pub smb_sessions: Option<u32>,
    /// Hora de la última verificación (`HH:MM:SS`).
    pub generated_at: String,
    /// Marca de tiempo UNIX de la última verificación.
    pub generated_timestamp: i64,
    /// Indica si `ethtool` está instalado para inspección de dúplex y Wake-on-LAN.
    pub ethtool_available: bool,
    /// Indica si el equipo pertenece a Active Directory (bloquea edición de Workgroup/hostname).
    pub is_ad_joined: bool,
    /// Vecinos ARP/NDP detectados recientemente.
    pub neighbors: Vec<NeighborEntry>,
    /// Conexiones TCP establecidas hacia puertos críticos del NAS.
    pub active_connections: Vec<ActiveConnection>,
    /// Cambio de interfaz pendiente de confirmación (auto-reversión en 90 s).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_change: Option<PendingNetworkChange>,
    /// Controles de red protegidos explícitamente por política de seguridad/anti-lockout.
    pub protected_controls: Vec<String>,
}

/// Recolecta el inventario de red; en plataformas no Linux devuelve datos simulados.
pub fn collect(runner: &Runner, paths: &NasPaths) -> NetworkOverview {
    if cfg!(target_os = "linux") {
        collect_linux(runner, paths)
    } else {
        simulated()
    }
}

fn read_optional(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn default_protected_controls(is_ad_joined: bool) -> Vec<String> {
    let mut list = vec![
        "Interfaz loopback (lo) e interfaces virtuales/túneles".to_string(),
        "Configuración, puertos y autenticación SSH (sshd)".to_string(),
        "Cortafuegos UFW y reglas anti-lockout".to_string(),
        "Proxy Nginx TLS y enlace interno nas-web (127.0.0.1:8080)".to_string(),
        "Detención de servicios críticos (smbd / nginx / nas-web)".to_string(),
    ];
    if is_ad_joined {
        list.push("Hostname / NetBIOS / Workgroup (bloqueado por Active Directory)".to_string());
    }
    list
}

fn collect_linux(runner: &Runner, paths: &NasPaths) -> NetworkOverview {
    let hostname = read_optional("/etc/hostname").unwrap_or_else(|| "SRV-NAS".to_string());

    let interfaces = runner
        .run(
            &CommandSpec::new("ip")
                .args(["-j", "addr", "show"])
                .timeout(Duration::from_secs(5)),
        )
        .ok()
        .filter(|out| out.is_success())
        .and_then(|out| ip::parse_interfaces(&out.stdout).ok())
        .map(|mut list| {
            for iface in &mut list {
                iface.speed_mbps = read_optional(&format!("/sys/class/net/{}/speed", iface.name))
                    .and_then(|raw| raw.parse::<u32>().ok())
                    .filter(|speed| *speed > 0);
                populate_interface_telemetry(iface, runner);
            }
            list
        })
        .unwrap_or_default();

    let route = runner
        .run(
            &CommandSpec::new("ip")
                .args(["-j", "route", "show", "default"])
                .timeout(Duration::from_secs(5)),
        )
        .ok()
        .filter(|out| out.is_success())
        .and_then(|out| ip::parse_default_route(&out.stdout).ok())
        .flatten();

    let dns = read_optional("/etc/resolv.conf")
        .map(|text| resolv::parse_nameservers(&text))
        .unwrap_or_default();

    let samba = collect_samba(runner, paths);
    let services = ["smbd", "nmbd", "wsdd2"]
        .into_iter()
        .map(|service| {
            let active = runner
                .run(
                    &CommandSpec::new("systemctl")
                        .args(["is-active", service])
                        .timeout(Duration::from_secs(5)),
                )
                .map(|out| out.stdout == "active")
                .unwrap_or(false);
            (service.to_string(), active)
        })
        .collect();

    let mut listening = runner
        .run(
            &CommandSpec::new("ss")
                .args(["-H", "-tln"])
                .timeout(Duration::from_secs(5)),
        )
        .map(|out| ss::parse_ss(&out.stdout, "tcp"))
        .unwrap_or_default();
    listening.extend(
        runner
            .run(
                &CommandSpec::new("ss")
                    .args(["-H", "-uln"])
                    .timeout(Duration::from_secs(5)),
            )
            .map(|out| ss::parse_ss(&out.stdout, "udp"))
            .unwrap_or_default(),
    );
    listening.sort_by_key(|port| (port.port, port.proto.clone()));

    let neighbors = runner
        .run(
            &CommandSpec::new("ip")
                .args(["-j", "-4", "neigh", "show"])
                .timeout(Duration::from_secs(5)),
        )
        .ok()
        .filter(|out| out.is_success())
        .map(|out| parse_neighbors_json(&out.stdout))
        .unwrap_or_default();

    let active_connections = runner
        .run(
            &CommandSpec::new("ss")
                .args(["-H", "-tn", "state", "established"])
                .timeout(Duration::from_secs(5)),
        )
        .ok()
        .filter(|out| out.is_success())
        .map(|out| parse_established_connections(&out.stdout))
        .unwrap_or_default();

    let is_ad_joined = detect_ad_joined(runner, &paths.samba_conf);
    let pending_change = read_pending_change_info(&paths.state_dir);
    let now = chrono::Local::now();

    NetworkOverview {
        hostname,
        netbios: samba
            .netbios_name
            .clone()
            .unwrap_or_else(|| "SRV-NAS".to_string()),
        workgroup: samba.workgroup.clone(),
        interfaces,
        primary_ip: primary_ip(runner),
        gateway: route.as_ref().and_then(|route| route.gateway.clone()),
        dns,
        dhcp: route.is_some_and(|route| route.dhcp),
        samba,
        services,
        listening,
        firewall: collect_firewall(runner),
        smb_sessions: collect_smb_sessions(runner),
        generated_at: now.format("%H:%M:%S").to_string(),
        generated_timestamp: now.timestamp(),
        ethtool_available: ethtool_available(),
        is_ad_joined,
        neighbors,
        active_connections,
        pending_change,
        protected_controls: default_protected_controls(is_ad_joined),
    }
}

/// Resuelve la dirección IPv4 primaria de la red local del servidor sin depender de sockets a internet.
pub fn primary_ip(runner: &Runner) -> Option<String> {
    if let Ok(out) =
        runner.run(&CommandSpec::new("ip").args(["-4", "-o", "addr", "show", "scope", "global"]))
    {
        if out.is_success() {
            if let Some(ip) = out
                .stdout
                .split_whitespace()
                .skip_while(|token| *token != "inet")
                .nth(1)
                .and_then(|cidr| cidr.split('/').next())
                .filter(|ip| !ip.starts_with("127."))
            {
                return Some(ip.to_string());
            }
        }
    }

    if let Ok(out) = runner.run(&CommandSpec::new("hostname").arg("-I")) {
        if out.is_success() {
            if let Some(first_ip) = out
                .stdout
                .split_whitespace()
                .find(|ip| !ip.starts_with("127.") && !ip.is_empty())
            {
                return Some(first_ip.to_string());
            }
        }
    }

    if let Ok(out) = runner.run(&CommandSpec::new("ip").args(["-j", "-4", "addr", "show"])) {
        if out.is_success() {
            if let Ok(interfaces) = ip::parse_interfaces(&out.stdout) {
                if let Some(ip) = interfaces.into_iter().find_map(|iface| iface.ipv4) {
                    if !ip.starts_with("127.") {
                        return Some(ip);
                    }
                }
            }
        }
    }

    None
}

fn collect_samba(runner: &Runner, paths: &NasPaths) -> smb::SambaConfig {
    let effective = runner
        .run(&CommandSpec::new("testparm").arg("-s"))
        .ok()
        .map(|out| smb::parse_testparm(&out.stdout))
        .filter(|config| config.min_protocol.is_some() || config.max_protocol.is_some());

    let mut config = std::fs::read_to_string(&paths.samba_conf)
        .ok()
        .map(|text| smb::parse_smb_conf(&text))
        .unwrap_or_default();

    if let Some(effective) = effective {
        config.merge_from(&effective);
    }

    config
}

fn collect_firewall(runner: &Runner) -> FirewallStatus {
    let ufw_source = "/etc/ufw/ufw.conf";
    let ufw_active = read_optional(ufw_source).is_some_and(|text| {
        text.lines().any(|line| match line.split_once('=') {
            Some((key, value)) => {
                key.trim().eq_ignore_ascii_case("ENABLED")
                    && value.trim().eq_ignore_ascii_case("yes")
            }
            None => false,
        })
    });

    if ufw_active {
        return FirewallStatus {
            active: true,
            rules_visible: false,
            source: Some(ufw_source.to_string()),
        };
    }

    let nft_active = runner
        .run(&CommandSpec::new("systemctl").args(["is-active", "nftables"]))
        .map(|out| out.stdout.trim() == "active")
        .unwrap_or(false);
    if nft_active {
        return FirewallStatus {
            active: true,
            rules_visible: false,
            source: Some("/etc/nftables.conf".to_string()),
        };
    }

    FirewallStatus {
        active: false,
        rules_visible: false,
        source: if std::path::Path::new(ufw_source).exists() {
            Some(ufw_source.to_string())
        } else {
            None
        },
    }
}

fn collect_smb_sessions(runner: &Runner) -> Option<u32> {
    let output = runner
        .run(
            &CommandSpec::new("smbstatus")
                .args(["-b"])
                .sudo(SudoMode::Passwordless)
                .timeout(std::time::Duration::from_secs(10)),
        )
        .ok()?;

    if !output.is_success() {
        return None;
    }

    Some(
        output
            .stdout
            .lines()
            .filter(|line| line.trim_start().starts_with(|c: char| c.is_ascii_digit()))
            .count() as u32,
    )
}

fn simulated() -> NetworkOverview {
    let now = chrono::Local::now();
    let mut services = BTreeMap::new();
    services.insert("smbd".to_string(), true);
    services.insert("nmbd".to_string(), true);
    services.insert("wsdd2".to_string(), true);

    NetworkOverview {
        hostname: "SRV-NAS".to_string(),
        netbios: "SRV-NAS".to_string(),
        workgroup: Some("TEAM-JOFRATO".to_string()),
        interfaces: vec![ip::Interface {
            name: "eth0".to_string(),
            state: "UP".to_string(),
            ipv4: Some("10.10.1.2".to_string()),
            prefix: Some(24),
            mac: Some("00:11:22:33:44:55".to_string()),
            mtu: Some(1500),
            speed_mbps: Some(1000),
            rx_bytes: Some(1024 * 1024 * 50),
            tx_bytes: Some(1024 * 1024 * 25),
            rx_errors: Some(0),
            tx_errors: Some(0),
            rx_dropped: Some(0),
            tx_dropped: Some(0),
            duplex: Some("Full".to_string()),
            link_detected: Some(true),
            wol: Some("g".to_string()),
        }],
        primary_ip: Some("10.10.1.2".to_string()),
        gateway: Some("10.10.1.1".to_string()),
        dns: vec!["10.16.0.23".to_string(), "10.16.0.60".to_string()],
        dhcp: true,
        samba: smb::SambaConfig {
            workgroup: Some("TEAM-JOFRATO".to_string()),
            netbios_name: Some("SRV-NAS".to_string()),
            min_protocol: Some("smb2_02".to_string()),
            max_protocol: Some("smb3".to_string()),
            signing: Some("required".to_string()),
            encrypt: Some("desired".to_string()),
            netbios_enabled: true,
        },
        services,
        listening: vec![
            ss::ListeningPort {
                port: 22,
                proto: "tcp".to_string(),
                service: Some("sshd".to_string()),
            },
            ss::ListeningPort {
                port: 80,
                proto: "tcp".to_string(),
                service: Some("nginx".to_string()),
            },
            ss::ListeningPort {
                port: 139,
                proto: "tcp".to_string(),
                service: Some("smbd".to_string()),
            },
            ss::ListeningPort {
                port: 443,
                proto: "tcp".to_string(),
                service: Some("nginx".to_string()),
            },
            ss::ListeningPort {
                port: 445,
                proto: "tcp".to_string(),
                service: Some("smbd".to_string()),
            },
            ss::ListeningPort {
                port: 3702,
                proto: "udp".to_string(),
                service: Some("wsdd2".to_string()),
            },
            ss::ListeningPort {
                port: 5355,
                proto: "udp".to_string(),
                service: Some("wsdd2".to_string()),
            },
        ],
        firewall: FirewallStatus {
            active: true,
            rules_visible: false,
            source: Some("/etc/ufw/ufw.conf".to_string()),
        },
        smb_sessions: Some(0),
        generated_at: now.format("%H:%M:%S").to_string(),
        generated_timestamp: now.timestamp(),
        ethtool_available: true,
        is_ad_joined: false,
        neighbors: Vec::new(),
        active_connections: Vec::new(),
        pending_change: None,
        protected_controls: default_protected_controls(false),
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn inventario_simulado_tiene_todos_los_campos() {
        let overview = super::simulated();
        assert!(!overview.hostname.is_empty());
        assert!(!overview.interfaces.is_empty());
        assert!(overview.primary_ip.is_some());
        assert!(overview.samba.min_protocol.is_some());
        assert_eq!(overview.services.len(), 3);
        assert!(!overview.listening.is_empty());
        assert!(!overview.generated_at.is_empty());
        assert!(!overview.protected_controls.is_empty());
    }

    #[test]
    fn puertos_ordenados_y_sin_duplicados() {
        let overview = super::simulated();
        let mut previous = 0;
        let mut seen = std::collections::HashSet::new();
        for port in &overview.listening {
            assert!(port.port >= previous);
            previous = port.port;
            assert!(seen.insert((port.port, port.proto.clone())));
        }
    }
}
