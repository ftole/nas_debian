//! Agregador de notificaciones en vivo del sistema y persistencia de lectura por usuario.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use nas_core::{ApiResponse, NasPaths, ServerRole};
use nas_engine::storage::{FstabAudit, StorageOverview};
use nas_engine::ups::UpsStatus;
use nas_exec::Runner;
use serde::{Deserialize, Serialize};

use super::common::{audit_ip, bad_request, server_error};
use crate::{extractors::AuthenticatedUser, AppState};

const NOTIFICATIONS_CACHE_TTL: Duration = Duration::from_secs(30);

/// Caché acotada en memoria de notificaciones del sistema por instancia `AppState`.
pub type NotificationsCache = Arc<Mutex<Option<(Instant, Vec<SystemNotification>)>>>;

/// Invalida la caché de notificaciones para reflejar de inmediato cambios tras acciones mutantes.
pub(crate) fn invalidate_notifications_cache(state: &AppState) {
    if let Ok(mut guard) = state.notifications_cache.lock() {
        *guard = None;
    }
}

/// Notificación operativa consolidada del servidor.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SystemNotification {
    /// Identificador estable del origen de alerta (ej. `backup:failed:tarea1`).
    pub id: String,
    /// Huella determinista del estado actual; al cambiar reaparece como no leída.
    pub fingerprint: String,
    /// Nivel de severidad (`danger`, `warning` o `info`).
    pub severity: String,
    /// Título breve visible en campanita, banner, toast y notificación del navegador.
    pub title: String,
    /// Descripción legible para el operador o administrador.
    pub message: String,
    /// Sección del panel a abrir al pulsar la notificación (`storage`, `backups`, `services`, `applications`).
    pub view: String,
    /// Indica si la notificación solo debe mostrarse a administradores (`admin` / `superadmin`).
    pub admin_only: bool,
    /// Marca de tiempo UNIX en segundos.
    pub ts: i64,
    /// `true` si el usuario actual ya reconoció este `fingerprint`.
    pub acked: bool,
}

/// Parámetros opcionales de `GET /api/notifications`.
#[derive(Debug, Deserialize, Default)]
pub struct NotificationsQuery {
    /// Marca UNIX opcional para filtrar solo alertas con `ts >= since`.
    #[serde(default)]
    pub since: Option<i64>,
    /// Si es `true` o `"1"`, devuelve únicamente las no reconocidas.
    #[serde(default)]
    pub unread_only: Option<bool>,
}

/// Cuerpo para marcar o descartar una notificación concreta (`POST /api/notifications/ack` o `dismiss`).
#[derive(Debug, Deserialize)]
pub struct AckNotificationBody {
    /// Identificador estable de la notificación.
    pub id: String,
    /// Huella asociada al estado reconocido.
    pub fingerprint: String,
}

/// Opciones para marcar como leídas o limpiar todas las notificaciones visibles (`POST /api/notifications/clear`).
#[derive(Debug, Deserialize, Default)]
pub struct ClearNotificationsBody {
    /// Si es `true`, también oculta/descarta las alertas actuales de la lista visible.
    #[serde(default)]
    pub dismiss: bool,
}

fn build_fingerprint(parts: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for p in parts {
        hasher.update(p.as_bytes());
        hasher.update(b"\x1f");
    }
    let digest = hasher.finalize();
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

struct NotificationMeta<'a> {
    id: String,
    fp_parts: &'a [&'a str],
    severity: &'a str,
    view: &'a str,
    admin_only: bool,
    ts: i64,
}

fn make_notification(
    meta: NotificationMeta<'_>,
    title: impl Into<String>,
    message: impl Into<String>,
) -> SystemNotification {
    SystemNotification {
        id: meta.id,
        fingerprint: build_fingerprint(meta.fp_parts),
        severity: meta.severity.to_string(),
        title: title.into(),
        message: message.into(),
        view: meta.view.to_string(),
        admin_only: meta.admin_only,
        ts: meta.ts,
        acked: false,
    }
}

/// Evalúa condiciones de almacenamiento, `/etc/fstab` y UPS sin lanzar comandos externos.
pub(crate) fn evaluate_storage_and_ups_alerts(
    overview: &StorageOverview,
    fstab: &FstabAudit,
    ups: &UpsStatus,
    ts: i64,
) -> Vec<SystemNotification> {
    let mut out = Vec::new();
    if overview.is_readonly {
        out.push(make_notification(
            NotificationMeta {
                id: "storage:readonly".into(),
                fp_parts: &["storage:readonly", &overview.path],
                severity: "danger",
                view: "storage",
                admin_only: true,
                ts,
            },
            "Almacenamiento en solo lectura",
            format!(
                "El volumen {} está montado en solo lectura (ro); revisa errores de disco.",
                overview.path
            ),
        ));
    }
    if overview.io_errors_total > 0 {
        let count_s = overview.io_errors_total.to_string();
        out.push(make_notification(
            NotificationMeta {
                id: "storage:io_errors".into(),
                fp_parts: &["storage:io_errors", &count_s],
                severity: "danger",
                view: "storage",
                admin_only: true,
                ts,
            },
            "Errores de E/S en pool Btrfs",
            format!(
                "Se detectaron {} error(es) de lectura/escritura o corrupción en el pool.",
                overview.io_errors_total
            ),
        ));
    }
    if overview.total_gb > 0.0 {
        let pct_bucket = (overview.usage_percent as u64).to_string();
        if overview.usage_percent >= 90.0 {
            out.push(make_notification(
                NotificationMeta {
                    id: "storage:space_critical".into(),
                    fp_parts: &["storage:space_critical", &pct_bucket],
                    severity: "danger",
                    view: "storage",
                    admin_only: true,
                    ts,
                },
                "Espacio crítico en almacenamiento",
                format!(
                    "El volumen principal alcanzó {:.1}% de uso ({:.1} GB libres).",
                    overview.usage_percent, overview.free_gb
                ),
            ));
        } else if overview.usage_percent >= 85.0 {
            out.push(make_notification(
                NotificationMeta {
                    id: "storage:space_warning".into(),
                    fp_parts: &["storage:space_warning", &pct_bucket],
                    severity: "warning",
                    view: "storage",
                    admin_only: true,
                    ts,
                },
                "Espacio elevado en almacenamiento",
                format!(
                    "El volumen principal alcanzó {:.1}% de uso ({:.1} GB libres).",
                    overview.usage_percent, overview.free_gb
                ),
            ));
        }
    }
    if !fstab.healthy && fstab.fixable_count > 0 {
        let cnt = fstab.fixable_count.to_string();
        out.push(make_notification(
            NotificationMeta {
                id: "storage:fstab".into(),
                fp_parts: &["storage:fstab", &cnt],
                severity: "warning",
                view: "storage",
                admin_only: true,
                ts,
            },
            "Entradas obsoletas en /etc/fstab",
            format!(
                "Hay {} montaje(s) secundario(s) huérfano(s) que conviene sanear en Almacenamiento.",
                fstab.fixable_count
            ),
        ));
    }
    if ups.configured {
        if ups.low_battery {
            let pct = ups.battery_charge.unwrap_or(0).to_string();
            out.push(make_notification(
                NotificationMeta {
                    id: "ups:low_battery".into(),
                    fp_parts: &["ups:low_battery", &pct],
                    severity: "danger",
                    view: "storage",
                    admin_only: true,
                    ts,
                },
                "Batería crítica de UPS",
                format!("El UPS reporta batería baja ({pct}%); apagado controlado inminente."),
            ));
        } else if ups.on_battery {
            let pct = ups.battery_charge.unwrap_or(0).to_string();
            out.push(make_notification(
                NotificationMeta {
                    id: "ups:on_battery".into(),
                    fp_parts: &["ups:on_battery", &pct],
                    severity: "warning",
                    view: "storage",
                    admin_only: true,
                    ts,
                },
                "Corte eléctrico: operando con UPS",
                format!("El servidor está respaldado por batería ({pct}% restante)."),
            ));
        }
    }
    out
}

/// Evalúa el estado de demonios críticos relevantes para el rol configurado.
pub(crate) fn evaluate_service_alerts(
    service_rows: &[serde_json::Value],
    role: ServerRole,
    ts: i64,
) -> Vec<SystemNotification> {
    let mut out = Vec::new();
    for row in service_rows {
        let unit = row["service"].as_str().unwrap_or("");
        let label = row["name"].as_str().unwrap_or(unit);
        let active = row["active"].as_bool().unwrap_or(true);
        let enabled = row["enabled"].as_bool().unwrap_or(false);
        if active || unit.is_empty() {
            continue;
        }
        let relevant = match unit {
            "smbd" | "nmbd" | "wsdd2" => role.has_shares() || enabled,
            "nginx" | "cron" => true,
            _ => false,
        };
        if relevant {
            out.push(make_notification(
                NotificationMeta {
                    id: format!("service:down:{unit}"),
                    fp_parts: &["service:down", unit],
                    severity: if unit == "wsdd2" { "warning" } else { "danger" },
                    view: "services",
                    admin_only: false,
                    ts,
                },
                format!("Servicio detenido: {unit}"),
                format!("{label} ({unit}) no está activo en el sistema."),
            ));
        }
    }
    out
}

fn collect_backup_alerts(backup_dir: &Path, role: ServerRole, ts: i64) -> Vec<SystemNotification> {
    if !role.has_backups() {
        return Vec::new();
    }
    let tasks = nas_engine::tasks::BackupTask::discover(backup_dir).unwrap_or_default();
    let running_ids: HashSet<String> = crate::legacy::running_backup_task_ids();
    let mut out = Vec::new();

    for task in tasks {
        let id = &task.id;
        let running = running_ids.contains(id);
        let log_path = Path::new(&task.log_dir).join(format!("backup_{id}.log"));
        let log_content = if log_path.is_file() {
            Some(crate::legacy::read_tail(&log_path, 100))
        } else {
            None
        };
        let status = crate::legacy::classify_backup_status(
            running,
            log_content.as_deref(),
            &task.destination_root,
            id,
        );
        if status == "Error" {
            let last_line = log_content
                .as_deref()
                .and_then(|txt| {
                    txt.lines()
                        .rev()
                        .map(str::trim)
                        .find(|l| !l.is_empty())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "Última ejecución fallida".to_string());
            let snippet: String = last_line.chars().take(120).collect();
            out.push(make_notification(
                NotificationMeta {
                    id: format!("backup:failed:{id}"),
                    fp_parts: &["backup:failed", id, &snippet],
                    severity: "danger",
                    view: "backups",
                    admin_only: false,
                    ts,
                },
                format!("Fallo en respaldo: {id}"),
                snippet.clone(),
            ));
        }
    }
    out
}

fn collect_system_notifications_raw(
    paths: &NasPaths,
    backup_dir: &Path,
    role: ServerRole,
) -> Vec<SystemNotification> {
    let ts = chrono::Utc::now().timestamp();
    let mut list = Vec::new();

    // Sondas de hardware/systemd/fstab solo contra el entorno real `/srv/nas`
    // (mantiene las pruebas de integración con TempDir 100% aisladas y deterministas).
    if paths.data_root == Path::new("/srv/nas") {
        let runner = Runner::new();
        if let Ok(overview) = nas_engine::storage::overview_for(paths, &runner) {
            let fstab = nas_engine::storage::audit_system_fstab(&runner);
            let ups = nas_engine::ups::status(&runner);
            list.extend(evaluate_storage_and_ups_alerts(&overview, &fstab, &ups, ts));
        }
        if Path::new("/run/systemd/system").is_dir() {
            let mut services = crate::legacy::service_rows(&runner);
            if !role.has_shares() {
                enrich_samba_enabled_states(&mut services, &runner);
            }
            list.extend(evaluate_service_alerts(&services, role, ts));
        }
    }

    list.extend(collect_backup_alerts(backup_dir, role, ts));

    let audit_path = paths.audit_log();
    if audit_path.is_file() {
        let log = nas_audit::AuditLog::new(&audit_path);
        if let Err(err) = log.verify() {
            let detail = err.to_string();
            list.push(make_notification(
                NotificationMeta {
                    id: "security:audit_chain".into(),
                    fp_parts: &["security:audit_chain", &detail],
                    severity: "danger",
                    view: "logs",
                    admin_only: true,
                    ts,
                },
                "Alerta en bitácora criptográfica",
                format!("La verificación de nas-audit detectó una anomalía: {detail}"),
            ));
        }
    }

    if role.has_backups() {
        let has_bkp_dirs = paths.data_root.join("BACKUPS_HISTORICOS").is_dir()
            || paths.data_root.join("BACKUPS_PERMANENTES").is_dir();
        let marker = paths.state_dir.join("migrations/backup_dedup_v2.done");
        if has_bkp_dirs && !marker.is_file() {
            list.push(make_notification(
                NotificationMeta {
                    id: "system:backup_dedup_v2".into(),
                    fp_parts: &["system:backup_dedup_v2"],
                    severity: "info",
                    view: "backups",
                    admin_only: true,
                    ts,
                },
                "Deduplicación de respaldos pendiente",
                "Ejecuta `sudo nas backup deduplicate --migration` para optimizar enlaces duros.",
            ));
        }
    }

    list
}

fn enrich_samba_enabled_states(rows: &mut [serde_json::Value], runner: &Runner) {
    const UNITS: [&str; 3] = ["smbd", "nmbd", "wsdd2"];
    let Ok(output) = runner.run(
        &nas_exec::CommandSpec::new("systemctl")
            .arg("is-enabled")
            .args(UNITS)
            .timeout(Duration::from_secs(5)),
    ) else {
        return;
    };
    let states: Vec<bool> = output
        .stdout
        .lines()
        .map(|line| {
            let s = line.trim();
            s == "enabled" || s == "enabled-runtime"
        })
        .collect();
    if states.len() != UNITS.len() {
        return;
    }
    for row in rows {
        let Some(unit) = row.get("service").and_then(|v| v.as_str()) else {
            continue;
        };
        if let Some(pos) = UNITS.iter().position(|u| *u == unit) {
            if let Some(obj) = row.as_object_mut() {
                obj.insert("enabled".into(), serde_json::json!(states[pos]));
            }
        }
    }
}

fn load_cached_notifications(state: &AppState) -> Vec<SystemNotification> {
    if let Ok(guard) = state.notifications_cache.lock() {
        if let Some((captured_at, cached)) = guard.as_ref() {
            if captured_at.elapsed() < NOTIFICATIONS_CACHE_TTL {
                return cached.clone();
            }
        }
    }

    let fresh = collect_system_notifications_raw(&state.paths, &state.backup_dir, state.role);
    if let Ok(mut guard) = state.notifications_cache.lock() {
        *guard = Some((Instant::now(), fresh.clone()));
    }
    fresh
}

/// Lista las notificaciones activas filtradas por rol de usuario y estado de lectura SQLite.
pub async fn notifications(
    user: AuthenticatedUser,
    State(state): State<AppState>,
    Query(query): Query<NotificationsQuery>,
) -> Response {
    let is_admin = user.is_admin();
    let username = user.username().to_string();

    let state_bg = state.clone();
    let raw = match state
        .run_system_blocking(move || load_cached_notifications(&state_bg))
        .await
    {
        Ok(list) => list,
        Err(_) => return server_error("consulta de notificaciones interrumpida"),
    };

    let active_pairs: Vec<(String, String)> = raw
        .iter()
        .map(|n| (n.id.clone(), n.fingerprint.clone()))
        .collect();
    let states: HashMap<String, (String, bool)> = match state
        .run_db(move |db| {
            let _ = db.prune_resolved_notification_acks(&username, &active_pairs);
            db.list_notification_states(&username)
        })
        .await
    {
        Ok(map) => map,
        Err(_) => return server_error("no se pudieron consultar notificaciones leídas"),
    };

    let only_unread = query.unread_only.unwrap_or(false);
    let mut visible: Vec<SystemNotification> = raw
        .into_iter()
        .filter(|n| is_admin || !n.admin_only)
        .filter(|n| query.since.map_or(true, |s| n.ts >= s))
        .filter(|n| {
            !states
                .get(&n.id)
                .is_some_and(|(fp, dismissed)| *dismissed && fp == &n.fingerprint)
        })
        .map(|mut n| {
            n.acked = states
                .get(&n.id)
                .is_some_and(|(fp, _)| fp == &n.fingerprint);
            n
        })
        .filter(|n| !only_unread || !n.acked)
        .collect();

    visible.sort_by(|a, b| {
        let sev_rank = |s: &str| match s {
            "danger" => 0,
            "warning" => 1,
            _ => 2,
        };
        a.acked
            .cmp(&b.acked)
            .then_with(|| sev_rank(&a.severity).cmp(&sev_rank(&b.severity)))
            .then_with(|| b.ts.cmp(&a.ts))
    });

    let unread_count = visible.iter().filter(|n| !n.acked).count();
    let server_ts = chrono::Utc::now().timestamp();

    axum::Json(ApiResponse::ok(
        serde_json::json!({
            "notifications": visible,
            "unread_count": unread_count,
            "server_ts": server_ts,
        }),
        "Notificaciones del sistema",
    ))
    .into_response()
}

async fn persist_single_notification_state(
    user: AuthenticatedUser,
    state: AppState,
    headers: HeaderMap,
    body: AckNotificationBody,
    dismissed: bool,
    audit_action: &'static str,
    ok_msg: &'static str,
) -> Response {
    let id = body.id.trim().to_string();
    let fp = body.fingerprint.trim().to_string();
    if id.is_empty()
        || id.len() > 128
        || fp.is_empty()
        || fp.len() > 128
        || id.chars().any(char::is_control)
        || fp.chars().any(char::is_control)
    {
        return bad_request("identificador o huella de notificación inválida");
    }

    let username = user.username().to_string();
    let username_db = username.clone();
    let id_db = id.clone();
    let fp_db = fp.clone();
    let now = chrono::Utc::now().timestamp();

    match state
        .run_db(move |db| db.set_notification_state(&username_db, &id_db, &fp_db, dismissed, now))
        .await
    {
        Ok(()) => {
            audit_ip(
                &state,
                &headers,
                &username,
                audit_action,
                &id,
                "SUCCESS",
                "",
            )
            .await;
            axum::Json(ApiResponse::<serde_json::Value>::ok_empty(ok_msg)).into_response()
        }
        Err(err) => {
            audit_ip(
                &state,
                &headers,
                &username,
                audit_action,
                &id,
                "FAILED",
                &err.to_string(),
            )
            .await;
            server_error(&err.to_string())
        }
    }
}

/// Marca una notificación específica como reconocida/leída para el usuario en sesión.
pub async fn notifications_ack(
    user: AuthenticatedUser,
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<AckNotificationBody>,
) -> Response {
    persist_single_notification_state(
        user,
        state,
        headers,
        body,
        false,
        "notifications_ack",
        "Notificación marcada como leída",
    )
    .await
}

/// Descarta/elimina una notificación concreta de la lista visible del usuario.
pub async fn notifications_dismiss(
    user: AuthenticatedUser,
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<AckNotificationBody>,
) -> Response {
    persist_single_notification_state(
        user,
        state,
        headers,
        body,
        true,
        "notifications_dismiss",
        "Notificación eliminada de la lista",
    )
    .await
}

/// Marca como leídas o descarta todas las notificaciones activas visibles para el usuario.
pub async fn notifications_clear(
    user: AuthenticatedUser,
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Option<axum::Json<ClearNotificationsBody>>,
) -> Response {
    let dismiss = body.is_some_and(|b| b.0.dismiss);
    let is_admin = user.is_admin();
    let username = user.username().to_string();

    let state_bg = state.clone();
    let raw = match state
        .run_system_blocking(move || load_cached_notifications(&state_bg))
        .await
    {
        Ok(list) => list,
        Err(_) => return server_error("consulta de notificaciones interrumpida"),
    };

    let pairs: Vec<(String, String)> = raw
        .into_iter()
        .filter(|n| is_admin || !n.admin_only)
        .map(|n| (n.id, n.fingerprint))
        .collect();

    let username_db = username.clone();
    let now = chrono::Utc::now().timestamp();
    match state
        .run_db(move |db| db.set_notifications_batch(&username_db, &pairs, dismiss, now))
        .await
    {
        Ok(count) => {
            let detail = if dismiss {
                format!("{count} notificaciones descartadas")
            } else {
                format!("{count} notificaciones reconocidas")
            };
            let msg = if dismiss {
                "Notificaciones eliminadas de la lista"
            } else {
                "Notificaciones marcadas como leídas"
            };
            audit_ip(
                &state,
                &headers,
                &username,
                "notifications_clear",
                "all",
                "SUCCESS",
                &detail,
            )
            .await;
            axum::Json(ApiResponse::ok(
                serde_json::json!({ "acked": count, "dismissed": dismiss }),
                msg,
            ))
            .into_response()
        }
        Err(err) => {
            audit_ip(
                &state,
                &headers,
                &username,
                "notifications_clear",
                "all",
                "FAILED",
                &err.to_string(),
            )
            .await;
            server_error(&err.to_string())
        }
    }
}

/// Router del dominio de notificaciones del sistema.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/notifications", get(notifications))
        .route("/api/notifications/ack", post(notifications_ack))
        .route("/api/notifications/dismiss", post(notifications_dismiss))
        .route("/api/notifications/clear", post(notifications_clear))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluate_storage_y_services_respetan_umbral_y_rol() {
        let overview = StorageOverview {
            path: "/srv/nas".into(),
            filesystem: "btrfs".into(),
            device: Some("/dev/sdb1".into()),
            total_gb: 100.0,
            used_gb: 92.0,
            free_gb: 8.0,
            usage_percent: 92.0,
            is_btrfs: true,
            supports_trim: false,
            device_type: "HDD".into(),
            data_root_on_os_disk: false,
            is_readonly: true,
            pool_devices: vec![],
            data_profile: None,
            metadata_profile: None,
            io_errors_total: 3,
            io_errors_detail: vec![],
        };
        let fstab = FstabAudit {
            healthy: false,
            fixable_count: 1,
            issues: vec![],
        };
        let ups = UpsStatus {
            installed: true,
            configured: true,
            online: false,
            on_battery: true,
            low_battery: true,
            driver: Some("usbhid-ups".into()),
            model: None,
            battery_charge: Some(15),
            runtime_seconds: Some(120),
            load_percent: Some(25),
            min_battery_pct: 30,
            detail: "batería baja".into(),
        };

        let alerts = evaluate_storage_and_ups_alerts(&overview, &fstab, &ups, 1_700_000_000);
        let ids: Vec<&str> = alerts.iter().map(|a| a.id.as_str()).collect();
        assert!(ids.contains(&"storage:readonly"));
        assert!(ids.contains(&"storage:io_errors"));
        assert!(ids.contains(&"storage:space_critical"));
        assert!(ids.contains(&"storage:fstab"));
        assert!(ids.contains(&"ups:low_battery"));
        assert!(alerts.iter().all(|a| a.admin_only));

        let svcs = vec![
            serde_json::json!({ "service": "smbd", "name": "Samba", "active": false }),
            serde_json::json!({ "service": "wsdd2", "name": "WSD", "active": false, "enabled": true }),
            serde_json::json!({ "service": "cron", "name": "Cron", "active": false }),
        ];
        let bkp_svcs = evaluate_service_alerts(&svcs, ServerRole::Backup, 1_700_000_000);
        let bkp_ids: Vec<&str> = bkp_svcs.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(bkp_ids, vec!["service:down:wsdd2", "service:down:cron"]);

        let arch_svcs = evaluate_service_alerts(&svcs, ServerRole::Arquivos, 1_700_000_000);
        assert_eq!(arch_svcs.len(), 3);
    }

    #[test]
    fn collect_backup_alerts_detecta_error_en_log() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("nas-notif-bkp-{}-{nanos}", std::process::id()));
        let _guard = crate::TestDirGuard(root.clone());
        let bkp_dir = root.join("runners");
        let log_dir = root.join("LOGS_BACKUP");
        let hist_dir = root.join("BACKUPS_HISTORICOS");
        std::fs::create_dir_all(&bkp_dir).unwrap();
        std::fs::create_dir_all(&log_dir).unwrap();
        std::fs::create_dir_all(&hist_dir).unwrap();

        let runner_script = format!(
            "#!/bin/bash\nSRC_PATH=\"/datos\"\nDEST_DIR=\"{}\"\nLOG_DIR=\"{}\"\n",
            hist_dir.display(),
            log_dir.display()
        );
        std::fs::write(bkp_dir.join("backup_t1.sh"), runner_script).unwrap();
        std::fs::write(
            log_dir.join("backup_t1.log"),
            "[2026-12-17 08:00:00] [t1] [BACKUP_FAILED] [err] Error de montaje CIFS\n",
        )
        .unwrap();

        let alerts = collect_backup_alerts(&bkp_dir, ServerRole::Backup, 1_700_000_000);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].id, "backup:failed:t1");
        assert_eq!(alerts[0].severity, "danger");
        assert!(!alerts[0].admin_only);
        assert!(!alerts[0].fingerprint.is_empty());

        let no_bkp = collect_backup_alerts(&bkp_dir, ServerRole::Arquivos, 1_700_000_000);
        assert!(no_bkp.is_empty());
    }
}
