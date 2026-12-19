use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};

use super::common::{cookie_header, hostname, server_ip};
use crate::extractors::AuthenticatedUser;
use crate::views;
use crate::AppState;

/// Sonda de vida usada por systemd/nginx.
pub async fn healthz() -> &'static str {
    "ok"
}

pub async fn render_shell(
    state: &AppState,
    headers: &HeaderMap,
    user: &AuthenticatedUser,
    active: &str,
) -> Response {
    let is_admin = user.is_admin();
    let is_super = user.is_superadmin();
    let csrf = state.auth.csrf_for_cookies(cookie_header(headers));
    let samba_conf = state.paths.samba_conf.clone();
    let username = user.username().to_string();
    let role_label = if is_super {
        "Superadministrador"
    } else if is_admin {
        "Administrador"
    } else {
        "Operador Web"
    };
    let server_role = state.role.as_str();
    let active_owned = active.to_string();

    let html = state
        .run_system_blocking(move || {
            let workgroup = std::fs::read_to_string(&samba_conf)
                .ok()
                .and_then(|text| nas_core::config::parse_workgroup(&text))
                .unwrap_or_else(|| "N/D".to_string());
            let host = hostname();
            let ip = server_ip();
            let shell = views::Shell {
                active: &active_owned,
                user: &username,
                hostname: &host,
                workgroup: &workgroup,
                role_label,
                server_role,
                is_admin,
                is_super,
                ip: &ip,
            };
            views::shell(&shell, &csrf)
        })
        .await
        .unwrap_or_else(|_| "Error interno al renderizar el panel".to_string());

    Html(html).into_response()
}

fn asset_cache_header(raw_query: Option<&str>) -> &'static str {
    let has_version = raw_query.is_some_and(|q| {
        q.split('&')
            .any(|kv| kv.strip_prefix("v=").is_some_and(|v| !v.is_empty()))
    });
    if has_version {
        "public, max-age=86400, immutable"
    } else {
        "public, max-age=300"
    }
}

/// Hoja de estilos del panel.
pub async fn css(RawQuery(q): RawQuery) -> Response {
    (
        [
            (axum::http::header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (
                axum::http::header::CACHE_CONTROL,
                asset_cache_header(q.as_deref()),
            ),
        ],
        views::APP_CSS,
    )
        .into_response()
}

/// Hoja de estilos de la pantalla de acceso.
pub async fn login_css() -> Response {
    (
        [
            (axum::http::header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (axum::http::header::CACHE_CONTROL, "public, max-age=300"),
        ],
        views::LOGIN_CSS,
    )
        .into_response()
}

/// Favicon.
pub async fn favicon() -> Response {
    (
        [
            (axum::http::header::CONTENT_TYPE, "image/svg+xml"),
            (axum::http::header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        views::FAVICON,
    )
        .into_response()
}

/// Logotipo iintec (se sirve a color; la pantalla de acceso lo tiñe con CSS mask).
pub async fn logo_iintec() -> Response {
    (
        [
            (axum::http::header::CONTENT_TYPE, "image/svg+xml"),
            (axum::http::header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        views::LOGO_IINTEC,
    )
        .into_response()
}

/// Favicon binario ICO multi-resolución.
pub async fn favicon_ico() -> Response {
    (
        [
            (axum::http::header::CONTENT_TYPE, "image/x-icon"),
            (axum::http::header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        views::FAVICON_ICO,
    )
        .into_response()
}

/// Paquete JS unificado del panel.
pub async fn bundle_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::CORE_BUNDLE_JS, q.as_deref())
}

/// Comportamiento original del panel.
pub async fn app_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::APP_JS, q.as_deref())
}

/// Helpers compartidos (lib).
pub async fn lib_api_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::LIB_API_JS, q.as_deref())
}
pub async fn lib_modal_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::LIB_MODAL_JS, q.as_deref())
}
pub async fn lib_utils_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::LIB_UTILS_JS, q.as_deref())
}
pub async fn lib_toast_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::LIB_TOAST_JS, q.as_deref())
}

/// Módulos por dominio.
pub async fn module_storage_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_STORAGE_JS, q.as_deref())
}

/// Módulos por dominio: usuarios.
pub async fn module_users_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_USERS_JS, q.as_deref())
}

/// Visor de hojas de cálculo.
pub async fn vendor_xlsx(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::XLSX_JS, q.as_deref())
}

/// Compresión ZIP en el navegador.
pub async fn vendor_jszip(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::JSZIP_JS, q.as_deref())
}

/// Vista previa de documentos Word.
pub async fn vendor_docx(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::DOCX_JS, q.as_deref())
}

/// Motor unrar (glue JS) para el inspector de archivos comprimidos.
pub async fn vendor_unrar_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::UNRAR_JS, q.as_deref())
}

/// Binario WebAssembly del motor unrar.
pub async fn vendor_unrar_wasm(RawQuery(q): RawQuery) -> Response {
    (
        [
            (axum::http::header::CONTENT_TYPE, "application/wasm"),
            (
                axum::http::header::CACHE_CONTROL,
                asset_cache_header(q.as_deref()),
            ),
        ],
        crate::assets::UNRAR_WASM,
    )
        .into_response()
}

fn js_response_with_query(bytes: &'static [u8], raw_query: Option<&str>) -> Response {
    (
        [
            (
                axum::http::header::CONTENT_TYPE,
                "application/javascript; charset=utf-8",
            ),
            (
                axum::http::header::CACHE_CONTROL,
                asset_cache_header(raw_query),
            ),
        ],
        bytes,
    )
        .into_response()
}

macro_rules! page_handler {
    ($name:ident, $active:literal) => {
        pub async fn $name(
            State(state): State<AppState>,
            user: AuthenticatedUser,
            headers: HeaderMap,
        ) -> Response {
            render_shell(&state, &headers, &user, $active).await
        }
    };
}

macro_rules! admin_page_handler {
    ($name:ident, $active:literal) => {
        pub async fn $name(
            State(state): State<AppState>,
            user: AuthenticatedUser,
            headers: HeaderMap,
        ) -> Response {
            if !user.is_admin() {
                return (
                    StatusCode::FORBIDDEN,
                    "Acceso denegado: permisos de administrador requeridos",
                )
                    .into_response();
            }
            render_shell(&state, &headers, &user, $active).await
        }
    };
}

page_handler!(page_dashboard, "dashboard");
page_handler!(page_users, "users");
page_handler!(page_services, "services");
page_handler!(page_diagnostics, "diagnostics");
page_handler!(page_files, "files");
page_handler!(page_networking, "networking");
page_handler!(page_applications, "applications");
page_handler!(page_logs, "logs");

admin_page_handler!(page_storage, "storage");
admin_page_handler!(page_domain, "domain");
admin_page_handler!(page_updates, "updates");

/// Vista de recursos compartidos (oculta si el rol es exclusivamente `BACKUP`).
pub async fn page_shares(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    headers: HeaderMap,
) -> Response {
    if !state.role.has_shares() {
        return Redirect::to("/dashboard").into_response();
    }
    render_shell(&state, &headers, &user, "shares").await
}

/// Vista de respaldos (oculta si el rol es exclusivamente `ARCHIVOS`).
pub async fn page_backups(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    headers: HeaderMap,
) -> Response {
    if !state.role.has_backups() {
        return Redirect::to("/dashboard").into_response();
    }
    render_shell(&state, &headers, &user, "backups").await
}

/// Vista del terminal (solo superadministrador).
pub async fn page_terminal(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    headers: HeaderMap,
) -> Response {
    if !user.is_superadmin() {
        return (
            StatusCode::FORBIDDEN,
            "Acceso denegado: permisos de superadministrador requeridos",
        )
            .into_response();
    }
    render_shell(&state, &headers, &user, "terminal").await
}

/// Vista de auditoría (solo administradores).
pub async fn page_audit(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    headers: HeaderMap,
) -> Response {
    if !user.is_admin() {
        return (
            StatusCode::FORBIDDEN,
            "Acceso denegado: permisos de administrador requeridos",
        )
            .into_response();
    }
    render_shell(&state, &headers, &user, "logs").await
}

/// Módulos por dominio: backups.
pub async fn module_backups_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_BACKUPS_JS, q.as_deref())
}

/// Módulos por dominio: dashboard.
pub async fn module_dashboard_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_DASHBOARD_JS, q.as_deref())
}

/// Módulos por dominio: domain.
pub async fn module_domain_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_DOMAIN_JS, q.as_deref())
}

/// Módulos por dominio: files.
pub async fn module_files_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_FILES_JS, q.as_deref())
}

/// Módulos por dominio: logs.
pub async fn module_logs_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_LOGS_JS, q.as_deref())
}

/// Módulos por dominio: misc.
pub async fn module_misc_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_MISC_JS, q.as_deref())
}

/// Módulos por dominio: notifications.
pub async fn module_notifications_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_NOTIFICATIONS_JS, q.as_deref())
}

/// Módulos por dominio: services.
pub async fn module_services_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_SERVICES_JS, q.as_deref())
}

/// Módulos por dominio: shares.
pub async fn module_shares_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_SHARES_JS, q.as_deref())
}

/// Módulos por dominio: system.
pub async fn module_system_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_SYSTEM_JS, q.as_deref())
}

/// Módulos por dominio: terminal.
pub async fn module_terminal_js(RawQuery(q): RawQuery) -> Response {
    js_response_with_query(crate::assets::MODULE_TERMINAL_JS, q.as_deref())
}
