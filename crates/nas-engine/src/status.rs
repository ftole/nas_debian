//! Métricas del sistema (equivalente Rust de `getSystemMetrics` del panel PHP).

use std::path::Path;
use std::sync::OnceLock;

use chrono::{Local, Offset};
use nas_exec::{CommandSpec, Runner};
use serde::Serialize;

/// Métricas de estado del servidor.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SystemMetrics {
    /// Nombre del host.
    pub hostname: String,
    /// Tiempo encendido en formato `Xd Xh Xm`.
    pub uptime: String,
    /// Versión del kernel.
    pub kernel: String,
    /// Distribución del sistema operativo.
    pub os: String,
    /// Modelo de CPU.
    pub cpu_model: String,
    /// Uso de CPU estimado (carga de 1 minuto normalizada).
    pub cpu_usage_pct: f64,
    /// Memoria total en GB.
    pub ram_total_gb: f64,
    /// Memoria usada en GB.
    pub ram_used_gb: f64,
    /// Porcentaje de memoria usada.
    pub ram_usage_pct: f64,
    /// Hora local del servidor (`YYYY-MM-DD HH:MM:SS`).
    pub server_time: String,
    /// Marca de tiempo UNIX del servidor.
    pub server_timestamp: i64,
    /// Zona horaria IANA.
    pub timezone: String,
    /// Abreviatura de la zona horaria.
    pub timezone_abbr: String,
    /// Desplazamiento de la zona horaria en segundos.
    pub timezone_offset: i64,
    /// IPv4 primaria detectada.
    pub ip: Option<String>,
    /// Presupuesto dinámico de recursos detectado en el sistema.
    pub resource_budget: nas_core::ResourceBudget,
}

/// Recolecta las métricas del servidor; en plataformas no Linux devuelve datos simulados.
pub fn collect(runner: &Runner) -> SystemMetrics {
    if cfg!(target_os = "linux") {
        collect_linux(runner)
    } else {
        simulated()
    }
}

fn extract_zoneinfo_name(target: &std::path::Path) -> Option<String> {
    let raw = target.to_string_lossy();
    let (_, rest) = raw.split_once("zoneinfo/")?;
    let trimmed = rest.trim_matches('/').trim();
    let normalized = trimmed
        .strip_prefix("posix/")
        .or_else(|| trimmed.strip_prefix("right/"))
        .unwrap_or(trimmed);
    if normalized.is_empty()
        || normalized.contains("..")
        || normalized.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(normalized.to_string())
}

/// Resuelve la zona horaria IANA del sistema priorizando el enlace `/etc/localtime`.
pub fn resolve_iana_timezone() -> Option<String> {
    if let Ok(target) = std::fs::read_link("/etc/localtime") {
        if let Some(iana) = extract_zoneinfo_name(&target) {
            return Some(iana);
        }
    }
    read_trimmed("/etc/timezone")
}

fn read_trimmed(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn static_hardware_info(runner: &Runner) -> &'static (String, String, usize) {
    static INFO: OnceLock<(String, String, usize)> = OnceLock::new();
    INFO.get_or_init(|| {
        let kernel = read_trimmed("/proc/sys/kernel/osrelease").unwrap_or_else(|| {
            runner
                .run(&CommandSpec::new("uname").arg("-r"))
                .map(|out| out.stdout)
                .unwrap_or_else(|_| "N/D".to_string())
        });
        let (cpu_model, cores) = std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .map(|raw| {
                let model = raw
                    .lines()
                    .find(|line| line.starts_with("model name"))
                    .and_then(|line| line.split_once(':'))
                    .map(|(_, value)| value.trim().to_string())
                    .unwrap_or_else(|| "x86_64".to_string());
                let count = raw
                    .lines()
                    .filter(|line| line.starts_with("processor"))
                    .count()
                    .max(1);
                (model, count)
            })
            .unwrap_or_else(|| ("x86_64".to_string(), 1));
        (kernel, cpu_model, cores)
    })
}

fn collect_linux(runner: &Runner) -> SystemMetrics {
    let now = Local::now();
    let offset = i64::from(now.offset().fix().local_minus_utc());

    let hostname = read_trimmed("/etc/hostname")
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "SRV-NAS".to_string());

    let uptime = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|raw| raw.split_whitespace().next().map(str::to_string))
        .and_then(|raw| raw.parse::<f64>().ok())
        .map(format_uptime)
        .unwrap_or_else(|| "N/D".to_string());

    let (kernel, cpu_model, cores) = static_hardware_info(runner);
    let kernel = kernel.clone();
    let cpu_model = cpu_model.clone();
    let cores = *cores;

    let (ram_total_gb, ram_used_gb) = read_memory();
    let ram_usage_pct = if ram_total_gb > 0.0 {
        round2((ram_used_gb / ram_total_gb) * 100.0)
    } else {
        0.0
    };

    let cpu_usage_pct = std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|raw| raw.split_whitespace().next().map(str::to_string))
        .and_then(|raw| raw.parse::<f64>().ok())
        .map_or(0.0, |load| {
            round2(((load / cores as f64) * 100.0).min(100.0))
        });

    let timezone = resolve_iana_timezone().unwrap_or_else(|| {
        if offset == 0 {
            "UTC".to_string()
        } else {
            now.format("%:z").to_string()
        }
    });

    SystemMetrics {
        hostname,
        uptime,
        kernel,
        os: "Debian 13 (Trixie)".to_string(),
        cpu_model,
        cpu_usage_pct,
        ram_total_gb,
        ram_used_gb,
        ram_usage_pct,
        server_time: now.format("%Y-%m-%d %H:%M:%S").to_string(),
        server_timestamp: now.timestamp(),
        timezone,
        timezone_abbr: now.format("%Z").to_string(),
        timezone_offset: offset,
        ip: primary_ip(runner),
        resource_budget: nas_core::ResourceBudget::detect(),
    }
}

fn read_memory() -> (f64, f64) {
    let Ok(raw) = std::fs::read_to_string("/proc/meminfo") else {
        return (0.0, 0.0);
    };

    let parse = |key: &str| -> Option<f64> {
        raw.lines()
            .find(|line| line.starts_with(key))
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|value| value.parse::<f64>().ok())
    };

    let total_kb = parse("MemTotal:").unwrap_or(0.0);
    let available_kb = parse("MemAvailable:").unwrap_or(0.0);
    let used_kb = (total_kb - available_kb).max(0.0);

    (
        round2(total_kb / 1024.0 / 1024.0),
        round2(used_kb / 1024.0 / 1024.0),
    )
}

fn primary_ip(runner: &Runner) -> Option<String> {
    crate::network::primary_ip(runner)
}

fn format_uptime(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let days = total / 86_400;
    let hours = (total % 86_400) / 3_600;
    let minutes = (total % 3_600) / 60;
    format!("{days}d {hours}h {minutes}m")
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn simulated() -> SystemMetrics {
    let now = Local::now();
    let offset = i64::from(now.offset().fix().local_minus_utc());
    SystemMetrics {
        hostname: "SRV-NAS".to_string(),
        uptime: "14d 6h 32m".to_string(),
        kernel: "6.12.0-amd64".to_string(),
        os: "Debian 13 (Trixie)".to_string(),
        cpu_model: "CPU simulada (entorno de desarrollo)".to_string(),
        cpu_usage_pct: 8.5,
        ram_total_gb: 16.0,
        ram_used_gb: 4.2,
        ram_usage_pct: 26.25,
        server_time: now.format("%Y-%m-%d %H:%M:%S").to_string(),
        server_timestamp: now.timestamp(),
        timezone: "UTC".to_string(),
        timezone_abbr: now.format("%Z").to_string(),
        timezone_offset: offset,
        ip: Some("10.10.1.2".to_string()),
        resource_budget: nas_core::ResourceBudget::detect(),
    }
}

/// Indica si existe la ruta (utilidad para diagnósticos).
pub fn path_exists(path: impl AsRef<Path>) -> bool {
    path.as_ref().exists()
}

#[cfg(test)]
mod tests {
    use super::{collect, extract_zoneinfo_name, format_uptime};
    use nas_exec::Runner;
    use std::path::Path;

    #[test]
    fn extrae_zona_iana_desde_enlace_localtime() {
        assert_eq!(
            extract_zoneinfo_name(Path::new("/usr/share/zoneinfo/America/Mexico_City")).as_deref(),
            Some("America/Mexico_City")
        );
        assert_eq!(
            extract_zoneinfo_name(Path::new("../usr/share/zoneinfo/posix/Etc/GMT+6")).as_deref(),
            Some("Etc/GMT+6")
        );
        assert_eq!(extract_zoneinfo_name(Path::new("/etc/other")), None);
    }

    #[test]
    fn formatea_uptime_con_dias() {
        assert_eq!(format_uptime(254_691.8), "2d 22h 44m");
        assert_eq!(format_uptime(59.0), "0d 0h 0m");
    }

    #[test]
    fn metricas_tienen_campos_obligatorios() {
        let metrics = collect(&Runner::new());
        assert!(!metrics.hostname.is_empty());
        assert!(metrics.ram_total_gb >= 0.0);
        assert!((0.0..=100.0).contains(&metrics.cpu_usage_pct));
        assert!(!metrics.server_time.is_empty());
    }
}
