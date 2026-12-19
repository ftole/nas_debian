//! Gestión segura de reglas de cortafuegos (`ufw`) con protección de puertos críticos.

use std::path::Path;
use std::time::Duration;

use nas_core::{NasError, NasResult};
use nas_exec::{CommandSpec, Runner};
use serde::{Deserialize, Serialize};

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

    let enabled_file = crate::helpers::fs::parse_ufw_conf_enabled(Path::new("/etc/ufw/ufw.conf"));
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
