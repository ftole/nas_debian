use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use nas_core::{ApiResponse, NasError};
use nas_exec::Runner;
use serde::Deserialize;

use super::{backup_action_id, run_backup_helper};
use crate::extractors::{AdminUser, AuthenticatedUser};
use crate::routes::common::{
    audit_ip, bad_request, error_response, forbidden, server_error, ExtQuery,
};
use crate::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct BackupPermanentQuery {
    pub task: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct FreezeBody {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tag: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct RestoreBackupBody {
    pub id: String,
    pub snapshot: String,
    #[serde(default)]
    pub target: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct DeletePermanentBody {
    pub id: String,
    pub name: String,
}

/// Ejecuta una tarea de respaldo en segundo plano.
pub async fn backup_run_id(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let actor = admin.user().username().to_string();
    if !state.role.has_backups() {
        return forbidden("el rol ARCHIVOS no expone tareas de respaldo");
    }
    let Some(id) = backup_action_id(&id) else {
        return bad_request("identificador de tarea inválido");
    };
    let task = id.clone();
    let outcome = state
        .run_heavy_blocking(move || nas_engine::backup_control::run(&Runner::new(), &task))
        .await
        .unwrap_or_else(|_| Err("ejecución interrumpida".to_string()));
    crate::routes::notifications::invalidate_notifications_cache(&state);

    match outcome {
        Ok(message) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_run",
                &id,
                "SUCCESS",
                &message,
            )
            .await;
            axum::Json(ApiResponse::ok(
                serde_json::json!({ "message": message }),
                message,
            ))
            .into_response()
        }
        Err(error) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_run",
                &id,
                "FAILED",
                &error,
            )
            .await;
            error_response(NasError::Invalid(error))
        }
    }
}

/// Detiene la ejecución de una tarea de respaldo.
pub async fn backup_stop_id(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let actor = admin.user().username().to_string();
    if !state.role.has_backups() {
        return forbidden("el rol ARCHIVOS no expone tareas de respaldo");
    }
    let Some(id) = backup_action_id(&id) else {
        return bad_request("identificador de tarea inválido");
    };
    let task = id.clone();
    let outcome = state
        .run_system_blocking(move || nas_engine::backup_control::stop(&Runner::new(), &task))
        .await
        .unwrap_or_else(|_| Err("detención interrumpida".to_string()));
    crate::routes::notifications::invalidate_notifications_cache(&state);

    match outcome {
        Ok(message) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_stop",
                &id,
                "SUCCESS",
                &message,
            )
            .await;
            axum::Json(ApiResponse::ok(
                serde_json::json!({ "message": message }),
                message,
            ))
            .into_response()
        }
        Err(error) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_stop",
                &id,
                "FAILED",
                &error,
            )
            .await;
            error_response(NasError::Invalid(error))
        }
    }
}

/// Devuelve las últimas líneas de la bitácora de una tarea.
pub async fn backup_logs_id(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
    axum::extract::Path(id): axum::extract::Path<String>,
    Query(query): Query<ExtQuery>,
) -> Response {
    if !state.role.has_backups() {
        return forbidden("el rol ARCHIVOS no expone tareas de respaldo");
    }
    let Some(id) = backup_action_id(&id) else {
        return bad_request("identificador de tarea inválido");
    };
    let lines = query.limit.unwrap_or(200);
    let task = id.clone();
    let outcome = state
        .run_system_blocking(move || nas_engine::backup_control::logs(&Runner::new(), &task, lines))
        .await
        .unwrap_or_else(|_| Err("lectura de bitácora interrumpida".to_string()));

    match outcome {
        Ok(output) => axum::Json(ApiResponse::ok(
            serde_json::json!({ "id": id, "output": output, "logs": output }),
            "Bitácora de la tarea",
        ))
        .into_response(),
        Err(error) => error_response(NasError::Invalid(error)),
    }
}

/// Lista los respaldos permanentes inmutables (Golden Snapshots).
pub async fn backups_permanent(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
    Query(query): Query<BackupPermanentQuery>,
) -> Response {
    if !state.role.has_backups() {
        return forbidden("el rol ARCHIVOS no expone respaldos permanentes");
    }
    let task = query.task;
    match state
        .run_system_blocking(move || {
            nas_engine::helpers::backup::list_permanent_backups(task.as_deref())
        })
        .await
    {
        Ok(Ok(list)) => axum::Json(ApiResponse::ok(list, "Respaldos permanentes")).into_response(),
        Ok(Err(error)) => error_response(error),
        Err(_) => server_error("consulta interrumpida"),
    }
}

/// Congela el último snapshot de una tarea como respaldo permanente (por ID en URL).
pub async fn backup_freeze_id(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
    axum::Json(body): axum::Json<FreezeBody>,
) -> Response {
    let actor = admin.user().username().to_string();
    if !state.role.has_backups() {
        return forbidden("el rol ARCHIVOS no expone tareas de respaldo");
    }
    let Some(id) = backup_action_id(&id) else {
        return bad_request("identificador de tarea inválido");
    };
    let tag = body.tag;
    let task = id.clone();
    let outcome = state
        .run_heavy_blocking(move || {
            nas_engine::backup_control::freeze(&Runner::new(), &task, tag.as_deref())
        })
        .await
        .unwrap_or_else(|_| Err("congelación interrumpida".to_string()));

    match outcome {
        Ok(msg) => {
            let cache_id = id.clone();
            let _ = state
                .run_system_blocking(move || {
                    crate::legacy::invalidate_task_storage_cache(&cache_id)
                })
                .await;
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_freeze",
                &id,
                "SUCCESS",
                &msg,
            )
            .await;
            axum::Json(ApiResponse::ok(serde_json::json!({ "message": msg }), msg)).into_response()
        }
        Err(err) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_freeze",
                &id,
                "FAILED",
                &err,
            )
            .await;
            error_response(NasError::Invalid(err))
        }
    }
}

/// Congela el último snapshot de una tarea como respaldo permanente (por cuerpo JSON).
pub async fn backup_freeze(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    axum::Json(body): axum::Json<FreezeBody>,
) -> Response {
    let actor = admin.user().username().to_string();
    if !state.role.has_backups() {
        return forbidden("el rol ARCHIVOS no expone tareas de respaldo");
    }
    let Some(id) = backup_action_id(&body.id) else {
        return bad_request("identificador de tarea inválido");
    };
    let tag = body.tag;
    let task = id.clone();
    let outcome = state
        .run_heavy_blocking(move || {
            nas_engine::backup_control::freeze(&Runner::new(), &task, tag.as_deref())
        })
        .await
        .unwrap_or_else(|_| Err("congelación interrumpida".to_string()));

    match outcome {
        Ok(msg) => {
            let cache_id = id.clone();
            let _ = state
                .run_system_blocking(move || {
                    crate::legacy::invalidate_task_storage_cache(&cache_id)
                })
                .await;
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_freeze",
                &id,
                "SUCCESS",
                &msg,
            )
            .await;
            axum::Json(ApiResponse::ok(serde_json::json!({ "message": msg }), msg)).into_response()
        }
        Err(err) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_freeze",
                &id,
                "FAILED",
                &err,
            )
            .await;
            error_response(NasError::Invalid(err))
        }
    }
}

/// Restaura un snapshot o respaldo permanente hacia el origen de red o destino local.
pub async fn backup_restore(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    axum::Json(body): axum::Json<RestoreBackupBody>,
) -> Response {
    let actor = admin.user().username().to_string();
    if !state.role.has_backups() {
        return forbidden("el rol ARCHIVOS no expone tareas de respaldo");
    }
    let Some(id) = backup_action_id(&body.id) else {
        return bad_request("identificador de tarea inválido");
    };
    let snap = body.snapshot;
    let tgt = body.target;
    let task = id.clone();
    let outcome = state
        .run_heavy_blocking(move || {
            nas_engine::backup_control::restore(&Runner::new(), &task, &snap, tgt.as_deref())
        })
        .await
        .unwrap_or_else(|_| Err("restauración interrumpida".to_string()));

    match outcome {
        Ok(msg) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_restore",
                &id,
                "SUCCESS",
                &msg,
            )
            .await;
            axum::Json(ApiResponse::ok(serde_json::json!({ "message": msg }), msg)).into_response()
        }
        Err(err) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_restore",
                &id,
                "FAILED",
                &err,
            )
            .await;
            error_response(NasError::Invalid(err))
        }
    }
}

/// Elimina un respaldo permanente inmutable.
pub async fn backup_permanent_delete(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    axum::Json(body): axum::Json<DeletePermanentBody>,
) -> Response {
    let actor = admin.user().username().to_string();
    if !state.role.has_backups() {
        return forbidden("el rol ARCHIVOS no expone tareas de respaldo");
    }
    let Some(id) = backup_action_id(&body.id) else {
        return bad_request("identificador de tarea inválido");
    };
    let name = body.name;
    let task = id.clone();
    let outcome = state
        .run_heavy_blocking(move || {
            nas_engine::backup_control::delete_permanent(&Runner::new(), &task, &name)
        })
        .await
        .unwrap_or_else(|_| Err("eliminación interrumpida".to_string()));

    match outcome {
        Ok(msg) => {
            let cache_id = id.clone();
            let _ = state
                .run_system_blocking(move || {
                    crate::legacy::invalidate_task_storage_cache(&cache_id)
                })
                .await;
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_permanent_delete",
                &id,
                "SUCCESS",
                &msg,
            )
            .await;
            axum::Json(ApiResponse::ok(serde_json::json!({ "message": msg }), msg)).into_response()
        }
        Err(err) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_permanent_delete",
                &id,
                "FAILED",
                &err,
            )
            .await;
            error_response(NasError::Invalid(err))
        }
    }
}

/// Cuerpo para previsualizar migración de respaldos permanentes al cambiar unidad.
#[derive(Debug, Deserialize)]
pub struct MigratePermPreviewBody {
    /// Identificador de la tarea.
    pub id: String,
    /// Unidad de destino para respaldos históricos (`principal` o `<id>`).
    #[serde(default)]
    pub dest_unit: String,
    /// Unidad de destino para respaldos permanentes (`""` = igual a históricos, `principal` o `<id>`).
    #[serde(default)]
    pub perm_dest_unit: String,
    /// Si está habilitado el respaldo permanente automático.
    #[serde(default = "default_true_flag")]
    pub auto_permanent: bool,
}

fn default_true_flag() -> bool {
    true
}

/// Cuerpo para iniciar la migración en segundo plano de respaldos permanentes.
#[derive(Debug, Deserialize)]
pub struct MigratePermStartBody {
    /// Identificador de la tarea.
    pub id: String,
    /// Unidad origen (`principal` o `<id>`).
    pub source_unit: String,
    /// Unidad destino (`principal` o `<id>`).
    pub target_unit: String,
}

/// Consulta opcional para listar el estado de migraciones permanentes.
#[derive(Debug, Deserialize)]
pub struct MigratePermStatusQuery {
    /// Filtrar por identificador de tarea.
    #[serde(default)]
    pub id: Option<String>,
}

fn effective_target_perm_unit(dest_unit: &str, perm_dest_unit: &str) -> String {
    let p = perm_dest_unit.trim();
    if !p.is_empty() && !p.eq_ignore_ascii_case("same") {
        return p.to_string();
    }
    let d = dest_unit.trim();
    if d.is_empty() {
        "principal".to_string()
    } else {
        d.to_string()
    }
}

/// Previsualiza si existen respaldos permanentes en otra unidad antes de guardar cambios.
pub async fn backup_perm_migrate_preview(
    State(state): State<AppState>,
    _admin: AdminUser,
    axum::Json(body): axum::Json<MigratePermPreviewBody>,
) -> Response {
    if !state.role.has_backups() {
        return forbidden("el rol ARCHIVOS no expone respaldos permanentes");
    }
    let Some(id) = backup_action_id(&body.id) else {
        return bad_request("identificador de tarea inválido");
    };
    if !body.auto_permanent {
        return axum::Json(ApiResponse::ok(
            serde_json::json!({
                "needs_prompt": false,
                "target_unit": effective_target_perm_unit(&body.dest_unit, &body.perm_dest_unit),
                "candidates": [],
                "active_migration": serde_json::Value::Null,
            }),
            "Sin migración requerida",
        ))
        .into_response();
    }

    let target_unit = effective_target_perm_unit(&body.dest_unit, &body.perm_dest_unit);
    let data_root = state.paths.data_root.clone();
    let state_dir = state.paths.state_dir.clone();
    let target_clone = target_unit.clone();
    let task_id = id.clone();

    match state
        .run_system_blocking(move || {
            let candidates = nas_engine::helpers::backup::inspect_permanent_migration_candidates(
                &Runner::new(),
                &data_root,
                &task_id,
                &target_clone,
            )?;
            let active =
                nas_engine::helpers::backup::read_permanent_migration_status(&state_dir, &task_id);
            Ok::<_, NasError>((candidates, active))
        })
        .await
    {
        Ok(Ok((candidates, active))) => {
            let needs_prompt = !candidates.is_empty();
            axum::Json(ApiResponse::ok(
                serde_json::json!({
                    "needs_prompt": needs_prompt,
                    "target_unit": target_unit,
                    "candidates": candidates,
                    "active_migration": active,
                }),
                "Previsualización de migración permanente",
            ))
            .into_response()
        }
        Ok(Err(error)) => error_response(error),
        Err(_) => server_error("previsualización interrumpida"),
    }
}

/// Inicia la migración en segundo plano de respaldos permanentes hacia otra unidad.
pub async fn backup_perm_migrate_start(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    axum::Json(body): axum::Json<MigratePermStartBody>,
) -> Response {
    let actor = admin.user().username().to_string();
    if !state.role.has_backups() {
        return forbidden("el rol ARCHIVOS no expone respaldos permanentes");
    }
    let Some(id) = backup_action_id(&body.id) else {
        return bad_request("identificador de tarea inválido");
    };
    let source_unit = body.source_unit.trim().to_string();
    let target_unit = body.target_unit.trim().to_string();
    if source_unit.is_empty() || target_unit.is_empty() {
        return bad_request("especifique unidad origen y destino");
    }
    if source_unit != "principal" && !nas_engine::storage_ops::valid_name(&source_unit) {
        return bad_request("unidad origen inválida");
    }
    if target_unit != "principal" && !nas_engine::storage_ops::valid_name(&target_unit) {
        return bad_request("unidad destino inválida");
    }
    if source_unit == target_unit {
        return bad_request("la unidad origen y destino no pueden ser iguales");
    }

    let task = id.clone();
    let src = source_unit.clone();
    let dst = target_unit.clone();
    let outcome = state
        .run_system_blocking(move || {
            run_backup_helper(&["migrate-permanent", &task, &src, &dst], None)
        })
        .await
        .unwrap_or_else(|_| Err("migración interrumpida".to_string()));

    match outcome {
        Ok(msg) => {
            let cache_id = id.clone();
            let _ = state
                .run_system_blocking(move || {
                    crate::legacy::invalidate_task_storage_cache(&cache_id)
                })
                .await;
            crate::routes::notifications::invalidate_notifications_cache(&state);
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_perm_migrate",
                &id,
                "SUCCESS",
                &format!("{source_unit}->{target_unit}"),
            )
            .await;
            axum::Json(ApiResponse::ok(serde_json::json!({ "message": msg }), msg)).into_response()
        }
        Err(err) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "backup_perm_migrate",
                &id,
                "FAILED",
                &err,
            )
            .await;
            error_response(NasError::Invalid(err))
        }
    }
}

/// Consulta el estado de migraciones permanentes en segundo plano.
pub async fn backup_perm_migrate_status(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
    Query(query): Query<MigratePermStatusQuery>,
) -> Response {
    if !state.role.has_backups() {
        return forbidden("el rol ARCHIVOS no expone respaldos permanentes");
    }
    let state_dir = state.paths.state_dir.clone();
    let task_filter = query.id;
    match state
        .run_system_blocking(move || {
            if let Some(id) = task_filter
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                match nas_engine::helpers::backup::read_permanent_migration_status(&state_dir, id) {
                    Some(st) => vec![st],
                    None => Vec::new(),
                }
            } else {
                nas_engine::helpers::backup::list_permanent_migration_statuses(&state_dir)
            }
        })
        .await
    {
        Ok(statuses) => axum::Json(ApiResponse::ok(
            serde_json::json!({ "statuses": statuses }),
            "Estado de migración permanente",
        ))
        .into_response(),
        Err(_) => server_error("consulta de estado interrumpida"),
    }
}
