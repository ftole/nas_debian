mod mutations;

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::{
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Router,
};
use nas_core::NasError;
use serde::Deserialize;

use crate::{
    extractors::AuthenticatedUser,
    files::{FileRoot, TempFile},
    routes::common::{
        bad_request, error_response, forbidden, random_hex, safe_content_disposition, server_error,
        ApiResponse,
    },
    AppState,
};

struct PreparedZip {
    temp_file: TempFile,
    filename: String,
    size: u64,
    owner: String,
    created_at: Instant,
}

const PREPARED_ZIP_TTL: Duration = Duration::from_secs(600);
const PREPARED_ZIP_MAX_ENTRIES: usize = 8;

fn prepared_zips() -> &'static Mutex<HashMap<String, PreparedZip>> {
    static STORE: OnceLock<Mutex<HashMap<String, PreparedZip>>> = OnceLock::new();
    static CLEANER_STARTED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    if !CLEANER_STARTED.load(std::sync::atomic::Ordering::Relaxed) {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            if CLEANER_STARTED
                .compare_exchange(
                    false,
                    true,
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::Relaxed,
                )
                .is_ok()
            {
                handle.spawn(async {
                    let mut interval = tokio::time::interval(Duration::from_secs(120));
                    interval.tick().await;
                    loop {
                        interval.tick().await;
                        let expired: Vec<PreparedZip> =
                            if let Ok(mut guard) = prepared_zips().lock() {
                                let now = Instant::now();
                                let keys: Vec<String> = guard
                                    .iter()
                                    .filter(|(_, entry)| {
                                        now.duration_since(entry.created_at) >= PREPARED_ZIP_TTL
                                    })
                                    .map(|(k, _)| k.clone())
                                    .collect();
                                keys.into_iter().filter_map(|k| guard.remove(&k)).collect()
                            } else {
                                Vec::new()
                            };
                        if !expired.is_empty() {
                            let _ = tokio::task::spawn_blocking(move || drop(expired)).await;
                        }
                    }
                });
            }
        }
    }
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Libera elementos (p. ej. archivos temporales ZIP) fuera del reactor Tokio.
fn drop_off_reactor<T: Send + 'static>(items: T) {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            drop(handle.spawn_blocking(move || drop(items)));
        }
        Err(_) => drop(items),
    }
}

fn store_prepared_zip(owner: &str, temp_file: TempFile, filename: String, size: u64) -> String {
    let token = random_hex();
    let now = Instant::now();
    let mut dropped: Vec<PreparedZip> = Vec::new();
    if let Ok(mut guard) = prepared_zips().lock() {
        let expired_keys: Vec<String> = guard
            .iter()
            .filter(|(_, entry)| now.duration_since(entry.created_at) >= PREPARED_ZIP_TTL)
            .map(|(k, _)| k.clone())
            .collect();
        for k in expired_keys {
            if let Some(entry) = guard.remove(&k) {
                dropped.push(entry);
            }
        }
        while guard.len() >= PREPARED_ZIP_MAX_ENTRIES {
            let oldest_key = guard
                .iter()
                .min_by_key(|(_, entry)| entry.created_at)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest_key {
                if let Some(entry) = guard.remove(&k) {
                    dropped.push(entry);
                }
            } else {
                break;
            }
        }
        guard.insert(
            token.clone(),
            PreparedZip {
                temp_file,
                filename,
                size,
                owner: owner.to_string(),
                created_at: now,
            },
        );
    }
    drop_off_reactor(dropped);
    token
}

fn take_prepared_zip(token: &str, owner: &str) -> Option<PreparedZip> {
    let now = Instant::now();
    let (res, expired) = {
        let mut guard = prepared_zips().lock().ok()?;
        let expired_keys: Vec<String> = guard
            .iter()
            .filter(|(_, entry)| now.duration_since(entry.created_at) >= PREPARED_ZIP_TTL)
            .map(|(k, _)| k.clone())
            .collect();
        let mut expired = Vec::with_capacity(expired_keys.len());
        for k in expired_keys {
            if let Some(entry) = guard.remove(&k) {
                expired.push(entry);
            }
        }
        let matches_owner = guard.get(token).is_some_and(|entry| entry.owner == owner);
        let res = if matches_owner {
            guard.remove(token)
        } else {
            None
        };
        (res, expired)
    };
    drop_off_reactor(expired);
    res
}

async fn stream_zip_temp(temp_file: TempFile, file_size: u64, zip_filename: &str) -> Response {
    let tokio_file = match tokio::fs::File::open(temp_file.path()).await {
        Ok(f) => f,
        Err(e) => {
            let err = NasError::io(temp_file.path(), e);
            drop_off_reactor(temp_file);
            return error_response(err);
        }
    };

    let stream = crate::files::CleaningReaderStream::new(tokio_file, temp_file);
    let mut response = Response::new(axum::body::Body::from_stream(stream));
    let response_headers = response.headers_mut();
    response_headers.insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    response_headers.insert(
        axum::http::header::CONTENT_LENGTH,
        HeaderValue::from(file_size),
    );
    response_headers.insert(
        axum::http::header::CONTENT_DISPOSITION,
        safe_content_disposition("attachment", zip_filename),
    );
    response_headers.insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    response
}

pub use mutations::{files_create, files_mkdir, files_move, files_rename, files_upload};

/// Parámetro `?path=` del explorador.
#[derive(Debug, Deserialize)]
pub struct FilesQuery {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub root: Option<String>,
    /// Solicitud de preparación previa (informativo; el flujo ZIP pre-comprime).
    #[serde(default)]
    pub prepare: Option<String>,
    /// Token asociado a un ZIP ya comprimido en staging (descarga directa sin `res.blob()`).
    #[serde(default)]
    pub token: Option<String>,
    /// Término de búsqueda recursiva para `/api/files/search`.
    #[serde(default)]
    pub q: String,
}

/// Cuerpo con una única ruta o con nombre.
#[derive(Debug, Deserialize)]
pub struct PathBody {
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub name: Option<String>,
}

/// Cuerpo para renombrar o mover.
#[derive(Debug, Deserialize)]
pub struct RenameBody {
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub old_path: String,
    #[serde(default)]
    pub new_name: String,
    #[serde(default)]
    pub path: String,
}

#[derive(Debug, Deserialize, Default)]
pub struct CreateFileBody {
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub r#type: String,
}

#[derive(Debug, Deserialize, Default)]
pub struct MoveBody {
    #[serde(default, alias = "source")]
    pub from: String,
    #[serde(default, alias = "destination", alias = "target")]
    pub to: String,
    #[serde(default)]
    pub path: String,
    #[serde(default, alias = "destination_dir")]
    pub target_dir: String,
    #[serde(default)]
    pub root: Option<String>,
}

/// Límite máximo de subida por archivo en streaming (50 GB).
pub const MAX_UPLOAD_FILE_SIZE: u64 = 50 * 1024 * 1024 * 1024;

pub fn file_root_for(state: &AppState, root: Option<&str>) -> Result<FileRoot, Box<Response>> {
    let requested = root.unwrap_or("").trim();
    let base = if requested.is_empty() {
        if state.role.has_shares() {
            state.paths.data_root.clone()
        } else {
            state.paths.data_root.join("BACKUPS_HISTORICOS")
        }
    } else if requested == "nas" || requested == "principal" {
        if !state.role.has_shares() {
            return Err(Box::new(forbidden(
                "el rol BACKUP no expone carpetas compartidas; selecciona Backups o una unidad",
            )));
        }
        state.paths.data_root.clone()
    } else if requested == "backups" {
        if !state.role.has_backups() {
            return Err(Box::new(forbidden(
                "el rol ARCHIVOS no expone respaldos históricos",
            )));
        }
        state.paths.data_root.join("BACKUPS_HISTORICOS")
    } else if requested == "permanent" || requested == "backups_permanentes" {
        if !state.role.has_backups() {
            return Err(Box::new(forbidden(
                "el rol ARCHIVOS no expone respaldos permanentes",
            )));
        }
        state.paths.data_root.join("BACKUPS_PERMANENTES")
    } else {
        let unit_id = requested.strip_prefix("unidades/").unwrap_or(requested);
        if !nas_engine::storage_ops::valid_name(unit_id) {
            return Err(Box::new(bad_request("unidad de almacenamiento inválida")));
        }
        let unit = state.paths.data_root.join("unidades").join(unit_id);
        if !unit.is_dir() {
            return Err(Box::new(not_found_response(
                "la unidad solicitada no existe",
            )));
        }
        unit
    };
    FileRoot::new(base).map_err(|error| Box::new(server_error(&error.to_string())))
}

pub async fn file_root_for_async(
    state: &AppState,
    root: Option<&str>,
) -> Result<FileRoot, Box<Response>> {
    let state_clone = state.clone();
    let root = root.map(str::to_string);
    match state
        .run_system_blocking(move || file_root_for(&state_clone, root.as_deref()))
        .await
    {
        Ok(res) => res,
        Err(_) => Err(Box::new(server_error("resolución de raíz interrumpida"))),
    }
}

pub async fn stream_resolved_file(
    state: &AppState,
    root: FileRoot,
    path: String,
    headers: &HeaderMap,
    content_type: &str,
    disposition: &str,
    name: &str,
) -> Response {
    let (file_path, file_size) = match state
        .run_system_blocking(move || root.resolve_file(&path))
        .await
    {
        Ok(Ok(pair)) => pair,
        Ok(Err(error)) => return error_response(error),
        Err(_) => return server_error("resolución de archivo interrumpida"),
    };

    let mut file = match tokio::fs::File::open(&file_path).await {
        Ok(file) => file,
        Err(e) => return error_response(NasError::io(&file_path, e)),
    };

    let range_header = headers
        .get(axum::http::header::RANGE)
        .and_then(|v| v.to_str().ok());

    let byte_range = if let Some(raw_range) = range_header {
        match crate::files::parse_range(raw_range, file_size) {
            Ok(Some(range)) => Some(range),
            Ok(None) => None,
            Err(crate::files::RangeError::Malformed) => None,
            Err(crate::files::RangeError::Unsatisfiable) => {
                return Response::builder()
                    .status(axum::http::StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(
                        axum::http::header::CONTENT_RANGE,
                        format!("bytes */{file_size}"),
                    )
                    .header(axum::http::header::ACCEPT_RANGES, "bytes")
                    .body(axum::body::Body::empty())
                    .unwrap_or_else(|_| server_error("error al responder 416"));
            }
        }
    } else {
        None
    };

    let (status, content_length, content_range, body) = if let Some(range) = byte_range {
        use std::io::SeekFrom;
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
        if let Err(e) = file.seek(SeekFrom::Start(range.start)).await {
            return error_response(NasError::io(&file_path, e));
        }
        let length = range.length();
        let stream = crate::files::ReaderStream::new(file.take(length));
        (
            axum::http::StatusCode::PARTIAL_CONTENT,
            length,
            Some(range.content_range_header()),
            axum::body::Body::from_stream(stream),
        )
    } else {
        let stream = crate::files::ReaderStream::new(file);
        (
            axum::http::StatusCode::OK,
            file_size,
            None,
            axum::body::Body::from_stream(stream),
        )
    };

    let mut builder = Response::builder()
        .status(status)
        .header(axum::http::header::CONTENT_TYPE, content_type)
        .header(axum::http::header::CONTENT_LENGTH, content_length)
        .header(axum::http::header::ACCEPT_RANGES, "bytes")
        .header(
            axum::http::header::CONTENT_DISPOSITION,
            safe_content_disposition(disposition, name),
        )
        .header("content-security-policy", "default-src 'none'; sandbox")
        .header("x-content-type-options", "nosniff");

    if let Some(cr) = content_range {
        builder = builder.header(axum::http::header::CONTENT_RANGE, cr);
    }

    builder
        .body(body)
        .unwrap_or_else(|_| server_error("error al crear respuesta de archivo"))
}

pub fn not_found_response(message: &str) -> Response {
    (
        StatusCode::NOT_FOUND,
        axum::Json(ApiResponse::<serde_json::Value>::error(message)),
    )
        .into_response()
}

/// Lista el contenido de un directorio.
pub async fn files_list(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
    Query(query): Query<FilesQuery>,
) -> Response {
    let root = match file_root_for_async(&state, query.root.as_deref()).await {
        Ok(root) => root,
        Err(response) => return *response,
    };
    let path = query.path;

    match state
        .run_system_blocking(move || {
            let entries = root.list(&path)?;
            Ok::<_, nas_core::NasError>(crate::legacy::file_listing(&root, &path, &entries))
        })
        .await
    {
        Ok(Ok(payload)) => {
            axum::Json(ApiResponse::ok(payload, "Contenido del directorio")).into_response()
        }
        Ok(Err(error)) => error_response(error),
        Err(_) => server_error("listado interrumpido"),
    }
}

/// Descarga un archivo con cabeceras seguras mediante streaming asíncrono O(1).
pub async fn files_download(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    headers: HeaderMap,
    Query(query): Query<FilesQuery>,
) -> Response {
    // 1. Entrega en streaming directo de un ZIP previamente preparado por token.
    if let Some(token) = query
        .token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        if let Some(prepared) = take_prepared_zip(token, user.username()) {
            return stream_zip_temp(prepared.temp_file, prepared.size, &prepared.filename).await;
        }
        return not_found_response("el enlace temporal de descarga ZIP expiró o no es válido");
    }

    let root = match file_root_for_async(&state, query.root.as_deref()).await {
        Ok(root) => root,
        Err(response) => return *response,
    };
    let path = query.path.clone();
    let name = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "descarga.bin".to_string());

    // 2. Solicitud de preparación previa de ZIP (`prepare=1`): genera el ZIP en staging
    //    y devuelve un token JSON de un solo uso para descarga directa en streaming sin RAM.
    let is_folder_flow = query
        .prepare
        .as_deref()
        .map(|value| !value.is_empty() && value != "0")
        .unwrap_or(false);
    if is_folder_flow {
        let check_root = root.clone();
        let check_path = path.clone();
        let is_dir = state
            .run_system_blocking(move || {
                check_root
                    .resolve(&check_path)
                    .map(|resolved| resolved.is_dir())
                    .unwrap_or(false)
            })
            .await
            .unwrap_or(false);
        if is_dir {
            let zip_name = path
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|n| !n.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| "nas".to_string());
            let zip_filename = format!("{zip_name}.zip");
            let state_dir = state.paths.state_dir.clone();
            let data_root = state.paths.data_root.clone();
            let zip_path = path.clone();
            let zip_res = state
                .run_heavy_blocking(move || {
                    root.zip_temp_in(&zip_path, Some(&state_dir), Some(&data_root))
                })
                .await;
            let (temp_file, file_size) = match zip_res {
                Ok(Ok(pair)) => pair,
                Ok(Err(error)) => return error_response(error),
                Err(_) => return server_error("compresión interrumpida"),
            };
            let token =
                store_prepared_zip(user.username(), temp_file, zip_filename.clone(), file_size);
            return axum::Json(serde_json::json!({
                "success": true,
                "token": token,
                "filename": zip_filename,
                "size": file_size,
                "size_formatted": crate::legacy::human_bytes(file_size),
            }))
            .into_response();
        }
    }

    stream_resolved_file(
        &state,
        root,
        path,
        &headers,
        "application/octet-stream",
        "attachment",
        &name,
    )
    .await
}

/// Descarga una carpeta (o archivo) como ZIP en streaming asíncrono con archivo temporal seguro.
pub async fn files_zip(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
    Query(query): Query<FilesQuery>,
) -> Response {
    let root = match file_root_for_async(&state, query.root.as_deref()).await {
        Ok(root) => root,
        Err(response) => return *response,
    };

    let path = query.path;
    let name = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "nas".to_string());

    let state_dir = state.paths.state_dir.clone();
    let data_root = state.paths.data_root.clone();
    let zip_res = state
        .run_heavy_blocking(move || root.zip_temp_in(&path, Some(&state_dir), Some(&data_root)))
        .await;
    let (temp_file, file_size) = match zip_res {
        Ok(Ok(pair)) => pair,
        Ok(Err(error)) => return error_response(error),
        Err(_) => return server_error("compresión interrumpida"),
    };

    let zip_filename = format!("{name}.zip");
    stream_zip_temp(temp_file, file_size, &zip_filename).await
}

/// Listado del explorador con selección de unidad (`/api/files/list`).
pub async fn files_list_rooted(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
    Query(query): Query<FilesQuery>,
) -> Response {
    let root = match file_root_for_async(&state, query.root.as_deref()).await {
        Ok(root) => root,
        Err(response) => return *response,
    };
    let path = query.path;

    match state
        .run_system_blocking(move || {
            let entries = root.list(&path)?;
            Ok::<_, nas_core::NasError>(crate::legacy::file_listing(&root, &path, &entries))
        })
        .await
    {
        Ok(Ok(payload)) => {
            axum::Json(ApiResponse::ok(payload, "Contenido del directorio")).into_response()
        }
        Ok(Err(error)) => error_response(error),
        Err(_) => server_error("listado interrumpido"),
    }
}

/// Calcula en segundo plano el peso real en disco de las subcarpetas del directorio actual.
pub async fn files_dir_sizes(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
    Query(query): Query<FilesQuery>,
) -> Response {
    let root = match file_root_for_async(&state, query.root.as_deref()).await {
        Ok(root) => root,
        Err(response) => return *response,
    };
    let path = query.path;

    match state
        .run_heavy_blocking(move || {
            let dir = root.resolve_readable(&path)?;
            if !dir.is_dir() {
                return Err(NasError::NotFound(format!("no es un directorio: {path}")));
            }
            let base_rel = path.trim_matches('/').to_string();
            let mut subdirs = Vec::new();
            for item in std::fs::read_dir(&dir).map_err(|e| NasError::io(&dir, e))? {
                let Ok(item) = item else { continue };
                let name = item.file_name().to_string_lossy().to_string();
                if name == ".trash"
                    || name == ".nas_staging"
                    || name == ".tmp_zip"
                    || name == "LOGS_BACKUP"
                    || name.starts_with(".upload-")
                    || (name.starts_with("zip_") && name.ends_with(".tmp"))
                {
                    continue;
                }
                let item_path = item.path();
                let Ok(meta) = std::fs::symlink_metadata(&item_path) else {
                    continue;
                };
                if !meta.file_type().is_symlink() && meta.is_dir() {
                    let rel = if base_rel.is_empty() {
                        name
                    } else {
                        format!("{base_rel}/{name}")
                    };
                    subdirs.push((rel, item_path));
                }
            }
            subdirs.sort_by(|a, b| a.0.cmp(&b.0));

            let sizes = crate::files::compute_real_dir_sizes(&subdirs);
            let formatted: HashMap<String, serde_json::Value> = sizes
                .into_iter()
                .map(|(rel, bytes)| {
                    (
                        rel,
                        serde_json::json!({
                            "size_bytes": bytes,
                            "size_formatted": crate::legacy::human_bytes(bytes),
                        }),
                    )
                })
                .collect();
            Ok::<_, NasError>(serde_json::json!({ "sizes": formatted }))
        })
        .await
    {
        Ok(Ok(payload)) => {
            axum::Json(ApiResponse::ok(payload, "Tamaños reales de carpetas")).into_response()
        }
        Ok(Err(error)) => error_response(error),
        Err(_) => server_error("cálculo de tamaños interrumpido"),
    }
}

/// Busca archivos y carpetas de forma recursiva dentro de la raíz seleccionada.
pub async fn files_search(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
    Query(query): Query<FilesQuery>,
) -> Response {
    let q = query.q.trim().to_string();
    if q.is_empty() || q.len() > 128 || q.chars().any(char::is_control) {
        return bad_request("término de búsqueda inválido (1..128 caracteres)");
    }

    let root = match file_root_for_async(&state, query.root.as_deref()).await {
        Ok(root) => root,
        Err(response) => return *response,
    };
    let path = query.path;

    match state
        .run_system_blocking(move || {
            let (entries, truncated) =
                root.search(&path, &q, 200, 40_000, Duration::from_secs(4))?;
            let items: Vec<serde_json::Value> = entries
                .iter()
                .map(|entry| crate::legacy::file_item(&root, &path, entry))
                .collect();
            let total = items.len();
            Ok::<_, NasError>(serde_json::json!({
                "query": q,
                "current_path": path,
                "items": items,
                "total_items": total,
                "truncated": truncated,
            }))
        })
        .await
    {
        Ok(Ok(payload)) => {
            axum::Json(ApiResponse::ok(payload, "Resultados de búsqueda")).into_response()
        }
        Ok(Err(error)) => error_response(error),
        Err(_) => server_error("búsqueda de archivos interrumpida"),
    }
}

/// Router del dominio de archivos (parte 1).
pub fn router() -> Router<crate::AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route("/api/files", get(files_list))
        .route("/api/files/download", get(files_download))
        .route("/api/files/zip", get(files_zip))
        .route("/api/files/list", get(files_list_rooted))
        .route("/api/files/dir-sizes", get(files_dir_sizes))
        .route("/api/files/search", get(files_search))
        .route("/api/files/create", post(files_create))
        .route("/api/files/move", post(files_move))
        .route("/api/files/mkdir", post(files_mkdir))
        .route("/api/files/rename", post(files_rename))
}
