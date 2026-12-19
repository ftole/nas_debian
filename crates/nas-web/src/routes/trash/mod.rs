//! Rutas de papelera estándar y operaciones privilegiadas con credenciales del SO.

mod privileged;
mod standard;

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::Router;
use serde::Deserialize;

use crate::routes::common::deserialize_string_or_int;

const PRIV_DEL_MAX_FAILURES: usize = 5;
const PRIV_DEL_WINDOW: Duration = Duration::from_secs(300);
const PRIV_DEL_MAX_KEYS: usize = 1024;

fn priv_del_failures() -> &'static Mutex<HashMap<String, Vec<Instant>>> {
    static STORE: OnceLock<Mutex<HashMap<String, Vec<Instant>>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn priv_del_prune(map: &mut HashMap<String, Vec<Instant>>, now: Instant) {
    map.retain(|_, list| {
        list.retain(|&t| now.duration_since(t) < PRIV_DEL_WINDOW);
        !list.is_empty()
    });
}

pub(super) fn priv_del_retry_after(key: &str, now: Instant) -> Option<u64> {
    let mut guard = priv_del_failures().lock().ok()?;
    priv_del_prune(&mut guard, now);
    let list = guard.get(key)?;
    if list.len() >= PRIV_DEL_MAX_FAILURES {
        let oldest = list.first().copied().unwrap_or(now);
        let rem = PRIV_DEL_WINDOW
            .saturating_sub(now.duration_since(oldest))
            .as_secs()
            .max(1);
        Some(rem)
    } else {
        None
    }
}

fn priv_del_record_in(map: &mut HashMap<String, Vec<Instant>>, key: &str, now: Instant) {
    priv_del_prune(map, now);
    if !map.contains_key(key) && map.len() >= PRIV_DEL_MAX_KEYS {
        let oldest_key = map
            .iter()
            .min_by_key(|(_, list)| list.last().copied())
            .map(|(k, _)| k.clone());
        if let Some(k) = oldest_key {
            map.remove(&k);
        }
    }
    map.entry(key.to_string()).or_default().push(now);
}

pub(super) fn priv_del_record_failure(key: &str, now: Instant) {
    if let Ok(mut guard) = priv_del_failures().lock() {
        priv_del_record_in(&mut guard, key, now);
    }
}

pub(super) fn priv_del_clear(key: &str) {
    if let Ok(mut guard) = priv_del_failures().lock() {
        guard.remove(key);
    }
}

/// Cuerpo para borrado o envío a papelera con credenciales del SO (`root` o `sudo`).
#[derive(Debug, Deserialize)]
pub struct PrivilegedDeleteBody {
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub auth_user: String,
    #[serde(default)]
    pub auth_password: String,
    #[serde(default)]
    pub confirm: String,
}

/// Cuerpo para operaciones privilegiadas sobre la papelera (`.trash`).
#[derive(Debug, Deserialize)]
pub struct PrivilegedTrashBody {
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub action: String,
    #[serde(default, deserialize_with = "deserialize_string_or_int")]
    pub id: String,
    #[serde(default)]
    pub auth_user: String,
    #[serde(default)]
    pub auth_password: String,
    #[serde(default)]
    pub confirm: String,
}

/// Cuerpo para borrado (papelera o definitivo).
#[derive(Debug, Deserialize)]
pub struct DeleteBody {
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub permanent: bool,
}

#[derive(Debug, Deserialize, Default)]
pub struct TrashBody {
    #[serde(default, deserialize_with = "deserialize_string_or_int")]
    pub id: String,
    #[serde(default)]
    pub root: Option<String>,
}

pub use privileged::{files_delete_privileged, files_trash_privileged};
pub use standard::{
    files_delete, files_trash, trash_delete, trash_empty, trash_restore, trash_restore_all,
};

/// Router del dominio de papelera.
pub fn router() -> Router<crate::AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route("/api/files/trash", get(files_trash))
        .route("/api/files/trash/restore", post(trash_restore))
        .route("/api/files/trash/restore-all", post(trash_restore_all))
        .route("/api/files/trash/delete", post(trash_delete))
        .route("/api/files/trash/empty", post(trash_empty))
        .route("/api/files/trash/privileged", post(files_trash_privileged))
        .route("/api/files/delete", post(files_delete))
        .route(
            "/api/files/delete-privileged",
            post(files_delete_privileged),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_borrado_privilegiado_bloquea_tras_cinco_fallos() {
        let key = "127.0.0.1:admin_test_rl";
        priv_del_clear(key);
        let now = Instant::now();
        for _ in 0..5 {
            assert!(priv_del_retry_after(key, now).is_none());
            priv_del_record_failure(key, now);
        }
        assert!(priv_del_retry_after(key, now).is_some());
        priv_del_clear(key);
        assert!(priv_del_retry_after(key, now).is_none());
    }

    #[test]
    fn rate_limit_borrado_privilegiado_acota_numero_de_claves() {
        let now = Instant::now();
        let mut map = HashMap::new();
        for i in 0..(PRIV_DEL_MAX_KEYS + 50) {
            priv_del_record_in(&mut map, &format!("10.0.0.1:cap_test_{i}"), now);
        }
        assert!(
            map.len() <= PRIV_DEL_MAX_KEYS,
            "mapa sin acotar: {}",
            map.len()
        );
    }
}
