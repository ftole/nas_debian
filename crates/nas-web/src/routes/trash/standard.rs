//! Rutas de borrado y papelera estándar del gestor de archivos.

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};

use super::{DeleteBody, TrashBody};
use crate::{
    extractors::{AdminUser, AuthenticatedUser},
    routes::{
        common::{audit_ip, error_response, forbidden, server_error, ApiResponse, ExtQuery},
        files::file_root_for_async,
    },
    AppState,
};

/// Envía un elemento a la papelera interna o lo borra definitivamente.
pub async fn files_delete(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    headers: HeaderMap,
    axum::Json(body): axum::Json<DeleteBody>,
) -> Response {
    if body.permanent && !user.is_admin() {
        audit_ip(
            &state,
            &headers,
            user.username(),
            "file_delete_permanent",
            &body.path,
            "DENIED",
            "requiere administrador",
        )
        .await;
        return forbidden("se requieren privilegios de administrador");
    }
    let root = match file_root_for_async(&state, body.root.as_deref()).await {
        Ok(root) => root,
        Err(response) => return *response,
    };
    let path = body.path;

    let client = user.clone();
    let audit_path = path.clone();
    let permanent = body.permanent;

    let outcome = state
        .run_system_blocking(move || {
            if permanent {
                root.delete_permanent(&path).map(|_| None)
            } else {
                root.trash_with_actor(&path, &client).map(Some)
            }
        })
        .await;

    match outcome {
        Ok(Ok(target)) => {
            let action = if permanent {
                "file_delete_permanent"
            } else {
                "file_delete"
            };
            audit_ip(
                &state,
                &headers,
                user.username(),
                action,
                &audit_path,
                "SUCCESS",
                "",
            )
            .await;
            let msg = if permanent {
                "Elemento eliminado definitivamente"
            } else {
                "Elemento movido a la papelera"
            };
            axum::Json(ApiResponse::ok(
                serde_json::json!({
                    "trash": target.map(|t| t.display().to_string()),
                    "permanent": permanent,
                }),
                msg,
            ))
            .into_response()
        }
        Ok(Err(error)) => {
            let action = if permanent {
                "file_delete_permanent"
            } else {
                "file_delete"
            };
            audit_ip(
                &state,
                &headers,
                user.username(),
                action,
                &audit_path,
                "FAILED",
                &error.to_string(),
            )
            .await;
            error_response(error)
        }
        Err(_) => {
            let action = if permanent {
                "file_delete_permanent"
            } else {
                "file_delete"
            };
            audit_ip(
                &state,
                &headers,
                user.username(),
                action,
                &audit_path,
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("borrado interrumpido")
        }
    }
}

pub(super) async fn trash_root_for_async(
    state: &AppState,
    root: Option<&str>,
) -> Result<crate::files::FileRoot, Box<Response>> {
    let requested = root.unwrap_or("").trim();
    if requested.eq_ignore_ascii_case("nas") || requested.eq_ignore_ascii_case("principal") {
        if !state.role.has_shares() {
            return Err(Box::new(forbidden(
                "el rol BACKUP no expone carpetas compartidas; selecciona Backups o una unidad",
            )));
        }
        return file_root_for_async(state, Some("nas")).await;
    }
    if requested.is_empty()
        || requested.eq_ignore_ascii_case("backups")
        || requested.eq_ignore_ascii_case("permanent")
        || requested.eq_ignore_ascii_case("backups_permanentes")
    {
        if !requested.is_empty() && !state.role.has_backups() {
            return Err(Box::new(forbidden(
                "el rol ARCHIVOS no expone respaldos históricos ni permanentes",
            )));
        }
        let data_root = state.paths.data_root.clone();
        return match state
            .run_system_blocking(move || crate::files::FileRoot::new(data_root))
            .await
        {
            Ok(Ok(fr)) => Ok(fr),
            Ok(Err(err)) => Err(Box::new(server_error(&err.to_string()))),
            Err(_) => Err(Box::new(server_error(
                "resolución de papelera interrumpida",
            ))),
        };
    }
    file_root_for_async(state, Some(requested)).await
}

/// Lista la papelera interna.
pub async fn files_trash(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
    Query(query): Query<ExtQuery>,
) -> Response {
    let root = match trash_root_for_async(&state, query.root.as_deref()).await {
        Ok(root) => root,
        Err(response) => return *response,
    };

    match state
        .run_system_blocking(move || root.trash_entries())
        .await
    {
        Ok(Ok(items)) => axum::Json(ApiResponse::ok(
            crate::legacy::trash_listing(&items),
            "Papelera",
        ))
        .into_response(),
        Ok(Err(error)) => error_response(error),
        Err(_) => server_error("papelera interrumpida"),
    }
}

/// Restaura un elemento de la papelera.
pub async fn trash_restore(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    headers: HeaderMap,
    axum::Json(body): axum::Json<TrashBody>,
) -> Response {
    let actor = user.username().to_string();
    let audit_id = body.id.clone();
    let root = match trash_root_for_async(&state, body.root.as_deref()).await {
        Ok(root) => root,
        Err(response) => return *response,
    };
    match state
        .run_system_blocking(move || root.restore_trash(&body.id))
        .await
    {
        Ok(Ok(name)) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "trash_restore",
                &audit_id,
                "SUCCESS",
                "",
            )
            .await;
            axum::Json(ApiResponse::ok(
                serde_json::json!({ "restored": name }),
                "Elemento restaurado",
            ))
            .into_response()
        }
        Ok(Err(error)) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "trash_restore",
                &audit_id,
                "FAILED",
                &error.to_string(),
            )
            .await;
            error_response(error)
        }
        Err(_) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "trash_restore",
                &audit_id,
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("restauración interrumpida")
        }
    }
}

/// Elimina definitivamente un elemento de la papelera.
pub async fn trash_delete(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    axum::Json(body): axum::Json<TrashBody>,
) -> Response {
    let actor = admin.username().to_string();
    let audit_id = body.id.clone();
    let root = match trash_root_for_async(&state, body.root.as_deref()).await {
        Ok(root) => root,
        Err(response) => return *response,
    };
    match state
        .run_system_blocking(move || root.delete_trash(&body.id))
        .await
    {
        Ok(Ok(())) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "trash_delete",
                &audit_id,
                "SUCCESS",
                "",
            )
            .await;
            axum::Json(ApiResponse::<serde_json::Value>::ok_empty(
                "Elemento eliminado",
            ))
            .into_response()
        }
        Ok(Err(error)) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "trash_delete",
                &audit_id,
                "FAILED",
                &error.to_string(),
            )
            .await;
            error_response(error)
        }
        Err(_) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "trash_delete",
                &audit_id,
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("borrado interrumpido")
        }
    }
}

/// Vacía la papelera.
pub async fn trash_empty(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let actor = admin.username().to_string();
    let trash_body: Option<TrashBody> = if body.is_empty() {
        None
    } else {
        serde_json::from_slice(&body).ok()
    };
    let root_param = trash_body.as_ref().and_then(|b| b.root.as_deref());
    let root = match trash_root_for_async(&state, root_param).await {
        Ok(root) => root,
        Err(response) => return *response,
    };
    match state
        .run_system_blocking(move || root.empty_trash_detailed())
        .await
    {
        Ok(Ok((removed, skipped_privileged))) => {
            let msg = if skipped_privileged > 0 {
                format!(
                    "Se eliminaron {removed} elemento(s); {skipped_privileged} elemento(s) privilegiado(s) requieren credenciales root/sudo"
                )
            } else {
                "Papelera vaciada".to_string()
            };
            audit_ip(
                &state,
                &headers,
                &actor,
                "trash_empty",
                "trash",
                "SUCCESS",
                &format!("removed={removed} skipped_privileged={skipped_privileged}"),
            )
            .await;
            axum::Json(ApiResponse::ok(
                serde_json::json!({
                    "removed": removed,
                    "skipped_privileged": skipped_privileged,
                }),
                &msg,
            ))
            .into_response()
        }
        Ok(Err(error)) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "trash_empty",
                "trash",
                "FAILED",
                &error.to_string(),
            )
            .await;
            error_response(error)
        }
        Err(_) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "trash_empty",
                "trash",
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("vaciado interrumpido")
        }
    }
}

/// Restaura todos los elementos de la papelera.
pub async fn trash_restore_all(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let actor = user.username().to_string();
    let trash_body: Option<TrashBody> = if body.is_empty() {
        None
    } else {
        serde_json::from_slice(&body).ok()
    };
    let root_param = trash_body.as_ref().and_then(|b| b.root.as_deref());
    let root = match trash_root_for_async(&state, root_param).await {
        Ok(root) => root,
        Err(response) => return *response,
    };
    match state
        .run_system_blocking(move || {
            let entries = root.trash_entries()?;
            let mut restored = 0u32;
            let mut skipped_privileged = 0u32;
            for entry in entries {
                if entry.privileged {
                    skipped_privileged += 1;
                    continue;
                }
                if root.restore_trash(&entry.id).is_ok() {
                    restored += 1;
                }
            }
            Ok::<_, nas_core::NasError>((restored, skipped_privileged))
        })
        .await
    {
        Ok(Ok((restored, skipped_privileged))) => {
            let msg = if skipped_privileged > 0 {
                format!(
                    "Se restauraron {restored} elemento(s); {skipped_privileged} elemento(s) privilegiado(s) deben restaurarse individualmente con root/sudo"
                )
            } else {
                "Papelera restaurada".to_string()
            };
            audit_ip(
                &state,
                &headers,
                &actor,
                "trash_restore_all",
                "trash",
                "SUCCESS",
                &format!("restored={restored} skipped_privileged={skipped_privileged}"),
            )
            .await;
            axum::Json(ApiResponse::ok(
                serde_json::json!({
                    "restored": restored,
                    "skipped_privileged": skipped_privileged,
                }),
                &msg,
            ))
            .into_response()
        }
        Ok(Err(error)) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "trash_restore_all",
                "trash",
                "FAILED",
                &error.to_string(),
            )
            .await;
            error_response(error)
        }
        Err(_) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "trash_restore_all",
                "trash",
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("restauración interrumpida")
        }
    }
}
