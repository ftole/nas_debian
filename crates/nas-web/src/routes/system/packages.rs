use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use nas_core::ApiResponse;
use nas_engine::helpers::packages::{
    collect_packages_overview, validate_package_name, PackagesOverview,
};
use nas_exec::Runner;
use serde::Deserialize;

use crate::extractors::AdminUser;
use crate::routes::common::{
    audit_ip, bad_request, error_response, extract_client_ip, is_rate_limited_db,
    rate_limited_response, run_nas_helper, server_error,
};
use crate::AppState;

/// Cuerpo para actualizar uno o todos los paquetes Debian con actualización disponible.
#[derive(Debug, Deserialize)]
pub struct PackageUpgradeBody {
    /// Modo de actualización (`one` o `all`).
    pub mode: String,
    /// Nombre del paquete cuando `mode == "one"`.
    #[serde(default)]
    pub package: String,
}

/// Lista los programas instalados (`dpkg-query`) y actualizaciones disponibles (`apt list`).
pub async fn system_packages_list(State(state): State<AppState>, _admin: AdminUser) -> Response {
    let paths = state.paths.clone();
    match state
        .run_system_blocking(move || {
            if let Ok(raw) = run_nas_helper("package-manage", &["status"], None, 20) {
                if let Ok(parsed) = serde_json::from_str::<PackagesOverview>(raw.trim()) {
                    return parsed;
                }
            }
            collect_packages_overview(&Runner::new(), &paths)
        })
        .await
    {
        Ok(overview) => Json(ApiResponse::ok(
            overview,
            "Inventario de paquetes del sistema",
        ))
        .into_response(),
        Err(_) => server_error("consulta de paquetes interrumpida"),
    }
}

/// Sincroniza los índices APT (`apt-get update`) en segundo plano con prioridad baja.
pub async fn system_packages_check(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
) -> Response {
    let user = admin.user().username().to_string();
    let ip = extract_client_ip(&headers);
    if is_rate_limited_db(&state, format!("pkg_check:{ip}:{user}"), 120, 6).await {
        audit_ip(
            &state,
            &headers,
            &user,
            "packages_check",
            "apt",
            "FAILED",
            "rate_limit",
        )
        .await;
        return rate_limited_response(
            120,
            "Demasiadas comprobaciones de repositorios seguidas. Espera un momento.",
        );
    }

    match state
        .run_system_blocking(move || run_nas_helper("package-manage", &["check"], None, 60))
        .await
    {
        Ok(Ok(raw)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "packages_check",
                "apt",
                "SUCCESS",
                "",
            )
            .await;
            let payload: serde_json::Value = serde_json::from_str::<PackagesOverview>(raw.trim())
                .ok()
                .and_then(|st| serde_json::to_value(st).ok())
                .unwrap_or_else(|| serde_json::json!({ "running": true, "active_mode": "check" }));
            Json(ApiResponse::ok(
                payload,
                "Comprobación de actualizaciones iniciada en segundo plano.",
            ))
            .into_response()
        }
        Ok(Err(err)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "packages_check",
                "apt",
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
                "packages_check",
                "apt",
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("comprobación de paquetes interrumpida")
        }
    }
}

/// Actualiza uno o todos los paquetes pendientes conservando configuraciones y sin `autoremove`.
pub async fn system_packages_upgrade(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    Json(body): Json<PackageUpgradeBody>,
) -> Response {
    let user = admin.user().username().to_string();
    let mode = body.mode.trim().to_ascii_lowercase();
    if mode != "one" && mode != "all" {
        audit_ip(
            &state,
            &headers,
            &user,
            "packages_upgrade",
            &mode,
            "FAILED",
            "modo inválido",
        )
        .await;
        return bad_request("modo inválido (usa 'one' o 'all')");
    }

    let pkg = if mode == "one" {
        match validate_package_name(&body.package) {
            Ok(p) => Some(p),
            Err(err) => {
                let msg = err.to_string();
                audit_ip(
                    &state,
                    &headers,
                    &user,
                    "packages_upgrade",
                    body.package.trim(),
                    "FAILED",
                    &msg,
                )
                .await;
                return error_response(err);
            }
        }
    } else {
        None
    };

    let target_label = pkg.clone().unwrap_or_else(|| "all".to_string());
    let ip = extract_client_ip(&headers);
    if is_rate_limited_db(&state, format!("pkg_upg:{ip}:{user}"), 120, 6).await {
        audit_ip(
            &state,
            &headers,
            &user,
            "packages_upgrade",
            &target_label,
            "FAILED",
            "rate_limit",
        )
        .await;
        return rate_limited_response(
            120,
            "Demasiadas solicitudes de actualización seguidas. Espera un momento.",
        );
    }

    let pkg_arg = pkg.clone();
    match state
        .run_system_blocking(move || {
            if let Some(p) = pkg_arg {
                run_nas_helper("package-manage", &["upgrade-one", &p], None, 60)
            } else {
                run_nas_helper("package-manage", &["upgrade-all"], None, 60)
            }
        })
        .await
    {
        Ok(Ok(raw)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "packages_upgrade",
                &target_label,
                "SUCCESS",
                &mode,
            )
            .await;
            let payload: serde_json::Value = serde_json::from_str::<PackagesOverview>(raw.trim())
                .ok()
                .and_then(|st| serde_json::to_value(st).ok())
                .unwrap_or_else(|| serde_json::json!({ "running": true }));
            let msg = match pkg {
                Some(p) => format!("Actualización de '{p}' iniciada en segundo plano."),
                None => "Actualización segura de paquetes iniciada en segundo plano.".to_string(),
            };
            Json(ApiResponse::ok(payload, msg)).into_response()
        }
        Ok(Err(err)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "packages_upgrade",
                &target_label,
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
                "packages_upgrade",
                &target_label,
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("actualización de paquetes interrumpida")
        }
    }
}
