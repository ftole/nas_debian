//! Gestión y listado seguro de reglas personalizadas del cortafuegos UFW.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use nas_core::ApiResponse;
use nas_engine::helpers::network::{
    is_protected_port, list_firewall_rules, validate_firewall_comment, FirewallRulesStatus,
};
use nas_exec::Runner;
use serde::Deserialize;

use crate::extractors::{AdminUser, AuthenticatedUser};
use crate::routes::common::{
    audit_ip, bad_request, enforce_rate_limit, error_response, extract_client_ip, fail_audited,
    forbidden, run_nas_helper, server_error,
};
use crate::AppState;

/// Cuerpo para abrir un puerto TCP/UDP con comentario en el cortafuegos UFW.
#[derive(Debug, Deserialize)]
pub struct FirewallAllowPortBody {
    /// Número de puerto (`1..=65535`).
    pub port: u16,
    /// Protocolo (`tcp` o `udp`).
    pub proto: String,
    /// Comentario obligatorio que describe para qué sirve el puerto.
    pub comment: String,
}

/// Cuerpo para eliminar una regla personalizada no crítica de UFW.
#[derive(Debug, Deserialize)]
pub struct FirewallDeletePortBody {
    /// Número de puerto (`1..=65535`).
    pub port: u16,
    /// Protocolo (`tcp` o `udp`).
    pub proto: String,
}

/// Lista el estado y reglas actuales del cortafuegos UFW (con comentarios y protección).
pub async fn network_firewall_list(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
) -> Response {
    match state
        .run_system_blocking(|| {
            if let Ok(raw) = run_nas_helper("network-manage", &["firewall-list"], None, 10) {
                if let Ok(parsed) = serde_json::from_str::<FirewallRulesStatus>(raw.trim()) {
                    return parsed;
                }
            }
            list_firewall_rules(&Runner::new())
        })
        .await
    {
        Ok(st) => Json(ApiResponse::ok(st, "Estado del cortafuegos UFW")).into_response(),
        Err(_) => server_error("consulta de cortafuegos interrumpida"),
    }
}

/// Habilita un puerto TCP/UDP en UFW con comentario obligatorio explicando su función.
pub async fn network_firewall_allow(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    Json(body): Json<FirewallAllowPortBody>,
) -> Response {
    let user = admin.user().username().to_string();
    let ip = extract_client_ip(&headers);
    let proto = body.proto.trim().to_ascii_lowercase();
    let target_label = format!("{}/{}", body.port, proto);
    if let Some(resp) = enforce_rate_limit(
        &state,
        &headers,
        format!("net_fw_add:{ip}:{user}"),
        60,
        12,
        (&user, "network_firewall_allow", &target_label),
        "Demasiadas modificaciones de cortafuegos seguidas.",
    )
    .await
    {
        return resp;
    }
    if body.port == 0 {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_firewall_allow",
            &target_label,
            "puerto inválido",
            bad_request("el puerto debe estar entre 1 y 65535"),
        )
        .await;
    }
    if proto != "tcp" && proto != "udp" {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_firewall_allow",
            &target_label,
            "protocolo inválido",
            bad_request("el protocolo debe ser 'tcp' o 'udp'"),
        )
        .await;
    }
    let comment = match validate_firewall_comment(&body.comment) {
        Ok(c) => c,
        Err(err) => {
            let msg = err.to_string();
            return fail_audited(
                &state,
                &headers,
                &user,
                "network_firewall_allow",
                &target_label,
                &msg,
                error_response(err),
            )
            .await;
        }
    };

    let port_str = body.port.to_string();
    let proto_arg = proto.clone();
    let comment_arg = comment.clone();

    match state
        .run_system_blocking(move || {
            run_nas_helper(
                "network-manage",
                &["allow-port", &port_str, &proto_arg, &comment_arg],
                None,
                60,
            )
        })
        .await
    {
        Ok(Ok(msg)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_firewall_allow",
                &target_label,
                "SUCCESS",
                &comment,
            )
            .await;
            Json(ApiResponse::ok(
                serde_json::json!({ "port": body.port, "proto": proto, "comment": comment }),
                msg.trim(),
            ))
            .into_response()
        }
        Ok(Err(err)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_firewall_allow",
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
                "network_firewall_allow",
                &target_label,
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("habilitación de puerto interrumpida")
        }
    }
}

/// Elimina una regla personalizada de puerto en UFW (protege puertos esenciales anti-lockout).
pub async fn network_firewall_delete(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    Json(body): Json<FirewallDeletePortBody>,
) -> Response {
    let user = admin.user().username().to_string();
    let ip = extract_client_ip(&headers);
    let proto = body.proto.trim().to_ascii_lowercase();
    let target_label = format!("{}/{}", body.port, proto);
    if let Some(resp) = enforce_rate_limit(
        &state,
        &headers,
        format!("net_fw_del:{ip}:{user}"),
        60,
        12,
        (&user, "network_firewall_delete", &target_label),
        "Demasiadas modificaciones de cortafuegos seguidas.",
    )
    .await
    {
        return resp;
    }
    if body.port == 0 {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_firewall_delete",
            &target_label,
            "puerto inválido",
            bad_request("el puerto debe estar entre 1 y 65535"),
        )
        .await;
    }
    if proto != "tcp" && proto != "udp" {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_firewall_delete",
            &target_label,
            "protocolo inválido",
            bad_request("el protocolo debe ser 'tcp' o 'udp'"),
        )
        .await;
    }
    if is_protected_port(body.port) {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_firewall_delete",
            &target_label,
            "puerto protegido",
            forbidden(
                "puerto protegido: no se puede eliminar una regla esencial de SSH, Web o Samba",
            ),
        )
        .await;
    }

    let port_str = body.port.to_string();
    let proto_arg = proto.clone();

    match state
        .run_system_blocking(move || {
            run_nas_helper(
                "network-manage",
                &["remove-port", &port_str, &proto_arg],
                None,
                25,
            )
        })
        .await
    {
        Ok(Ok(msg)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_firewall_delete",
                &target_label,
                "SUCCESS",
                "",
            )
            .await;
            Json(ApiResponse::ok(
                serde_json::json!({ "port": body.port, "proto": proto }),
                msg.trim(),
            ))
            .into_response()
        }
        Ok(Err(err)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_firewall_delete",
                &target_label,
                "FAILED",
                &err,
            )
            .await;
            if err.contains("protegido") {
                forbidden(&err)
            } else {
                bad_request(&err)
            }
        }
        Err(_) => {
            fail_audited(
                &state,
                &headers,
                &user,
                "network_firewall_delete",
                &target_label,
                "interrumpido",
                server_error("eliminación de regla de puerto interrumpida"),
            )
            .await
        }
    }
}
