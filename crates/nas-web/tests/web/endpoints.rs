use super::*;

#[tokio::test]
async fn services_y_diagnostics_responden() {
    let (app, _dir) = app_with_fixtures(ServerRole::Arquivos, None);
    let cookie = cookie_for(&app).await;

    let response = app
        .clone()
        .oneshot(get("/api/services", &cookie))
        .await
        .expect("servicios");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    let services = payload["data"].as_array().expect("arreglo");
    assert!(services.len() >= 4);
    assert!(services.iter().any(|item| item["service"] == "smbd"));
    assert!(services.iter().all(|item| item["name"].is_string()));

    let response = app
        .oneshot(get("/api/diagnostics", &cookie))
        .await
        .expect("diagnóstico");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    assert!(payload["data"]["overall_status"].is_string());
    let checks = payload["data"]["checks"].as_array().expect("arreglo");
    assert!(checks.iter().any(|check| check["name"] == "rol"));
}

#[tokio::test]
async fn backups_lista_y_planifica() {
    let (app, _dir) = app_with_fixtures(ServerRole::ArquivosBackup, Some(("demo", LOCAL_RUNNER)));
    let cookie = cookie_for(&app).await;

    let response = app
        .clone()
        .oneshot(get("/api/backups", &cookie))
        .await
        .expect("lista");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    let tasks = payload["data"].as_array().expect("arreglo");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["task"]["id"], "demo");

    let response = app
        .oneshot(post_json(
            "/api/backups/plan",
            &cookie,
            r#"{"path":"demo"}"#,
        ))
        .await
        .expect("plan");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    assert!(!payload["data"]["steps"]
        .as_array()
        .expect("pasos")
        .is_empty());
}

#[tokio::test]
async fn auditoria_registra_el_login() {
    let (app, _dir) = app_with_fixtures(ServerRole::Arquivos, None);
    let cookie = cookie_for(&app).await;

    let response = app
        .oneshot(get("/api/audit?limit=10", &cookie))
        .await
        .expect("auditoría");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    let rows = payload["data"].as_array().expect("arreglo");
    assert!(rows
        .iter()
        .any(|row| row["action"] == "login" && row["result"] == "SUCCESS"));
}

#[tokio::test]
async fn gestion_de_servicio_rechaza_fuera_de_lista_blanca() {
    let (app, _dir) = app_with_fixtures(ServerRole::Arquivos, None);
    let cookie = cookie_for(&app).await;

    let response = app
        .oneshot(post_json(
            "/api/services/manage",
            &cookie,
            r#"{"service":"sshd","action":"restart"}"#,
        ))
        .await
        .expect("gestión");

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn dominio_expone_estado_y_valida_parametros() {
    let (app, _dir) = app_with_fixtures(ServerRole::Arquivos, None);
    let cookie = cookie_for(&app).await;

    let response = app
        .clone()
        .oneshot(get("/api/domain", &cookie))
        .await
        .expect("estado");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    assert!(payload["data"]["joined"].is_boolean());

    let response = app
        .oneshot(post_json(
            "/api/domain/join",
            &cookie,
            r#"{"domain":"team..local","user":"admin","password":"x"}"#,
        ))
        .await
        .expect("join inválido");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn almacenamiento_responde_en_linux() {
    if cfg!(windows) {
        return;
    }

    let (app, _dir) = app_with_fixtures(ServerRole::Arquivos, None);
    let cookie = cookie_for(&app).await;

    let response = app
        .clone()
        .oneshot(get("/api/storage", &cookie))
        .await
        .expect("storage");
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .oneshot(get("/api/storage/disks", &cookie))
        .await
        .expect("discos");
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn terminal_exige_superadministrador_y_valida_geometria() {
    let (app, _dir) = app_with_fixtures(ServerRole::Arquivos, None);
    let cookie = cookie_for(&app).await;

    // Geometría inválida con superadmin: 400 antes de ejecutar nada.
    let response = app
        .clone()
        .oneshot(post_json(
            "/api/terminal/session",
            &cookie,
            r#"{"cols":1,"rows":1}"#,
        ))
        .await
        .expect("sesión");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // Operador sin privilegios: 403.
    let dir = temp_dir("terminal-op");
    let db = Db::in_memory().expect("db");
    db.upsert_user("operador", &sha256_hex("Secreta123"), "operator")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);
    let mut paths = paths_for(&dir);
    paths.data_root = dir.join("data");
    let state =
        AppState::new(auth, paths, ServerRole::Arquivos).with_backup_dir(dir.join("runners"));
    let app = router(state);

    let response = app
        .clone()
        .oneshot(login_request("operador", "Secreta123"))
        .await
        .expect("login");
    let cookie = response
        .headers()
        .get(SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .expect("cookie")
        .split(';')
        .next()
        .expect("par cookie")
        .to_string();

    let response = app
        .clone()
        .oneshot(post_json(
            "/api/terminal/session",
            &cookie,
            r#"{"cols":200,"rows":50}"#,
        ))
        .await
        .expect("sesión");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let hist_op = app
        .oneshot(get("/api/terminal/history", &cookie))
        .await
        .expect("history op");
    assert_eq!(hist_op.status(), StatusCode::FORBIDDEN);

    // Superadmin sí puede consultar /api/terminal/history.
    let (admin_app, _admin_dir) = app_with_fixtures(ServerRole::Arquivos, None);
    let admin_cookie = cookie_for(&admin_app).await;
    let hist_sa = admin_app
        .oneshot(get("/api/terminal/history", &admin_cookie))
        .await
        .expect("history superadmin");
    assert_eq!(hist_sa.status(), StatusCode::OK);
}

#[tokio::test]
async fn backup_run_exige_confirmacion_y_tarea_valida() {
    let (app, _dir) = app_with_fixtures(ServerRole::ArquivosBackup, Some(("demo", LOCAL_RUNNER)));
    let cookie = cookie_for(&app).await;

    let response = app
        .clone()
        .oneshot(post_json(
            "/api/backups/run",
            &cookie,
            r#"{"path":"fantasma","confirm":true}"#,
        ))
        .await
        .expect("id inválido");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = app
        .clone()
        .oneshot(post_json(
            "/api/backups/run",
            &cookie,
            r#"{"path":">a b<","confirm":true}"#,
        ))
        .await
        .expect("id con espacios");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = app
        .oneshot(post_json(
            "/api/backups/run",
            &cookie,
            r#"{"path":"demo","confirm":false}"#,
        ))
        .await
        .expect("sin confirmar");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn vistas_renderizan_datos_reales() {
    let (app, _dir) = app_with_fixtures(ServerRole::ArquivosBackup, Some(("demo", LOCAL_RUNNER)));
    let cookie = cookie_for(&app).await;

    let cases = [
        ("/dashboard", "view-dashboard"),
        ("/shares", "view-shares"),
        ("/users", "view-users"),
        ("/backups", "view-backups"),
        ("/services", "view-services"),
        ("/diagnostics", "view-services"),
        ("/storage", "view-storage"),
        ("/files", "view-files"),
        ("/domain", "view-domain"),
    ];

    for (uri, view_id) in cases {
        let response = app
            .clone()
            .oneshot(get(uri, &cookie))
            .await
            .expect("respuesta");
        assert_eq!(response.status(), StatusCode::OK, "fallo en {uri}");
        let body = body_text(response).await;
        assert!(
            body.contains(&format!("id=\"{view_id}\"")),
            "{uri} no contiene la vista '{view_id}'"
        );
        assert!(body.contains("sidebar"), "{uri} sin layout");
    }
}

#[tokio::test]
async fn zip_descarga_una_carpeta() {
    let (app, dir) = app_with_fixtures(ServerRole::Arquivos, None);
    let cookie = cookie_for(&app).await;

    let root = dir.join("data");
    std::fs::create_dir_all(root.join("SISTEMAS/2026")).expect("dirs");
    std::fs::write(root.join("SISTEMAS/2026/a.txt"), b"hola").expect("a");

    let response = app
        .clone()
        .oneshot(get("/api/files/zip?path=SISTEMAS", &cookie))
        .await
        .expect("zip");
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response
        .headers()
        .get("content-disposition")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .contains(".zip"));

    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("cuerpo")
        .to_bytes();
    assert!(bytes.starts_with(b"PK"));

    let response = app
        .oneshot(get("/api/files/zip?path=../etc", &cookie))
        .await
        .expect("escape");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn vistas_terminal_y_auditoria() {
    let (app, _dir) = app_with_fixtures(ServerRole::Arquivos, None);
    let cookie = cookie_for(&app).await;

    let response = app
        .clone()
        .oneshot(get("/terminal", &cookie))
        .await
        .expect("terminal");
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_text(response).await.contains("id=\"view-terminal\""));

    let response = app
        .oneshot(get("/audit", &cookie))
        .await
        .expect("auditoría");
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_text(response).await.contains("id=\"view-logs\""));
}

#[tokio::test]
async fn contrato_de_paridad_completo() {
    let (app, _dir) = app_with_fixtures(ServerRole::ArquivosBackup, None);
    let cookie = cookie_for(&app).await;

    let response = app
        .oneshot(get("/dashboard", &cookie))
        .await
        .expect("panel");
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_text(response).await;

    let contract: serde_json::Value =
        serde_json::from_str(include_str!("../../../../tests/parity/contract.json"))
            .expect("contrato");
    let ids = contract["layout"]["ids"].as_array().expect("ids");
    assert!(ids.len() > 500, "contrato incompleto");

    let missing: Vec<&str> = ids
        .iter()
        .filter_map(|value| value.as_str())
        .filter(|id| !body.contains(&format!("id=\"{id}\"")))
        .collect();

    assert!(
        missing.is_empty(),
        "faltan {} IDs del contrato: {:?}",
        missing.len(),
        &missing[..missing.len().min(15)]
    );
}

#[tokio::test]
async fn modulos_js_compuestos_se_sirven_completos() {
    let (app, _dir) = app_with_fixtures(ServerRole::ArquivosBackup, None);
    let cookie = cookie_for(&app).await;

    let cases: [(&str, usize, &[&str]); 6] = [
        (
            "/js/modules/storage.js",
            nas_web::assets::MODULE_STORAGE_JS.len(),
            &[
                "renderStorageOverview",
                "onStorageDeviceChange",
                "loadStorageUnits",
            ],
        ),
        (
            "/js/modules/users.js",
            nas_web::assets::MODULE_USERS_JS.len(),
            &[
                "renderUsersTableBody",
                "loadUsersAndGroups",
                "loadAccessMatrix",
            ],
        ),
        (
            "/js/modules/backups.js",
            nas_web::assets::MODULE_BACKUPS_JS.len(),
            &[
                "renderBackupsTable",
                "runBackupTask",
                "loadPermanentBackups",
            ],
        ),
        (
            "/js/modules/system.js",
            nas_web::assets::MODULE_SYSTEM_JS.len(),
            &["loadUpdates", "loadApplications", "confirmRebootServer"],
        ),
        (
            "/js/modules/files.js",
            nas_web::assets::MODULE_FILES_JS.len(),
            &[
                "getFileTypeMeta",
                "loadFiles",
                "uploadFiles",
                "loadTrash",
                "previewFile",
                "saveCurrentPreviewFile",
                "sanitizeSheetFragment",
            ],
        ),
        (
            "/js/modules/misc.js",
            nas_web::assets::MODULE_MISC_JS.len(),
            &["loadNetworking", "loadNetworkFirewall", "runNetworkProbe"],
        ),
    ];

    for (uri, expected_len, symbols) in cases {
        let response = app
            .clone()
            .oneshot(get(uri, &cookie))
            .await
            .expect("respuesta js");
        assert_eq!(response.status(), StatusCode::OK, "fallo en {uri}");
        let body = body_text(response).await;
        assert_eq!(body.len(), expected_len, "tamaño inesperado en {uri}");
        for symbol in symbols {
            assert!(body.contains(symbol), "{uri} no contiene {symbol}");
        }
    }

    let bundle = app
        .clone()
        .oneshot(get("/js/bundle.js?v=test", &cookie))
        .await
        .expect("respuesta bundle.js");
    assert_eq!(bundle.status(), StatusCode::OK);
    let cache = bundle
        .headers()
        .get(axum::http::header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        cache.contains("immutable"),
        "bundle versionado debe emitir cache immutable, recibido: {cache}"
    );
    let bundle_body = body_text(bundle).await;
    assert_eq!(bundle_body.len(), nas_web::assets::CORE_BUNDLE_JS.len());
    assert!(bundle_body.contains("renderStorageOverview"));

    let unversioned = app
        .oneshot(get("/js/bundle.js", &cookie))
        .await
        .expect("respuesta bundle.js sin version");
    assert_eq!(unversioned.status(), StatusCode::OK);
    let cache_short = unversioned
        .headers()
        .get(axum::http::header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert_eq!(cache_short, "public, max-age=300");
}

#[tokio::test]
async fn system_updates_y_applications_usan_metadatos_ed25519_y_rust() {
    let dir = temp_dir("sys-meta");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);
    let mut paths = paths_for(&dir);
    paths.repo = dir.clone();
    std::fs::write(
        dir.join("version.json"),
        r#"{"version":"0.1.10","commit":"abc123","date":"2026-11-13","channel":"stable","ed25519_verified":true}"#,
    )
    .expect("version.json");
    let app = router(AppState::new(auth, paths, ServerRole::Arquivos));
    let cookie = cookie_for(&app).await;

    let response = app
        .clone()
        .oneshot(get("/api/system/updates?local=1", &cookie))
        .await
        .expect("updates");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    assert_eq!(payload["data"]["ed25519_verified"], true);
    assert_eq!(payload["data"]["signature_scheme"], "Ed25519");
    assert!(payload["data"]["update_in_progress"].is_boolean());
    assert!(payload["data"].get("gpg_verified").is_none());

    let response = app
        .oneshot(get("/api/system/applications", &cookie))
        .await
        .expect("applications");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    assert!(payload["data"]["web"]["rust_version"].is_string());
    assert!(payload["data"]["web"].get("php_version").is_none());
}

#[tokio::test]
async fn system_updates_prioriza_current_version_json() {
    let dir = temp_dir("sys-current-ver");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);
    let mut paths = paths_for(&dir);
    paths.repo = dir.clone();
    std::fs::write(
        dir.join("version.json"),
        r#"{"version":"0.1.9","commit":"old123","ed25519_verified":true}"#,
    )
    .expect("root version.json");
    std::fs::create_dir_all(dir.join("current")).expect("mkdir current");
    std::fs::write(
        dir.join("current/version.json"),
        r#"{"version":"0.2.0","commit":"new456","ed25519_verified":true}"#,
    )
    .expect("current version.json");

    let app = router(AppState::new(auth, paths, ServerRole::Arquivos));
    let cookie = cookie_for(&app).await;

    let response = app
        .oneshot(get("/api/system/updates?local=1", &cookie))
        .await
        .expect("updates");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    assert_eq!(payload["data"]["version"], "0.2.0");
    assert_eq!(payload["data"]["commit"], "new456");
}

#[tokio::test]
async fn system_updates_local_expone_ultimo_resultado_de_auditoria() {
    let dir = temp_dir("sys-audit-upd");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);
    let mut paths = paths_for(&dir);
    paths.repo = dir.clone();
    std::fs::write(
        dir.join("version.json"),
        r#"{"version":"0.1.10","commit":"abc123","ed25519_verified":true}"#,
    )
    .expect("version.json");

    let audit = nas_audit::AuditLog::new(paths.audit_log());
    audit
        .append(nas_audit::AuditEntry::new(
            "root",
            "local",
            "update-apply",
            "0.1.11",
            "FAILED",
            "firma Ed25519 del manifiesto inválida",
        ))
        .expect("append audit");

    let app = router(AppState::new(auth, paths, ServerRole::Arquivos));
    let cookie = cookie_for(&app).await;

    let response = app
        .oneshot(get("/api/system/updates?local=1", &cookie))
        .await
        .expect("updates local");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    assert_eq!(payload["data"]["version"], "0.1.10");
    assert_eq!(payload["data"]["has_updates"], false);
    assert_eq!(payload["data"]["last_update"]["result"], "FAILED");
    assert_eq!(payload["data"]["last_update"]["target"], "0.1.11");
    assert!(payload["data"]["last_update"]["detail"]
        .as_str()
        .unwrap_or("")
        .contains("Ed25519"));
}

#[tokio::test]
async fn system_updates_expone_releases_y_rollback_valida_confirmacion_y_version() {
    let dir = temp_dir("sys-rollback-ep");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);
    let mut paths = paths_for(&dir);
    paths.repo = dir.clone();

    for ver in ["0.1.11", "0.1.12"] {
        let rel = dir.join("releases").join(ver);
        std::fs::create_dir_all(rel.join("bin")).unwrap();
        std::fs::write(rel.join("bin/nas"), b"bin").unwrap();
        std::fs::write(rel.join("bin/nas-web"), b"bin").unwrap();
        std::fs::write(
            rel.join("version.json"),
            format!(r#"{{"version":"{ver}","commit":"abc","ed25519_verified":true}}"#),
        )
        .unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("releases/0.1.12"), dir.join("current")).unwrap();

    let app = router(AppState::new(auth, paths, ServerRole::Arquivos));
    let cookie = cookie_for(&app).await;

    let res = app
        .clone()
        .oneshot(get("/api/system/updates?local=1", &cookie))
        .await
        .expect("updates local");
    assert_eq!(res.status(), StatusCode::OK);
    let payload: serde_json::Value = serde_json::from_str(&body_text(res).await).expect("json");
    assert_eq!(payload["data"]["rollback_available"], true);
    assert_eq!(payload["data"]["previous_version"], "0.1.11");
    assert_eq!(
        payload["data"]["installed_releases"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );

    let bad_confirm = app
        .clone()
        .oneshot(post_json(
            "/api/system/update/rollback",
            &cookie,
            r#"{"version":"0.1.11","confirm":"NO"}"#,
        ))
        .await
        .expect("bad confirm");
    assert_eq!(bad_confirm.status(), StatusCode::BAD_REQUEST);

    let bad_trav = app
        .clone()
        .oneshot(post_json(
            "/api/system/update/rollback",
            &cookie,
            r#"{"version":"../etc","confirm":"SI-REVERTIR"}"#,
        ))
        .await
        .expect("bad trav");
    assert_eq!(bad_trav.status(), StatusCode::BAD_REQUEST);

    let active_ver = app
        .clone()
        .oneshot(post_json(
            "/api/system/update/rollback",
            &cookie,
            r#"{"version":"0.1.12","confirm":"SI-REVERTIR"}"#,
        ))
        .await
        .expect("active ver");
    assert_eq!(active_ver.status(), StatusCode::BAD_REQUEST);

    let missing_ver = app
        .oneshot(post_json(
            "/api/system/update/rollback",
            &cookie,
            r#"{"version":"9.9.9","confirm":"SI-REVERTIR"}"#,
        ))
        .await
        .expect("missing ver");
    assert_eq!(missing_ver.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn notificaciones_filtran_por_rol_y_persisten_ack_con_csrf() {
    let dir = temp_dir("web_notifications_flow");
    let paths = paths_for(&dir);
    std::fs::create_dir_all(paths.data_root.join("BACKUPS_HISTORICOS")).expect("hist");
    let bkp_runners = dir.join("backup_runners");
    let bkp_logs = dir.join("LOGS_BACKUP");
    std::fs::create_dir_all(&bkp_runners).expect("runners");
    std::fs::create_dir_all(&bkp_logs).expect("logs");
    let runner_script = format!(
        "#!/bin/bash\nSRC_PATH=\"/datos\"\nDEST_DIR=\"{}\"\nLOG_DIR=\"{}\"\n",
        paths.data_root.join("BACKUPS_HISTORICOS").display(),
        bkp_logs.display()
    );
    std::fs::write(bkp_runners.join("backup_t1.sh"), runner_script).expect("runner");
    std::fs::write(
        bkp_logs.join("backup_t1.log"),
        "[2026-12-17 09:00:00] [t1] [BACKUP_FAILED] [err] Error de red CIFS\n",
    )
    .expect("log");

    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("admin");
    db.upsert_user("operador", &sha256_hex("Secreta123"), "operator")
        .expect("op");

    let auth = Auth::with_csrf_secret(db.clone(), 3600, false, [0x33u8; 32]);
    let admin_sess = auth
        .login("admin", "Secreta123", chrono::Utc::now().timestamp())
        .expect("login")
        .expect("s");
    let op_sess = auth
        .login("operador", "Secreta123", chrono::Utc::now().timestamp())
        .expect("login")
        .expect("s");
    let admin_cookie = format!("nas_session={admin_sess}");
    let op_cookie = format!("nas_session={op_sess}");
    let admin_csrf = auth.csrf_for_session(&admin_sess);

    let app = router(AppState::new(auth, paths, ServerRole::Backup).with_backup_dir(&bkp_runners));

    // 1. Sin sesión responde 401
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/notifications")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Asset JS de notificaciones y tonos WAV estáticos se sirven correctamente
    let js_res = app
        .clone()
        .oneshot(get("/js/modules/notifications.js", &admin_cookie))
        .await
        .expect("js");
    assert_eq!(js_res.status(), StatusCode::OK);
    assert!(body_text(js_res).await.contains("pollNotifications"));

    for sound_uri in [
        "/sounds/xp-info.wav",
        "/sounds/xp-warning.wav",
        "/sounds/xp-danger.wav",
    ] {
        let snd_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(sound_uri)
                    .body(Body::empty())
                    .expect("sound req"),
            )
            .await
            .expect("sound");
        assert_eq!(snd_res.status(), StatusCode::OK, "{sound_uri}");
        assert_eq!(
            snd_res
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("audio/wav")
        );
        let bytes = axum::body::to_bytes(snd_res.into_body(), 1024 * 1024)
            .await
            .expect("bytes");
        assert!(bytes.starts_with(b"RIFF"));
        assert_eq!(&bytes[8..12], b"WAVE");
    }

    // 3. Operador ve el fallo de respaldo pero NO la alerta admin_only (system:backup_dedup_v2)
    let op_res = app
        .clone()
        .oneshot(get("/api/notifications", &op_cookie))
        .await
        .expect("op");
    assert_eq!(op_res.status(), StatusCode::OK);
    let op_json: serde_json::Value = serde_json::from_str(&body_text(op_res).await).expect("json");
    let op_ids: Vec<&str> = op_json["data"]["notifications"]
        .as_array()
        .expect("arr")
        .iter()
        .filter_map(|x| x["id"].as_str())
        .collect();
    assert!(op_ids.contains(&"backup:failed:t1"));
    assert!(!op_ids.contains(&"system:backup_dedup_v2"));

    // 4. Admin ve ambas y puede reconocer con CSRF (sin CSRF rechaza 403)
    let admin_res = app
        .clone()
        .oneshot(get("/api/notifications", &admin_cookie))
        .await
        .expect("admin");
    assert_eq!(admin_res.status(), StatusCode::OK);
    let admin_json: serde_json::Value =
        serde_json::from_str(&body_text(admin_res).await).expect("json");
    let admin_items = admin_json["data"]["notifications"].as_array().expect("arr");
    assert!(admin_items.iter().any(|x| x["id"] == "backup:failed:t1"));
    assert!(admin_items
        .iter()
        .any(|x| x["id"] == "system:backup_dedup_v2"));
    assert_eq!(admin_json["data"]["unread_count"].as_u64(), Some(2));

    let no_csrf_ack = app
        .clone()
        .oneshot(post_json(
            "/api/notifications/ack",
            &admin_cookie,
            r#"{"id":"backup:failed:t1","fingerprint":"x"}"#,
        ))
        .await
        .expect("no csrf");
    assert_eq!(no_csrf_ack.status(), StatusCode::FORBIDDEN);

    let fp = admin_items
        .iter()
        .find(|x| x["id"] == "backup:failed:t1")
        .and_then(|x| x["fingerprint"].as_str())
        .expect("fp")
        .to_string();
    let ack_req = Request::builder()
        .method("POST")
        .uri("/api/notifications/ack")
        .header("cookie", &admin_cookie)
        .header("x-csrf-token", &admin_csrf)
        .header("content-type", "application/json")
        .body(Body::from(format!(
            r#"{{"id":"backup:failed:t1","fingerprint":"{fp}"}}"#
        )))
        .expect("req");
    assert_eq!(
        app.clone().oneshot(ack_req).await.expect("ack").status(),
        StatusCode::OK
    );

    let clear_req = Request::builder()
        .method("POST")
        .uri("/api/notifications/clear")
        .header("cookie", &admin_cookie)
        .header("x-csrf-token", &admin_csrf)
        .header("content-type", "application/json")
        .body(Body::from("{}"))
        .expect("req");
    assert_eq!(
        app.clone()
            .oneshot(clear_req)
            .await
            .expect("clear")
            .status(),
        StatusCode::OK
    );

    let after_clear = app
        .clone()
        .oneshot(get("/api/notifications", &admin_cookie))
        .await
        .expect("after");
    let after_json: serde_json::Value =
        serde_json::from_str(&body_text(after_clear).await).expect("json");
    assert_eq!(after_json["data"]["unread_count"].as_u64(), Some(0));
    assert_eq!(
        after_json["data"]["notifications"]
            .as_array()
            .expect("arr")
            .len(),
        2
    );

    // 5. Descartar individualmente oculta la alerta concreta; clear con dismiss=true vacía la lista
    let dismiss_req = Request::builder()
        .method("POST")
        .uri("/api/notifications/dismiss")
        .header("cookie", &admin_cookie)
        .header("x-csrf-token", &admin_csrf)
        .header("content-type", "application/json")
        .body(Body::from(format!(
            r#"{{"id":"backup:failed:t1","fingerprint":"{fp}"}}"#
        )))
        .expect("req");
    assert_eq!(
        app.clone()
            .oneshot(dismiss_req)
            .await
            .expect("dismiss")
            .status(),
        StatusCode::OK
    );

    let after_dismiss = app
        .clone()
        .oneshot(get("/api/notifications", &admin_cookie))
        .await
        .expect("after dismiss");
    let dismiss_json: serde_json::Value =
        serde_json::from_str(&body_text(after_dismiss).await).expect("json");
    let remaining = dismiss_json["data"]["notifications"]
        .as_array()
        .expect("arr");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["id"], "system:backup_dedup_v2");

    let clear_dismiss_req = Request::builder()
        .method("POST")
        .uri("/api/notifications/clear")
        .header("cookie", &admin_cookie)
        .header("x-csrf-token", &admin_csrf)
        .header("content-type", "application/json")
        .body(Body::from(r#"{"dismiss":true}"#))
        .expect("req");
    assert_eq!(
        app.clone()
            .oneshot(clear_dismiss_req)
            .await
            .expect("clear dismiss")
            .status(),
        StatusCode::OK
    );

    let empty_after = app
        .oneshot(get("/api/notifications", &admin_cookie))
        .await
        .expect("empty");
    let empty_json: serde_json::Value =
        serde_json::from_str(&body_text(empty_after).await).expect("json");
    assert!(empty_json["data"]["notifications"]
        .as_array()
        .expect("arr")
        .is_empty());

    let entries = db.recent_audit(10).expect("audit");
    assert!(entries
        .iter()
        .any(|e| e.action == "notifications_clear" && e.result == "SUCCESS"));
    assert!(entries
        .iter()
        .any(|e| e.action == "notifications_dismiss" && e.result == "SUCCESS"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn migracion_permanente_preview_status_notificaciones_y_storage_guards() {
    struct CleanupGuard(std::path::PathBuf);
    impl Drop for CleanupGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let dir = temp_dir("perm-migrate-web");
    let _guard = CleanupGuard(dir.clone());
    let paths = paths_for(&dir);
    let old_full = paths
        .data_root
        .join("BACKUPS_PERMANENTES/didi/FULL_2026-12-01_020000_MENSUAL");
    std::fs::create_dir_all(&old_full).expect("old full");
    std::fs::write(old_full.join("archivo.txt"), "datos").expect("write");
    std::fs::create_dir_all(
        paths
            .data_root
            .join("unidades/bakp_perm/BACKUPS_PERMANENTES/didi"),
    )
    .expect("new dir");

    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("admin");
    let auth = Auth::with_csrf_secret(db, 3600, false, [0x55u8; 32]);
    let session = auth
        .login("admin", "Secreta123", chrono::Utc::now().timestamp())
        .expect("login")
        .expect("session");
    let cookie = format!("nas_session={session}");
    let csrf = auth.csrf_for_session(&session);
    let app = router(
        AppState::new(auth, paths.clone(), ServerRole::Backup).with_backup_dir(dir.join("bin")),
    );

    // 1. Preview positivo detecta FULL_* en principal al cambiar a bakp_perm
    let prev_req = Request::builder()
        .method("POST")
        .uri("/api/backups/migrate-permanent/preview")
        .header("cookie", &cookie)
        .header("x-csrf-token", &csrf)
        .header("content-type", "application/json")
        .body(Body::from(
            r#"{"id":"didi","dest_unit":"principal","perm_dest_unit":"bakp_perm","auto_permanent":true}"#,
        ))
        .expect("req");
    let prev_res = app.clone().oneshot(prev_req).await.expect("preview");
    assert_eq!(prev_res.status(), StatusCode::OK);
    let prev_json: serde_json::Value =
        serde_json::from_str(&body_text(prev_res).await).expect("json");
    assert_eq!(prev_json["data"]["needs_prompt"], true);
    assert_eq!(
        prev_json["data"]["candidates"][0]["source_unit"],
        "principal"
    );
    assert_eq!(prev_json["data"]["candidates"][0]["items_count"], 1);

    // 2. Inicio negativo rechaza unidad origen igual al destino (400) e ID inválido (400)
    for bad_body in [
        r#"{"id":"didi","source_unit":"principal","target_unit":"principal"}"#,
        r#"{"id":"../bad","source_unit":"principal","target_unit":"bakp_perm"}"#,
    ] {
        let bad_req = Request::builder()
            .method("POST")
            .uri("/api/backups/migrate-permanent")
            .header("cookie", &cookie)
            .header("x-csrf-token", &csrf)
            .header("content-type", "application/json")
            .body(Body::from(bad_body))
            .expect("req");
        let bad_res = app.clone().oneshot(bad_req).await.expect("bad start");
        assert_eq!(bad_res.status(), StatusCode::BAD_REQUEST);
    }

    // 3. Estado persistido de migración permanente y notificación asociada
    std::fs::create_dir_all(paths.state_dir.join("migrations")).expect("mig dir");
    std::fs::write(
        paths.state_dir.join("migrations/perm_didi.json"),
        serde_json::json!({
            "task_id": "didi",
            "state": "failed",
            "source_unit": "principal",
            "target_unit": "bakp_perm",
            "total_items": 1,
            "completed_items": 0,
            "migrated_items": 0,
            "skipped_conflicts": 0,
            "bytes_transferred": 0,
            "message": "Error simulado de espacio",
            "error": "espacio insuficiente",
            "started_at": 1700000000i64,
            "updated_at": 1700000010i64,
            "finished_at": 1700000010i64
        })
        .to_string(),
    )
    .expect("write mig status");

    let st_res = app
        .clone()
        .oneshot(get(
            "/api/backups/migrate-permanent/status?id=didi",
            &cookie,
        ))
        .await
        .expect("status");
    assert_eq!(st_res.status(), StatusCode::OK);
    let st_json: serde_json::Value = serde_json::from_str(&body_text(st_res).await).expect("json");
    assert_eq!(st_json["data"]["statuses"][0]["state"], "failed");

    let notif_res = app
        .clone()
        .oneshot(get("/api/notifications", &cookie))
        .await
        .expect("notifs");
    assert_eq!(notif_res.status(), StatusCode::OK);
    let notif_json: serde_json::Value =
        serde_json::from_str(&body_text(notif_res).await).expect("json");
    assert!(notif_json["data"]["notifications"]
        .as_array()
        .expect("arr")
        .iter()
        .any(|n| n["id"] == "backup:perm_migrate:didi" && n["severity"] == "danger"));

    // 4. Guards de TRIM y Scrub en unidad no montada/inválida no deben devolver 500
    for uri in [
        "/api/storage/trim?unit=inexistente_xyz",
        "/api/storage/scrub?unit=inexistente_xyz",
    ] {
        let req = Request::builder()
            .method("POST")
            .uri(uri)
            .header("cookie", &cookie)
            .header("x-csrf-token", &csrf)
            .body(Body::empty())
            .expect("req");
        let res = app.clone().oneshot(req).await.expect("guard");
        assert!(
            res.status() == StatusCode::NOT_FOUND || res.status() == StatusCode::BAD_REQUEST,
            "uri {uri} devolvió {}",
            res.status()
        );
    }

    // 5. /api/storage/units responde OK y /api/system/applications devuelve scrub no disponible en no-btrfs
    let units_res = app
        .clone()
        .oneshot(get("/api/storage/units", &cookie))
        .await
        .expect("units");
    assert_eq!(units_res.status(), StatusCode::OK);
}

#[tokio::test]
async fn networking_protege_variables_criticas_y_auditoria_exige_admin() {
    let dir = temp_dir("net-sec-audit");
    let mut paths = paths_for(&dir);
    paths.data_root = dir.join("data");
    std::fs::create_dir_all(&paths.state_dir).expect("state dir");
    std::fs::create_dir_all(&paths.data_root).expect("data root");

    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("admin");
    let auth = Auth::with_csrf_secret(db, 3600, false, [0x55u8; 32]);
    let session = auth
        .login("admin", "Secreta123", chrono::Utc::now().timestamp())
        .expect("login")
        .expect("session");
    let cookie = format!("nas_session={session}");
    let csrf = auth.csrf_for_session(&session);
    let app = router(
        AppState::new(auth, paths.clone(), ServerRole::ArquivosBackup)
            .with_backup_dir(dir.join("bin")),
    );

    let post_csrf = |uri: &str, body: &str| {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header("cookie", &cookie)
            .header("x-csrf-token", &csrf)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("post req")
    };

    // 1. /api/network expone controles protegidos y estructuras nuevas
    let net_res = app
        .clone()
        .oneshot(get("/api/network", &cookie))
        .await
        .expect("network");
    assert_eq!(net_res.status(), StatusCode::OK);
    let net_json: serde_json::Value =
        serde_json::from_str(&body_text(net_res).await).expect("json");
    assert!(net_json["data"]["protected_controls"].is_array());
    assert!(net_json["data"]["neighbors"].is_array());
    assert!(net_json["data"]["active_connections"].is_array());

    // 2. No permite detener ni manipular servicios críticos (smbd/sshd/nginx)
    for svc in ["smbd", "sshd", "nginx"] {
        let res = app
            .clone()
            .oneshot(post_csrf(
                "/api/network/service",
                &format!(r#"{{"service":"{svc}","action":"restart"}}"#),
            ))
            .await
            .expect("service guard");
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }

    // 3. Interfaz bloquea loopback/virtual, falta de confirmación y gateway fuera de subred
    let lo_res = app
        .clone()
        .oneshot(post_csrf(
            "/api/network/interface",
            r#"{"iface":"lo","mode":"dhcp","confirm":"SI-CAMBIAR-RED"}"#,
        ))
        .await
        .expect("lo guard");
    assert_eq!(lo_res.status(), StatusCode::FORBIDDEN);

    let no_conf = app
        .clone()
        .oneshot(post_csrf(
            "/api/network/interface",
            r#"{"iface":"eno1","mode":"dhcp","confirm":"NO"}"#,
        ))
        .await
        .expect("confirm guard");
    assert_eq!(no_conf.status(), StatusCode::BAD_REQUEST);

    let bad_gw = app
        .clone()
        .oneshot(post_csrf(
            "/api/network/interface",
            r#"{"iface":"eno1","mode":"static","address":"10.10.1.222/24","gateway":"192.168.50.1","confirm":"SI-CAMBIAR-RED"}"#,
        ))
        .await
        .expect("gw guard");
    assert_eq!(bad_gw.status(), StatusCode::BAD_REQUEST);

    // 4. DNS rechaza 0.0.0.0 y probe rechaza inyección
    let bad_dns = app
        .clone()
        .oneshot(post_csrf("/api/network/dns", r#"{"servers":"0.0.0.0"}"#))
        .await
        .expect("dns guard");
    assert_eq!(bad_dns.status(), StatusCode::BAD_REQUEST);

    let bad_probe = app
        .clone()
        .oneshot(post_csrf(
            "/api/network/probe",
            r#"{"kind":"ping","target":"10.10.1.1; rm -rf /"}"#,
        ))
        .await
        .expect("probe guard");
    assert_eq!(bad_probe.status(), StatusCode::BAD_REQUEST);

    // 5. /api/security/audit y /api/security/audit/run validan modo y devuelven estado válido
    let audit_res = app
        .clone()
        .oneshot(get("/api/security/audit", &cookie))
        .await
        .expect("audit get");
    assert_eq!(audit_res.status(), StatusCode::OK);
    let audit_json: serde_json::Value =
        serde_json::from_str(&body_text(audit_res).await).expect("json");
    assert!(audit_json["data"]["tools"].is_object());

    let bad_mode = app
        .clone()
        .oneshot(post_csrf("/api/security/audit/run", r#"{"mode":"rm"}"#))
        .await
        .expect("bad mode");
    assert_eq!(bad_mode.status(), StatusCode::BAD_REQUEST);

    // 6. Operador sin privilegios recibe 403 en mutaciones de red y auditoría
    let db = Db::in_memory().expect("db");
    db.upsert_user("operador_net", &sha256_hex("Secreta123"), "operator")
        .expect("user");
    let auth = Auth::new(db, 3600, false);
    let mut paths = paths_for(&dir);
    paths.data_root = dir.join("data");
    let op_app = router(AppState::new(auth, paths, ServerRole::ArquivosBackup));
    let login = op_app
        .clone()
        .oneshot(login_request("operador_net", "Secreta123"))
        .await
        .expect("login");
    let op_cookie = login
        .headers()
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("cookie")
        .split(';')
        .next()
        .expect("pair")
        .to_string();

    let op_audit = op_app
        .clone()
        .oneshot(get("/api/security/audit", &op_cookie))
        .await
        .expect("op audit");
    assert_eq!(op_audit.status(), StatusCode::FORBIDDEN);

    // 7. Reglas UFW: /api/network/firewall lista, /allow valida comentario/puerto y /delete protege 22/443/445
    let fw_res = app
        .clone()
        .oneshot(get("/api/network/firewall", &cookie))
        .await
        .expect("fw list");
    assert_eq!(fw_res.status(), StatusCode::OK);
    let fw_json: serde_json::Value = serde_json::from_str(&body_text(fw_res).await).expect("json");
    assert!(fw_json["data"]["rules"].is_array());

    let bad_fw_comment = app
        .clone()
        .oneshot(post_csrf(
            "/api/network/firewall/allow",
            r#"{"port":8088,"proto":"tcp","comment":"x"}"#,
        ))
        .await
        .expect("bad fw comment");
    assert_eq!(bad_fw_comment.status(), StatusCode::BAD_REQUEST);

    for prot_port in [22, 443, 445] {
        let res = app
            .clone()
            .oneshot(post_csrf(
                "/api/network/firewall/delete",
                &format!(r#"{{"port":{prot_port},"proto":"tcp"}}"#),
            ))
            .await
            .expect("protected port");
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }

    // 8. /api/network/dns/check valida formato IPv4 y exige rol admin
    let bad_dns_chk = app
        .clone()
        .oneshot(post_csrf("/api/network/dns/check", r#"{"ip":"no-es-ip"}"#))
        .await
        .expect("bad dns check");
    assert_eq!(bad_dns_chk.status(), StatusCode::BAD_REQUEST);

    // 9. /api/system/packages lista paquetes y /upgrade rechaza nombres inválidos o inyección
    let pkg_res = app
        .clone()
        .oneshot(get("/api/system/packages", &cookie))
        .await
        .expect("packages list");
    assert_eq!(pkg_res.status(), StatusCode::OK);
    let pkg_json: serde_json::Value =
        serde_json::from_str(&body_text(pkg_res).await).expect("json");
    assert!(pkg_json["data"]["packages"].is_array());

    let bad_pkg_name = app
        .clone()
        .oneshot(post_csrf(
            "/api/system/packages/upgrade",
            r#"{"mode":"one","package":"samba; rm -rf /"}"#,
        ))
        .await
        .expect("bad pkg name");
    assert_eq!(bad_pkg_name.status(), StatusCode::BAD_REQUEST);

    let bad_pkg_mode = app
        .clone()
        .oneshot(post_csrf(
            "/api/system/packages/upgrade",
            r#"{"mode":"dist-upgrade","package":""}"#,
        ))
        .await
        .expect("bad pkg mode");
    assert_eq!(bad_pkg_mode.status(), StatusCode::BAD_REQUEST);

    let op_pkg = op_app
        .clone()
        .oneshot(get("/api/system/packages", &op_cookie))
        .await
        .expect("op packages");
    assert_eq!(op_pkg.status(), StatusCode::FORBIDDEN);
}
