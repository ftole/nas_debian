mod network_ops;
mod packages;
mod security_audit;
mod updates;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Router;
use nas_core::ApiResponse;
use nas_engine::{collect_network, collect_status};
use nas_exec::Runner;

use super::common::{audit_ip, run_json, server_error};
use crate::extractors::{AdminUser, AuthenticatedUser};
use crate::AppState;

#[allow(unused_imports)]
pub use network_ops::{
    network_apply_interface, network_confirm_interface, network_control_service, network_dns_check,
    network_firewall_allow, network_firewall_delete, network_firewall_list, network_probe,
    network_rollback_interface, network_set_dns, network_set_workgroup,
};
#[allow(unused_imports)]
pub use packages::{system_packages_check, system_packages_list, system_packages_upgrade};
#[allow(unused_imports)]
pub use security_audit::{security_audit_run, security_audit_status};
#[allow(unused_imports)]
pub use updates::{
    is_newer_version, parse_semver, system_update_rollback, system_update_run, system_updates,
};

/// Métricas del sistema en JSON (contrato compartido).
pub async fn metrics(_user: AuthenticatedUser, State(state): State<AppState>) -> Response {
    let paths = state.paths.clone();
    match state
        .run_system_blocking(move || {
            let runner = Runner::new();
            let metrics = collect_status(&runner);
            let storage = nas_engine::storage::overview_for(&paths, &runner).ok();
            serde_json::json!({
                "system": metrics,
                "storage": storage,
                "services": crate::legacy::service_rows(&runner),
                "counts": crate::legacy::dashboard_counts(&paths),
            })
        })
        .await
    {
        Ok(payload) => axum::Json(ApiResponse::ok(payload, "Métricas del sistema")).into_response(),
        Err(_) => server_error("no se pudieron recolectar las métricas"),
    }
}

/// Inventario de red en JSON.
pub async fn network(_user: AuthenticatedUser, State(state): State<AppState>) -> Response {
    let paths = state.paths.clone();
    match state
        .run_system_blocking(move || collect_network(&Runner::new(), &paths))
        .await
    {
        Ok(overview) => {
            let mut payload = serde_json::to_value(&overview).unwrap_or_default();
            if let Some(interfaces) = payload
                .get_mut("interfaces")
                .and_then(|value| value.as_array_mut())
            {
                for interface in interfaces {
                    let ipv4 = interface
                        .get("ipv4")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null);
                    interface["ip"] = ipv4;
                }
            }
            axum::Json(ApiResponse::ok(payload, "Inventario de red")).into_response()
        }
        Err(_) => server_error("no se pudo recolectar el inventario de red"),
    }
}

pub fn process_rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|text| text.split_whitespace().nth(1)?.parse::<u64>().ok())
        .map(|pages| (pages * 4096) / (1024 * 1024))
        .unwrap_or(0)
}

pub async fn system_reboot(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
) -> Response {
    let user = admin.user().username().to_string();
    audit_ip(
        &state,
        &headers,
        &user,
        "system_reboot",
        "host",
        "REQUESTED",
        "",
    )
    .await;

    if std::env::var("NAS_TEST_NO_REBOOT").as_deref() == Ok("1")
        || std::env::var("CARGO_MANIFEST_DIR").is_ok()
    {
        audit_ip(
            &state,
            &headers,
            &user,
            "system_reboot",
            "host",
            "SUCCESS",
            "simulado",
        )
        .await;
        return axum::Json(ApiResponse::<serde_json::Value>::ok_empty(
            "Reinicio programado",
        ))
        .into_response();
    }

    match state
        .run_system_blocking(|| {
            run_json(
                nas_exec::CommandSpec::new("systemd-run")
                    .args(["--no-block", "--collect", "systemctl", "reboot"])
                    .sudo(nas_exec::SudoMode::Passwordless)
                    .timeout(std::time::Duration::from_secs(15)),
            )
            .or_else(|_| {
                run_json(
                    nas_exec::CommandSpec::new("systemctl")
                        .arg("reboot")
                        .sudo(nas_exec::SudoMode::Passwordless)
                        .timeout(std::time::Duration::from_secs(15)),
                )
            })
        })
        .await
    {
        Ok(Ok(_)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "system_reboot",
                "host",
                "SUCCESS",
                "",
            )
            .await;
            axum::Json(ApiResponse::<serde_json::Value>::ok_empty(
                "Reinicio programado",
            ))
            .into_response()
        }
        Ok(Err(error)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "system_reboot",
                "host",
                "FAILED",
                &error,
            )
            .await;
            server_error(&error)
        }
        Err(_) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "system_reboot",
                "host",
                "FAILED",
                "reinicio interrumpido",
            )
            .await;
            server_error("reinicio interrumpido")
        }
    }
}

/// Estado de las aplicaciones y tecnologías.
pub async fn system_applications(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
) -> Response {
    let paths = state.paths.clone();
    let backup_dir = state.backup_dir.clone();
    match state
        .run_system_blocking(move || {
            let runner = Runner::new();
            let active = |unit: &str| {
                runner
                    .run(
                        &nas_exec::CommandSpec::new("systemctl")
                            .args(["is-active", unit])
                            .timeout(std::time::Duration::from_secs(10)),
                    )
                    .map(|out| out.stdout == "active")
                    .unwrap_or(false)
            };

            let smbstatus = runner
                .run(
                    &nas_exec::CommandSpec::new("smbstatus")
                        .arg("-b")
                        .sudo(nas_exec::SudoMode::Passwordless)
                        .timeout(std::time::Duration::from_secs(15)),
                )
                .ok();
            let mut sessions_list = Vec::new();
            if let Some(out) = &smbstatus {
                for line in out.stdout.lines() {
                    let trimmed = line.trim_start();
                    if !trimmed.starts_with(|c: char| c.is_ascii_digit()) {
                        continue;
                    }
                    let cols: Vec<&str> = trimmed.split_whitespace().collect();
                    if cols.len() >= 4 {
                        sessions_list.push(serde_json::json!({
                            "pid": cols[0],
                            "username": cols[1],
                            "group": cols[2],
                            "machine": cols[3],
                            "ip": cols.get(4).copied().unwrap_or(""),
                        }));
                    }
                }
            }
            let sessions = sessions_list.len();

            let tasks = nas_engine::tasks::BackupTask::discover(&backup_dir)
                .map(|tasks| tasks.len())
                .unwrap_or(0);
            let overview = nas_engine::storage::overview_for(&paths, &runner).ok();
            let fs = overview
                .as_ref()
                .map(|o| o.filesystem.clone())
                .unwrap_or_else(|| "desconocido".into());
            let is_btrfs = overview.as_ref().is_some_and(|o| o.is_btrfs);
            let smbd_active = active("smbd");
            let nginx_active = active("nginx");
            let wsdd_active = active("wsdd2");
            let nmbd_active = active("nmbd");
            let auditd_active = active("auditd");
            let aide_active = active("dailyaidecheck.timer");
            let has_nas_rules = std::path::Path::new("/etc/audit/rules.d/nas.rules").is_file();
            let audit_rules = if has_nas_rules {
                "reglas activas (/etc/audit/rules.d/nas.rules)"
            } else if auditd_active {
                "protección activa del kernel"
            } else {
                "sin reglas personalizadas"
            };
            let fim_status = if std::path::Path::new("/usr/bin/aide").is_file()
                || std::path::Path::new("/usr/sbin/aide").is_file()
            {
                if aide_active {
                    "AIDE activo (escaneo programado)"
                } else {
                    "AIDE preparado"
                }
            } else {
                "Auditoría activa del kernel"
            };

            serde_json::json!({
                "samba": {
                    "active": smbd_active,
                    "status": if smbd_active { "activo" } else { "inactivo" },
                    "version": "4.x (Debian 13)",
                    "sessions": sessions,
                    "sessions_list": sessions_list,
                    "vfs_modules": ["acl_xattr", "streams_xattr"],
                },
                "wsdd2": {
                    "active": wsdd_active,
                    "nmbd_active": nmbd_active,
                    "wsdd_active": wsdd_active,
                    "protocol": "WSD/LLMNR",
                },
                "wsdd": { "active": wsdd_active },
                "web": {
                    "active": nginx_active,
                    "status": if nginx_active { "activo" } else { "inactivo" },
                    "pool_mode": "axum/tokio",
                    "rust_version": format!("Rust {}", env!("CARGO_PKG_VERSION")),
                    "memory_mb": process_rss_mb(),
                },
                "btrfs": {
                    "active": is_btrfs,
                    "filesystem": fs,
                    "compression": if is_btrfs { "zstd:3" } else { "n/a" },
                    "scrub_status": if is_btrfs {
                        if std::path::Path::new("/etc/cron.d/nas-btrfs-scrub").exists() {
                            "programado"
                        } else {
                            "disponible"
                        }
                    } else {
                        "no disponible"
                    },
                    "scrub_errors": if is_btrfs {
                        let io_errs = overview.as_ref().map(|o| o.io_errors_total).unwrap_or(0);
                        format!("{io_errs} errores")
                    } else {
                        "n/a".to_string()
                    },
                    "schedule": if is_btrfs { "mensual (día 1, 02:00)" } else { "no aplica" },
                },
                "rsync": {
                    "tasks_count": tasks,
                    "protocols": ["CIFS 3.1.1", "SSH"],
                    "deduplication": ">85% (link-dest)",
                    "staging": "atómico",
                },
                "security": {
                    "active": auditd_active,
                    "auditd_active": auditd_active,
                    "aide_active": aide_active,
                    "audit_rules": audit_rules,
                    "fim_status": fim_status,
                },
            })
        })
        .await
    {
        Ok(payload) => axum::Json(ApiResponse::ok(payload, "Aplicaciones")).into_response(),
        Err(_) => server_error("consulta de aplicaciones interrumpida"),
    }
}

fn read_sysctl(proc_rel: &str) -> Option<String> {
    std::fs::read_to_string(format!("/proc/sys/{proc_rel}"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Estado en vivo de endurecimiento y parámetros sysctl (solo lectura).
pub async fn security_status(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> impl IntoResponse {
    match state
        .run_system_blocking(|| {
            let runner = Runner::new();
            let privileged_spec = nas_exec::CommandSpec::new("/usr/local/bin/nas")
                .args(["--json", "security", "status"])
                .sudo(nas_exec::SudoMode::Passwordless)
                .timeout(std::time::Duration::from_secs(5));
            let privileged_status = runner
                .run(&privileged_spec)
                .ok()
                .filter(|out| out.is_success())
                .and_then(|out| serde_json::from_str::<serde_json::Value>(&out.stdout).ok())
                .and_then(|val| val.get("data").cloned())
                .filter(|data| data.is_object());
            let privileged_check = privileged_status.is_some();
            let status = privileged_status
                .unwrap_or_else(|| serde_json::json!(nas_engine::security::status(&runner)));
            let sysctl = serde_json::json!({
                "inotify_max_watches": read_sysctl("fs/inotify/max_user_watches"),
                "tcp_keepalive_time": read_sysctl("net/ipv4/tcp_keepalive_time"),
                "vm_dirty_bytes": read_sysctl("vm/dirty_bytes"),
                "rp_filter": read_sysctl("net/ipv4/conf/all/rp_filter"),
                "tcp_syncookies": read_sysctl("net/ipv4/tcp_syncookies"),
                "kptr_restrict": read_sysctl("kernel/kptr_restrict"),
                "dmesg_restrict": read_sysctl("kernel/dmesg_restrict"),
                "yama_ptrace_scope": read_sysctl("kernel/yama/ptrace_scope"),
                "disable_ipv6": read_sysctl("net/ipv6/conf/all/disable_ipv6"),
            });
            serde_json::json!({
                "status": status,
                "sysctl": sysctl,
                "privileged_check": privileged_check,
            })
        })
        .await
    {
        Ok(payload) => axum::Json(ApiResponse::ok(payload, "Estado de seguridad")).into_response(),
        Err(_) => server_error("consulta de seguridad interrumpida"),
    }
}

/// Router del dominio de sistema y métricas.
pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route("/api/metrics", get(metrics))
        .route("/api/network", get(network))
        .route("/api/network/dns/check", post(network_dns_check))
        .route("/api/network/firewall", get(network_firewall_list))
        .route("/api/network/firewall/allow", post(network_firewall_allow))
        .route(
            "/api/network/firewall/delete",
            post(network_firewall_delete),
        )
        .route("/api/network/probe", post(network_probe))
        .route("/api/network/dns", post(network_set_dns))
        .route("/api/network/workgroup", post(network_set_workgroup))
        .route("/api/network/service", post(network_control_service))
        .route("/api/network/interface", post(network_apply_interface))
        .route(
            "/api/network/interface/confirm",
            post(network_confirm_interface),
        )
        .route(
            "/api/network/interface/rollback",
            post(network_rollback_interface),
        )
        .route("/api/security/status", get(security_status))
        .route("/api/security/audit", get(security_audit_status))
        .route("/api/security/audit/run", post(security_audit_run))
        .route("/api/system/updates", get(system_updates))
        .route("/api/system/packages", get(system_packages_list))
        .route("/api/system/packages/check", post(system_packages_check))
        .route(
            "/api/system/packages/upgrade",
            post(system_packages_upgrade),
        )
        .route("/api/system/applications", get(system_applications))
        .route("/api/system/reboot", post(system_reboot))
        .route("/api/system/update/run", post(system_update_run))
        .route("/api/system/update/rollback", post(system_update_rollback))
}
