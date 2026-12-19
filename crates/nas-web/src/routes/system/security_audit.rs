use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use nas_core::ApiResponse;
use nas_engine::helpers::security_audit::{read_security_audit_state, SecurityAuditState};
use nas_exec::Runner;
use serde::Deserialize;

use crate::extractors::AdminUser;
use crate::routes::common::{
    audit_ip, bad_request, extract_client_ip, is_rate_limited_db, rate_limited_response,
    run_nas_helper, server_error,
};
use crate::AppState;

/// Cuerpo para iniciar una auditoría de seguridad bajo demanda.
#[derive(Debug, Deserialize)]
pub struct SecurityAuditRunBody {
    /// Modo de auditoría (`quick`, `lynis`, `aide` o `aide_init`).
    pub mode: String,
}

/// Consulta el estado actual de auditorías (`quick`, `lynis`, `aide`) y disponibilidad de herramientas.
pub async fn security_audit_status(State(state): State<AppState>, _admin: AdminUser) -> Response {
    let paths = state.paths.clone();
    match state
        .run_system_blocking(move || {
            if let Ok(raw) = run_nas_helper("security-audit", &["status"], None, 10) {
                if let Ok(parsed) = serde_json::from_str::<SecurityAuditState>(raw.trim()) {
                    return parsed;
                }
            }
            read_security_audit_state(&Runner::new(), &paths)
        })
        .await
    {
        Ok(st) => Json(ApiResponse::ok(st, "Estado de auditoría de seguridad")).into_response(),
        Err(_) => server_error("consulta de auditoría interrumpida"),
    }
}

/// Ejecuta una auditoría rápida nativa o lanza un escaneo profundo en segundo plano (`lynis` / `aide`).
pub async fn security_audit_run(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    Json(body): Json<SecurityAuditRunBody>,
) -> Response {
    let user = admin.user().username().to_string();
    let mode = body.mode.trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "quick" | "lynis" | "aide" | "aide_init") {
        audit_ip(
            &state,
            &headers,
            &user,
            "security_audit",
            &mode,
            "FAILED",
            "modo inválido",
        )
        .await;
        return bad_request("modo de auditoría inválido (usa quick, lynis, aide o aide_init)");
    }

    let ip = extract_client_ip(&headers);
    if is_rate_limited_db(&state, format!("sec_audit:{ip}:{user}"), 120, 6).await {
        audit_ip(
            &state,
            &headers,
            &user,
            "security_audit",
            &mode,
            "FAILED",
            "rate_limit",
        )
        .await;
        return rate_limited_response(
            120,
            "Demasiadas ejecuciones de auditoría en poco tiempo. Espera unos minutos.",
        );
    }

    let mode_arg = mode.clone();
    match state
        .run_system_blocking(move || {
            run_nas_helper("security-audit", &["run", &mode_arg], None, 60)
        })
        .await
    {
        Ok(Ok(raw)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "security_audit",
                &mode,
                "SUCCESS",
                "",
            )
            .await;
            let payload: serde_json::Value = serde_json::from_str::<SecurityAuditState>(raw.trim())
                .ok()
                .and_then(|st| serde_json::to_value(st).ok())
                .unwrap_or_else(|| serde_json::json!({ "running": true, "mode": mode }));
            let msg = if mode == "quick" {
                "Auditoría rápida de seguridad completada."
            } else {
                "Auditoría iniciada en segundo plano con prioridad baja."
            };
            Json(ApiResponse::ok(payload, msg)).into_response()
        }
        Ok(Err(err)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "security_audit",
                &mode,
                "FAILED",
                &err,
            )
            .await;
            bad_request(&err)
        }
        Err(_) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "security_audit",
                &mode,
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("ejecución de auditoría interrumpida")
        }
    }
}
