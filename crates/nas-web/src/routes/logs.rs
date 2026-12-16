use std::path::PathBuf;

use axum::{
    extract::{Query, State},
    response::{IntoResponse, Response},
    Router,
};

use crate::{
    extractors::AuthenticatedUser,
    routes::common::{forbidden, run_json, server_error, ApiResponse, ExtQuery},
    AppState,
};

/// Logs recientes y legibles: Samba, auditoría del panel, respaldos y journald.
pub async fn logs(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Query(query): Query<ExtQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let is_admin = user.is_admin();
    let source = query.source.clone().unwrap_or_default();
    if !is_admin
        && matches!(
            nas_engine::LogSource::parse(&source),
            Some(nas_engine::LogSource::Admin | nas_engine::LogSource::System)
        )
    {
        return forbidden("solo los administradores pueden consultar auditoría administrativa o registros del sistema");
    }
    // Por defecto: para operadores solo respaldos y auditoría de Samba;
    // para administradores se incluye también la auditoría del panel (`admin`).
    let default_sources: &[&str] = if is_admin {
        &["admin", "backup", "samba_audit"]
    } else {
        &["backup", "samba_audit"]
    };
    let search = query.q.clone().unwrap_or_default();
    let grouped = query.grouped != Some(0);

    let db = state.auth.db().clone();
    let paths = state.paths.clone();
    let outcome = state
        .run_system_blocking(move || {
            let selected = nas_engine::LogSource::parse(&source).map(|choice| vec![choice]);
            let selected = selected.unwrap_or_else(|| {
                default_sources
                    .iter()
                    .filter_map(|name| nas_engine::LogSource::parse(name))
                    .collect()
            });
            let list = selected.clone();
            let wants = move |candidate: nas_engine::LogSource| list.contains(&candidate);
            let window = limit.saturating_mul(4);
            let window_arg = window.to_string();
            let mut entries: Vec<nas_engine::LogEntry> = Vec::new();

            if wants(nas_engine::LogSource::SambaAudit) {
                let path = std::env::var("NAS_SAMBA_AUDIT_LOG")
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| PathBuf::from("/var/log/samba/audit.log"));
                entries.extend(nas_engine::parse_samba_audit(&read_tail(&path, window)));
            }

            if wants(nas_engine::LogSource::Admin) {
                if let Ok(rows) = db.recent_audit(limit) {
                    let events: Vec<nas_engine::AdminEvent<'_>> = rows
                        .iter()
                        .map(|row| nas_engine::AdminEvent {
                            ts: row.ts,
                            username: &row.username,
                            action: &row.action,
                            target: &row.target,
                            result: &row.result,
                            detail: &row.detail,
                            origin_ip: &row.origin_ip,
                        })
                        .collect();
                    entries.extend(nas_engine::parse_admin_events(&events));
                }
            }

            if wants(nas_engine::LogSource::Backup) {
                let path = std::env::var("NAS_BACKUP_MASTER_LOG")
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| {
                        paths
                            .data_root
                            .join("LOGS_BACKUP")
                            .join("backups_master.log")
                    });
                entries.extend(nas_engine::parse_backup_log(&read_tail(&path, window)));
            }

            if wants(nas_engine::LogSource::System) {
                let spec = nas_exec::CommandSpec::new("journalctl")
                    .args(["-n", window_arg.as_str(), "--no-pager", "-o", "short-iso"])
                    .timeout(std::time::Duration::from_secs(20));
                if let Ok(text) = run_json(spec) {
                    entries.extend(nas_engine::parse_journal(&text));
                }
            }

            entries = nas_engine::filter_query(entries, &search);
            nas_engine::sort_recent(&mut entries);
            if grouped {
                entries = nas_engine::group_repeated(entries);
            }
            entries.truncate(limit);

            entries
                .into_iter()
                .filter_map(|entry| {
                    let human = entry.human.clone();
                    let mut value = serde_json::to_value(entry).ok()?;
                    // Compatibilidad con el `app.js` original: usa `message` cuando
                    // no hay `human` (p. ej. el resumen del panel de inicio).
                    value["message"] = serde_json::Value::String(human);
                    Some(value)
                })
                .collect::<Vec<serde_json::Value>>()
        })
        .await;

    match outcome {
        Ok(entries) => {
            axum::Json(ApiResponse::ok(entries, "Registros del sistema")).into_response()
        }
        Err(_) => server_error("lectura de logs interrumpida"),
    }
}

/// Lee únicamente las últimas `max_lines` líneas de un archivo de bitácora.
///
/// Reexporta [`crate::legacy::read_tail`] para mantener compatibilidad con pruebas y módulos.
pub fn read_tail(path: &std::path::Path, max_lines: usize) -> String {
    crate::legacy::read_tail(path, max_lines)
}

/// Router del dominio de logs.
pub fn router() -> Router<crate::AppState> {
    use axum::routing::get;
    Router::new().route("/api/logs", get(logs))
}
