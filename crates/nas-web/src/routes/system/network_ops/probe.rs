//! Diagnóstico activo de red: verificación en vivo de DNS y conectividad (`ping` / `dns`).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use nas_core::ApiResponse;
use nas_engine::network::{check_dns_server, probe_connectivity};
use nas_exec::Runner;
use serde::Deserialize;

use crate::extractors::{AdminUser, AuthenticatedUser};
use crate::routes::common::{
    audit_ip, enforce_rate_limit, error_response, extract_client_ip, fail_audited, server_error,
};
use crate::AppState;

/// Cuerpo para probar en vivo un servidor DNS candidato (formato, latencia y proveedor/hostname).
#[derive(Debug, Deserialize)]
pub struct DnsCheckBody {
    /// Dirección IPv4 del servidor DNS a comprobar.
    pub ip: String,
}

/// Comprueba en vivo si una IPv4 responde como servidor DNS y obtiene su proveedor o hostname.
pub async fn network_dns_check(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    Json(body): Json<DnsCheckBody>,
) -> Response {
    let user = admin.user().username().to_string();
    let ip = extract_client_ip(&headers);
    if let Some(resp) = enforce_rate_limit(
        &state,
        &headers,
        format!("net_dns_chk:{ip}"),
        60,
        40,
        (&user, "network_dns_check", body.ip.trim()),
        "Demasiadas comprobaciones de DNS seguidas.",
    )
    .await
    {
        return resp;
    }
    let target = body.ip.trim().to_string();
    let target_log = target.clone();
    match state
        .run_system_blocking(move || check_dns_server(&Runner::new(), &target))
        .await
    {
        Ok(Ok(res)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_dns_check",
                &target_log,
                "SUCCESS",
                if res.reachable {
                    "reachable"
                } else {
                    "unreachable"
                },
            )
            .await;
            Json(ApiResponse::ok(res, "Comprobación DNS completada")).into_response()
        }
        Ok(Err(err)) => {
            let msg = err.to_string();
            fail_audited(
                &state,
                &headers,
                &user,
                "network_dns_check",
                &target_log,
                &msg,
                error_response(err),
            )
            .await
        }
        Err(_) => {
            fail_audited(
                &state,
                &headers,
                &user,
                "network_dns_check",
                &target_log,
                "interrumpido",
                server_error("comprobación DNS interrumpida"),
            )
            .await
        }
    }
}

/// Cuerpo para probar conectividad (`ping` o `dns`).
#[derive(Debug, Deserialize)]
pub struct NetworkProbeBody {
    /// Tipo de prueba (`ping` o `dns`).
    pub kind: String,
    /// IPv4 o hostname objetivo.
    pub target: String,
}

/// Ejecuta un diagnóstico activo seguro (`ping` o resolución `dns`) bajo demanda.
pub async fn network_probe(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    headers: HeaderMap,
    Json(body): Json<NetworkProbeBody>,
) -> Response {
    let ip = extract_client_ip(&headers);
    let actor = user.username().to_string();
    if let Some(resp) = enforce_rate_limit(
        &state,
        &headers,
        format!("net_probe:{ip}:{actor}"),
        60,
        20,
        (
            &actor,
            "network_probe",
            &format!("{}:{}", body.kind.trim(), body.target.trim()),
        ),
        "Demasiadas pruebas de conectividad en el último minuto. Espera unos segundos.",
    )
    .await
    {
        return resp;
    }

    let kind = body.kind.clone();
    let target = body.target.clone();
    let target_log = format!("{}:{}", kind.trim(), target.trim());
    match state
        .run_system_blocking(move || probe_connectivity(&Runner::new(), &kind, &target))
        .await
    {
        Ok(Ok(res)) => {
            audit_ip(
                &state,
                &headers,
                &actor,
                "network_probe",
                &target_log,
                "SUCCESS",
                if res.ok { "ok" } else { "no_reply" },
            )
            .await;
            Json(ApiResponse::ok(res, "Diagnóstico de red completado")).into_response()
        }
        Ok(Err(err)) => {
            let msg = err.to_string();
            fail_audited(
                &state,
                &headers,
                &actor,
                "network_probe",
                &target_log,
                &msg,
                error_response(err),
            )
            .await
        }
        Err(_) => {
            fail_audited(
                &state,
                &headers,
                &actor,
                "network_probe",
                &target_log,
                "interrumpido",
                server_error("diagnóstico de red interrumpido"),
            )
            .await
        }
    }
}
