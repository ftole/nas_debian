use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use nas_core::{ApiResponse, NasError};
use nas_engine::helpers::network::{
    is_protected_port, list_firewall_rules, parse_dns_servers, parse_ipv4_cidr,
    validate_firewall_comment, validate_gateway_in_subnet, validate_managed_interface,
    validate_workgroup, FirewallRulesStatus, PendingNetworkChange,
};
use nas_engine::network::{check_dns_server, probe_connectivity};
use nas_exec::Runner;
use serde::Deserialize;

use crate::extractors::{AdminUser, AuthenticatedUser};
use crate::routes::common::{
    audit_ip, bad_request, error_response, extract_client_ip, forbidden, is_rate_limited_db,
    rate_limited_response, run_nas_helper, server_error,
};
use crate::AppState;

/// Cuerpo para probar en vivo un servidor DNS candidato (formato, latencia y proveedor/hostname).
#[derive(Debug, Deserialize)]
pub struct DnsCheckBody {
    /// Dirección IPv4 del servidor DNS a comprobar.
    pub ip: String,
}

async fn fail_audited(
    state: &AppState,
    headers: &HeaderMap,
    user: &str,
    action: &str,
    target: &str,
    detail: &str,
    resp: Response,
) -> Response {
    audit_ip(state, headers, user, action, target, "FAILED", detail).await;
    resp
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
    if is_rate_limited_db(&state, format!("net_dns_chk:{ip}"), 60, 40).await {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_dns_check",
            body.ip.trim(),
            "rate_limit",
            rate_limited_response(60, "Demasiadas comprobaciones de DNS seguidas."),
        )
        .await;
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

/// Cuerpo para actualizar servidores DNS.
#[derive(Debug, Deserialize)]
pub struct NetworkDnsBody {
    /// Servidores DNS separados por coma o espacio (1 a 3 IPv4).
    pub servers: String,
}

/// Cuerpo para actualizar el Workgroup SMB.
#[derive(Debug, Deserialize)]
pub struct NetworkWorkgroupBody {
    /// Nuevo nombre de Workgroup NetBIOS.
    pub workgroup: String,
}

/// Cuerpo para controlar servicios permitidos de descubrimiento (`wsdd2`, `nmbd`).
#[derive(Debug, Deserialize)]
pub struct NetworkServiceBody {
    /// Servicio (`wsdd2` o `nmbd`).
    pub service: String,
    /// Acción (`restart`, `enable` o `disable`).
    pub action: String,
}

/// Cuerpo para reconfigurar interfaz de red con confirmación explícita y rollback 90s.
#[derive(Debug, Deserialize)]
pub struct NetworkInterfaceBody {
    /// Nombre de la interfaz (`eno1`, `eth0`, etc.).
    pub iface: String,
    /// Modo (`static` o `dhcp`).
    pub mode: String,
    /// Dirección IPv4 en formato CIDR (`10.10.1.222/24`) si `mode == "static"`.
    #[serde(default)]
    pub address: String,
    /// Puerta de enlace IPv4 opcional si `mode == "static"`.
    #[serde(default)]
    pub gateway: String,
    /// MTU opcional (`576..=9000`).
    #[serde(default)]
    pub mtu: Option<u32>,
    /// Frase de confirmación explícita (`SI-CAMBIAR-RED`).
    #[serde(default)]
    pub confirm: String,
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
    if is_rate_limited_db(&state, format!("net_probe:{ip}:{actor}"), 60, 20).await {
        return rate_limited_response(
            60,
            "Demasiadas pruebas de conectividad en el último minuto. Espera unos segundos.",
        );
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

/// Configura servidores DNS IPv4 de forma atómica.
pub async fn network_set_dns(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    Json(body): Json<NetworkDnsBody>,
) -> Response {
    let user = admin.user().username().to_string();
    let ip = extract_client_ip(&headers);
    if is_rate_limited_db(&state, format!("net_dns:{ip}:{user}"), 60, 10).await {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_dns",
            "resolv.conf",
            "rate_limit",
            rate_limited_response(60, "Demasiados cambios de DNS seguidos."),
        )
        .await;
    }
    let servers = match parse_dns_servers(&body.servers) {
        Ok(list) => list,
        Err(err) => {
            let msg = err.to_string();
            return fail_audited(
                &state,
                &headers,
                &user,
                "network_dns",
                "resolv.conf",
                &msg,
                error_response(err),
            )
            .await;
        }
    };
    let arg = servers.join(",");

    match state
        .run_system_blocking(move || run_nas_helper("network-manage", &["set-dns", &arg], None, 20))
        .await
    {
        Ok(Ok(msg)) => {
            let detail = servers.join(",");
            audit_ip(
                &state,
                &headers,
                &user,
                "network_dns",
                &detail,
                "SUCCESS",
                "",
            )
            .await;
            Json(ApiResponse::ok(
                serde_json::json!({ "dns": servers }),
                msg.trim(),
            ))
            .into_response()
        }
        Ok(Err(err)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_dns",
                "resolv.conf",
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
                "network_dns",
                "resolv.conf",
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("operación DNS interrumpida")
        }
    }
}

/// Actualiza el Workgroup SMB (bloqueado si el servidor pertenece a Active Directory).
pub async fn network_set_workgroup(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    Json(body): Json<NetworkWorkgroupBody>,
) -> Response {
    let user = admin.user().username().to_string();
    let ip = extract_client_ip(&headers);
    if is_rate_limited_db(&state, format!("net_wg:{ip}:{user}"), 60, 8).await {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_workgroup",
            "smb.conf",
            "rate_limit",
            rate_limited_response(60, "Demasiados cambios de grupo de trabajo seguidos."),
        )
        .await;
    }
    let wg = match validate_workgroup(&body.workgroup) {
        Ok(v) => v,
        Err(err) => {
            let msg = err.to_string();
            return fail_audited(
                &state,
                &headers,
                &user,
                "network_workgroup",
                "smb.conf",
                &msg,
                error_response(err),
            )
            .await;
        }
    };

    let wg_arg = wg.clone();
    match state
        .run_system_blocking(move || {
            run_nas_helper("network-manage", &["set-workgroup", &wg_arg], None, 25)
        })
        .await
    {
        Ok(Ok(msg)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_workgroup",
                &wg,
                "SUCCESS",
                "",
            )
            .await;
            Json(ApiResponse::ok(
                serde_json::json!({ "workgroup": wg }),
                msg.trim(),
            ))
            .into_response()
        }
        Ok(Err(err)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_workgroup",
                &wg,
                "FAILED",
                &err,
            )
            .await;
            if err.contains("Active Directory") {
                (
                    StatusCode::CONFLICT,
                    Json(ApiResponse::<serde_json::Value>::error(err)),
                )
                    .into_response()
            } else {
                bad_request(&err)
            }
        }
        Err(_) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_workgroup",
                &wg,
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("actualización de Workgroup interrumpida")
        }
    }
}

/// Controla únicamente servicios de descubrimiento permitidos (`wsdd2`, `nmbd`).
pub async fn network_control_service(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    Json(body): Json<NetworkServiceBody>,
) -> Response {
    let user = admin.user().username().to_string();
    let ip = extract_client_ip(&headers);
    let svc = body.service.trim().to_string();
    let act = body.action.trim().to_string();
    if is_rate_limited_db(&state, format!("net_svc:{ip}:{user}"), 60, 12).await {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_service",
            &svc,
            "rate_limit",
            rate_limited_response(60, "Demasiadas operaciones de servicio seguidas."),
        )
        .await;
    }
    if svc != "wsdd2" && svc != "nmbd" {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_service",
            &svc,
            "servicio protegido",
            forbidden("servicio protegido: solo se puede gestionar wsdd2 o nmbd desde Redes"),
        )
        .await;
    }
    if !matches!(act.as_str(), "restart" | "enable" | "disable") {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_service",
            &svc,
            "acción inválida",
            bad_request("acción de servicio inválida"),
        )
        .await;
    }

    let svc_arg = svc.clone();
    let act_arg = act.clone();
    match state
        .run_system_blocking(move || {
            run_nas_helper(
                "network-manage",
                &["control-discovery", &svc_arg, &act_arg],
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
                "network_service",
                &svc,
                "SUCCESS",
                &act,
            )
            .await;
            Json(ApiResponse::ok(
                serde_json::json!({ "service": svc, "action": act }),
                msg.trim(),
            ))
            .into_response()
        }
        Ok(Err(err)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_service",
                &svc,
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
                "network_service",
                &svc,
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("control de servicio de red interrumpido")
        }
    }
}

/// Configura una interfaz de red física con temporizador automático de reversión de 90 segundos.
pub async fn network_apply_interface(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    Json(body): Json<NetworkInterfaceBody>,
) -> Response {
    let user = admin.user().username().to_string();
    let req_ip = extract_client_ip(&headers);
    let raw_iface = body.iface.trim().to_string();
    if is_rate_limited_db(&state, format!("net_iface:{req_ip}:{user}"), 120, 6).await {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_interface",
            &raw_iface,
            "rate_limit",
            rate_limited_response(120, "Demasiados cambios de interfaz en poco tiempo."),
        )
        .await;
    }
    if body.confirm.trim() != "SI-CAMBIAR-RED" {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_interface",
            &raw_iface,
            "confirmación faltante",
            bad_request("confirmación requerida: escribe exactamente SI-CAMBIAR-RED"),
        )
        .await;
    }
    let iface = match validate_managed_interface(&body.iface) {
        Ok(v) => v,
        Err(err) => {
            let msg = err.to_string();
            return fail_audited(
                &state,
                &headers,
                &user,
                "network_interface",
                &raw_iface,
                &msg,
                error_response(err),
            )
            .await;
        }
    };
    let mode = body.mode.trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "static" | "dhcp") {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_interface",
            &iface,
            "modo inválido",
            bad_request("modo inválido (usa static o dhcp)"),
        )
        .await;
    }
    if let Some(mtu) = body.mtu {
        if !(576..=9000).contains(&mtu) {
            return fail_audited(
                &state,
                &headers,
                &user,
                "network_interface",
                &iface,
                "MTU inválido",
                bad_request("MTU debe estar entre 576 y 9000"),
            )
            .await;
        }
    }
    if mode == "static" {
        let (ip, prefix) = match parse_ipv4_cidr(&body.address) {
            Ok(pair) => pair,
            Err(err) => {
                let msg = err.to_string();
                return fail_audited(
                    &state,
                    &headers,
                    &user,
                    "network_interface",
                    &iface,
                    &msg,
                    error_response(err),
                )
                .await;
            }
        };
        let gw = body.gateway.trim();
        if !gw.is_empty() {
            if let Err(err) = validate_gateway_in_subnet(ip, prefix, gw) {
                let msg = err.to_string();
                return fail_audited(
                    &state,
                    &headers,
                    &user,
                    "network_interface",
                    &iface,
                    &msg,
                    error_response(err),
                )
                .await;
            }
        }
    }

    let iface_arg = iface.clone();
    let mode_arg = mode.clone();
    let addr_arg = body.address.trim().to_string();
    let gw_arg = body.gateway.trim().to_string();
    let mtu_opt = body.mtu;

    match state
        .run_system_blocking(move || {
            let mut args: Vec<String> = vec!["apply-interface".to_string(), iface_arg, mode_arg];
            if !addr_arg.is_empty() {
                args.push("--address".to_string());
                args.push(addr_arg);
            }
            if !gw_arg.is_empty() {
                args.push("--gateway".to_string());
                args.push(gw_arg);
            }
            if let Some(m) = mtu_opt {
                args.push("--mtu".to_string());
                args.push(m.to_string());
            }
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            run_nas_helper("network-manage", &arg_refs, None, 120)
        })
        .await
    {
        Ok(Ok(raw)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_interface",
                &iface,
                "SUCCESS",
                &mode,
            )
            .await;
            let pending: serde_json::Value =
                serde_json::from_str::<PendingNetworkChange>(raw.trim())
                    .ok()
                    .and_then(|p| serde_json::to_value(p).ok())
                    .unwrap_or_else(|| serde_json::json!({ "iface": iface }));
            Json(ApiResponse::ok(
                pending,
                "Configuración aplicada temporalmente. Confirma conectividad antes de 90 segundos para consolidarla.",
            ))
            .into_response()
        }
        Ok(Err(err)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_interface",
                &iface,
                "FAILED",
                &err,
            )
            .await;
            let nas_err = if err.contains("protegida") {
                NasError::Denied(err)
            } else {
                NasError::Invalid(err)
            };
            error_response(nas_err)
        }
        Err(_) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_interface",
                &iface,
                "FAILED",
                "interrumpido",
            )
            .await;
            server_error("aplicación de red interrumpida")
        }
    }
}

/// Confirma la conectividad tras un cambio de interfaz y cancela la reversión automática.
pub async fn network_confirm_interface(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
) -> Response {
    let user = admin.user().username().to_string();
    match state
        .run_system_blocking(|| run_nas_helper("network-manage", &["confirm-pending"], None, 20))
        .await
    {
        Ok(Ok(msg)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_confirm",
                "pending",
                "SUCCESS",
                "",
            )
            .await;
            Json(ApiResponse::ok(
                serde_json::json!({ "confirmed": true }),
                msg.trim(),
            ))
            .into_response()
        }
        Ok(Err(err)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_confirm",
                "pending",
                "FAILED",
                &err,
            )
            .await;
            bad_request(&err)
        }
        Err(_) => {
            fail_audited(
                &state,
                &headers,
                &user,
                "network_confirm",
                "pending",
                "interrumpido",
                server_error("confirmación de red interrumpida"),
            )
            .await
        }
    }
}

/// Revierte manualmente el cambio de red pendiente al respaldo anterior.
pub async fn network_rollback_interface(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
) -> Response {
    let user = admin.user().username().to_string();
    match state
        .run_system_blocking(|| run_nas_helper("network-manage", &["rollback-pending"], None, 40))
        .await
    {
        Ok(Ok(msg)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_rollback",
                "pending",
                "SUCCESS",
                "",
            )
            .await;
            Json(ApiResponse::ok(
                serde_json::json!({ "rolled_back": true }),
                msg.trim(),
            ))
            .into_response()
        }
        Ok(Err(err)) => {
            audit_ip(
                &state,
                &headers,
                &user,
                "network_rollback",
                "pending",
                "FAILED",
                &err,
            )
            .await;
            bad_request(&err)
        }
        Err(_) => {
            fail_audited(
                &state,
                &headers,
                &user,
                "network_rollback",
                "pending",
                "interrumpido",
                server_error("reversión de red interrumpida"),
            )
            .await
        }
    }
}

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
    if is_rate_limited_db(&state, format!("net_fw_add:{ip}:{user}"), 60, 12).await {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_firewall_allow",
            &target_label,
            "rate_limit",
            rate_limited_response(60, "Demasiadas modificaciones de cortafuegos seguidas."),
        )
        .await;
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
    if is_rate_limited_db(&state, format!("net_fw_del:{ip}:{user}"), 60, 12).await {
        return fail_audited(
            &state,
            &headers,
            &user,
            "network_firewall_delete",
            &target_label,
            "rate_limit",
            rate_limited_response(60, "Demasiadas modificaciones de cortafuegos seguidas."),
        )
        .await;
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
