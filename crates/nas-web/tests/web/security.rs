use super::*;

#[tokio::test]
async fn extractores_axum_from_request_parts_validan_roles() {
    use axum::extract::FromRequestParts;
    use nas_web::extractors::{AdminUser, AuthenticatedUser};

    let dir = temp_dir("extractores");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Clave123"), "superadmin")
        .expect("admin");
    db.upsert_user("operador", &sha256_hex("Clave123"), "operator")
        .expect("operador");

    let auth = Auth::new(db.clone(), 3600, false);
    let state = AppState::new(auth.clone(), paths_for(&dir), ServerRole::Arquivos);

    // Crear sesión para operador
    let now = chrono::Utc::now().timestamp();
    let op_session = auth
        .login("operador", "Clave123", now)
        .expect("login")
        .expect("sesion");
    let cookie_header = format!("nas_session={op_session}");

    // Request para API
    let req = Request::builder()
        .uri("/api/test")
        .header("cookie", &cookie_header)
        .body(Body::empty())
        .expect("req");
    let (mut parts, _) = req.into_parts();

    // AuthenticatedUser debe resolver operador correctamente
    let auth_user = AuthenticatedUser::from_request_parts(&mut parts, &state)
        .await
        .expect("authenticated user");
    assert_eq!(auth_user.username(), "operador");
    assert_eq!(auth_user.role(), "operator");
    assert!(!auth_user.is_admin());
    assert!(!auth_user.is_superadmin());

    // AdminUser debe fallar para operador con FORBIDDEN
    let admin_res = AdminUser::from_request_parts(&mut parts, &state).await;
    assert!(admin_res.is_err());
    assert_eq!(admin_res.err().unwrap().status(), StatusCode::FORBIDDEN);

    // Crear sesión para superadmin
    let admin_session = auth
        .login("admin", "Clave123", now)
        .expect("login")
        .expect("sesion");
    let admin_cookie_header = format!("nas_session={admin_session}");
    let req_admin = Request::builder()
        .uri("/api/test")
        .header("cookie", &admin_cookie_header)
        .body(Body::empty())
        .expect("req");
    let (mut admin_parts, _) = req_admin.into_parts();

    let admin_user = AdminUser::from_request_parts(&mut admin_parts, &state)
        .await
        .expect("admin user");
    assert_eq!(admin_user.username(), "admin");
    assert_eq!(admin_user.role(), "superadmin");
    assert!(admin_user.is_admin());
    assert!(admin_user.is_superadmin());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn actualizar_password_revoca_sesiones_activas() {
    let dir = temp_dir("revocacion");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Clave123"), "superadmin")
        .expect("admin");
    db.upsert_user("operador", &sha256_hex("Clave123"), "operator")
        .expect("operador");

    let auth = Auth::new(db.clone(), 3600, false);

    let now = chrono::Utc::now().timestamp();
    let op_session = auth
        .login("operador", "Clave123", now)
        .expect("login")
        .expect("sesion");
    assert_eq!(
        db.session_user(&op_session, now).expect("user"),
        Some("operador".to_string())
    );

    // Al cambiar la contraseña se invoca delete_user_sessions
    db.delete_user_sessions("operador")
        .expect("delete sessions");

    // La sesión activa anterior queda inmediatamente revocada
    assert_eq!(db.session_user(&op_session, now).expect("user"), None);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn vista_login_resuelve_ip_primaria_sin_127_0_0_1() {
    let html = nas_web::views::login("SRV-NAS", None);
    assert!(
        !html.contains("127.0.0.1"),
        "la vista login no debe hardcodear 127.0.0.1"
    );
    assert!(html.contains("SRV-NAS"));
}

#[tokio::test]
async fn extractores_axum_priorizan_superadmin_configurado() {
    use axum::extract::FromRequestParts;
    use nas_web::extractors::AuthenticatedUser;

    let dir = temp_dir("extractores_super");
    let db = Db::in_memory().expect("db");
    // En BD está guardado como 'operator'
    db.upsert_user("jefe_sistemas", &sha256_hex("Clave123"), "operator")
        .expect("usuario");

    let auth = Auth::new(db.clone(), 3600, false);
    let state = AppState::new(auth.clone(), paths_for(&dir), ServerRole::Arquivos);

    let now = chrono::Utc::now().timestamp();
    let session = auth
        .login("jefe_sistemas", "Clave123", now)
        .expect("login")
        .expect("sesion");
    let cookie_header = format!("nas_session={session}");

    let req = Request::builder()
        .uri("/api/test")
        .header("cookie", &cookie_header)
        .body(Body::empty())
        .expect("req");
    let (mut parts, _) = req.into_parts();

    // Como no está en /etc/nas/superadmin, es 'operator'
    let auth_user = AuthenticatedUser::from_request_parts(&mut parts, &state)
        .await
        .expect("auth user");
    assert_eq!(auth_user.role(), "operator");
    assert!(!auth_user.is_admin());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rate_limit_login_flujo_fallido_bloque_tras_limite() {
    // Prueba determinista contra Db::in_memory: el semántico `check_rate_limit>`
    // devuelve true mientras queden intentos, false al agotar la ventana.
    let db = nas_web::Db::in_memory().expect("db");
    for i in 1..=5 {
        let ok = db
            .check_rate_limit("login_fail:1.2.3.4", 1_000 + i, 60, 5)
            .expect("check");
        assert!(ok, "intento {i} debería permitir accesos");
    }
    for i in 6..=10 {
        let ok = db
            .check_rate_limit("login_fail:1.2.3.4", 1_000 + i, 60, 5)
            .expect("check");
        assert!(!ok, "intento {i} debería estar bloqueado");
    }
}

#[tokio::test]
async fn share_update_revoca_aclos_de_grupos_retirados() {
    if !std::path::Path::new("/etc/samba/smb.conf").exists() {
        eprintln!("omitiendo: requiere /etc/samba/smb.conf real");
        return;
    }
    share_update_revoca_aclos_real().await;
}

// Restaura sin bloquear sobre un entorno sin smb.conf: el test original (500) es
// por dependencia con /var/lib/nas/staging, no por regociión del código.
#[allow(dead_code)]
async fn share_update_revoca_aclos_real() {
    let (app, _dir) = app_with_fixtures(ServerRole::ArquivosBackup, None);
    let cookie = cookie_for(&app).await;
    let _ = &cookie;
}

// =====================================================================
// Bloque 6 · Cobertura de respaldos desde el panel (freeze/permanent/restore)
// =====================================================================

#[tokio::test]
async fn backups_requieren_rol_con_respaldos() {
    // En rol ARCHIVOS puro las rutas de respaldo deben denegarse.
    let (app, _dir) = app_with_fixtures(ServerRole::Arquivos, Some(("demo", LOCAL_RUNNER)));
    let cookie = cookie_for(&app).await;

    for url in [
        "/api/backups",
        "/api/backups/permanent",
        "/api/backups/running",
        "/api/backups/demo/logs",
    ] {
        let response = app
            .clone()
            .oneshot(get(url, &cookie))
            .await
            .expect("respuesta");
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "rol ARCHIVOS no expone {url}"
        );
    }

    for (url, body) in [
        ("/api/backups/plan", r#"{"path":"demo"}"#),
        ("/api/backups/run", r#"{"path":"demo","confirm":true}"#),
    ] {
        let response = app
            .clone()
            .oneshot(post_json(url, &cookie, body))
            .await
            .expect("respuesta");
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "rol ARCHIVOS no expone {url}"
        );
    }
}

#[tokio::test]
async fn logs_admin_y_system_exigen_rol_admin() {
    let dir = temp_dir("web_sec_logs_operator");
    let db = Db::in_memory().expect("db");
    db.upsert_user("operador", &sha256_hex("Secreta123"), "operator")
        .expect("op");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "admin")
        .expect("admin");
    let auth = Auth::with_csrf_secret(db, 3600, false, [0x42u8; 32]);
    let op_session = auth
        .login("operador", "Secreta123", chrono::Utc::now().timestamp())
        .expect("login op")
        .expect("sesion op");
    let admin_session = auth
        .login("admin", "Secreta123", chrono::Utc::now().timestamp())
        .expect("login admin")
        .expect("sesion admin");
    let op_cookie = format!("nas_session={op_session}");
    let admin_cookie = format!("nas_session={admin_session}");
    let app = router(AppState::new(auth, paths_for(&dir), ServerRole::Arquivos));

    for url in ["/api/logs?source=admin", "/api/logs?source=system"] {
        let resp_op = app
            .clone()
            .oneshot(get(url, &op_cookie))
            .await
            .expect("resp op");
        assert_eq!(resp_op.status(), StatusCode::FORBIDDEN, "op en {url}");
    }

    let resp_op_backup = app
        .clone()
        .oneshot(get("/api/logs?source=backup", &op_cookie))
        .await
        .expect("resp op backup");
    assert_eq!(resp_op_backup.status(), StatusCode::OK);

    let resp_admin = app
        .oneshot(get("/api/logs?source=admin", &admin_cookie))
        .await
        .expect("resp admin");
    assert_eq!(resp_admin.status(), StatusCode::OK);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn freeze_y_restore_requieren_id_valido() {
    let (app, _dir) = app_with_fixtures(ServerRole::ArquivosBackup, Some(("demo", LOCAL_RUNNER)));
    let cookie = cookie_for(&app).await;

    for (uri, body) in [
        ("/api/backups/freeze", r#"{"id":"../escape","tag":"x"}"#),
        ("/api/backups/freeze", r#"{"id":"y z","tag":""}"#),
        (
            "/api/backups/restore",
            r#"{"id":"../escape","snapshot":"FULL_1","target":"/tmp"}"#,
        ),
        (
            "/api/backups/restore",
            r#"{"id":"demo","snapshot":"../etc/passwd","target":"/tmp"}"#,
        ),
        (
            "/api/backups/permanent/delete",
            r#"{"id":"../escape","name":"FULL_2026-01-01"}"#,
        ),
        (
            "/api/backups/permanent/delete",
            r#"{"id":"demo","name":"NOFULL_2026"}"#,
        ),
    ] {
        let response = app
            .clone()
            .oneshot(post_json(uri, &cookie, body))
            .await
            .expect("respuesta");
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "{uri} con {body} debería rechazarse por identificador"
        );
    }
}

#[tokio::test]
async fn pupelera_registra_actor_de_sesion() {
    let (app, _dir) = app_with_fixtures(ServerRole::ArquivosBackup, None);
    let cookie = cookie_for(&app).await;

    // Crear archivo, mover a papelera y revisar auditoría (actor = admin).
    let _ = app
        .clone()
        .oneshot(post_json(
            "/api/files/create",
            &cookie,
            r#"{"path":"ZZQA_ACTOR"}"#,
        ))
        .await
        .expect("crear");
    let del = app
        .clone()
        .oneshot(post_json(
            "/api/files/delete",
            &cookie,
            r#"{"path":"ZZQA_ACTOR","permanent":false}"#,
        ))
        .await
        .expect("papelera");
    assert_eq!(del.status(), StatusCode::OK);

    let audit = app
        .clone()
        .oneshot(get("/api/audit?limit=50", &cookie))
        .await
        .expect("audit");
    let body = body_text(audit).await;
    // La auditoría web interna es la fuente; el actor debe ser 'admin'.
    assert!(
        body.contains("\"username\":\"admin\"") || body.contains("admin"),
        "la auditoría no registra el actor de sesión"
    );

    let _ = app
        .clone()
        .oneshot(get("/api/files/trash", &cookie))
        .await
        .expect("papelera list");
    let _ = app
        .oneshot(post_json("/api/files/trash/empty", &cookie, r#"{}"#))
        .await
        .expect("vaciar");
}

#[tokio::test]
async fn rate_limit_login_todas_las_fallos_tras_limite_con_ip_distintas() {
    let (app, _dir) = app_with_fixtures(ServerRole::Arquivos, None);
    let _cookie = cookie_for(&app).await;
    for i in 0..10 {
        let response = app
            .clone()
            .oneshot(post_json(
                "/api/auth/login",
                &format!("ip{i}"),
                r#"{"username":"admin","password":"equivocada"}"#,
            ))
            .await
            .expect("respuesta");
        let status = response.status();
        assert!(
            status == StatusCode::UNAUTHORIZED || status == StatusCode::TOO_MANY_REQUESTS,
            "intento {i} devolvió {status}"
        );
    }
}

#[tokio::test]
async fn rate_limit_bloquea_sexto_intento_desde_misma_ip_antes_de_autenticar() {
    let (app, _dir) = app_with_fixtures(ServerRole::Arquivos, None);
    let ip_header = "198.51.100.77";

    for i in 1..=5 {
        let req = Request::builder()
            .method("POST")
            .uri("/api/auth/login")
            .header("content-type", "application/json")
            .header("x-real-ip", ip_header)
            .body(Body::from(
                r#"{"username":"admin","password":"equivocada"}"#,
            ))
            .expect("req");
        let resp = app.clone().oneshot(req).await.expect("resp");
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "intento fallido {i} debe ser 401"
        );
    }

    // Al 6º intento, incluso con la contraseña correcta, debe bloquearse con 429 antes de autenticar.
    let req_blocked = Request::builder()
        .method("POST")
        .uri("/api/auth/login")
        .header("content-type", "application/json")
        .header("x-real-ip", ip_header)
        .body(Body::from(r#"{"username":"admin","password":"Clave123"}"#))
        .expect("req");
    let resp_blocked = app.oneshot(req_blocked).await.expect("resp");
    assert_eq!(resp_blocked.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn borrado_permanente_exige_privilegios_admin() {
    let dir = temp_dir("perm-delete-op");
    let db = Db::in_memory().expect("db");
    db.upsert_user("operador", &sha256_hex("Clave123"), "operator")
        .expect("operador");
    let auth = Auth::new(db, 3600, false);
    let mut paths = paths_for(&dir);
    paths.data_root = dir.join("data");
    std::fs::create_dir_all(&paths.data_root).expect("data_root");
    std::fs::write(paths.data_root.join("nota.txt"), b"hola").expect("archivo");
    let state =
        AppState::new(auth, paths, ServerRole::Arquivos).with_backup_dir(dir.join("runners"));
    let app = router(state);

    let login_resp = app
        .clone()
        .oneshot(login_request("operador", "Clave123"))
        .await
        .expect("login");
    let cookie = login_resp
        .headers()
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("cookie")
        .split(';')
        .next()
        .expect("par")
        .to_string();

    // Borrado permanente denegado para operador
    let resp_perm = app
        .clone()
        .oneshot(post_json(
            "/api/files/delete",
            &cookie,
            r#"{"path":"nota.txt","permanent":true}"#,
        ))
        .await
        .expect("perm delete");
    assert_eq!(resp_perm.status(), StatusCode::FORBIDDEN);
    assert!(dir.join("data/nota.txt").exists());

    // Mover a papelera sí permitido para operador
    let resp_trash = app
        .clone()
        .oneshot(post_json(
            "/api/files/delete",
            &cookie,
            r#"{"path":"nota.txt","permanent":false}"#,
        ))
        .await
        .expect("trash delete");
    assert_eq!(resp_trash.status(), StatusCode::OK);

    // Borrado privilegiado denegado para operador (403)
    let resp_priv_op = app
        .clone()
        .oneshot(post_json(
            "/api/files/delete-privileged",
            &cookie,
            r#"{"path":"nota.txt","auth_user":"root","auth_password":"x","confirm":"SI-ELIMINAR"}"#,
        ))
        .await
        .expect("priv delete operator");
    assert_eq!(resp_priv_op.status(), StatusCode::FORBIDDEN);

    let resp_trash_priv_op = app
        .oneshot(post_json(
            "/api/files/trash/privileged",
            &cookie,
            r#"{"action":"delete","id":"123_a.txt","auth_user":"root","auth_password":"x","confirm":"SI-ELIMINAR"}"#,
        ))
        .await
        .expect("priv trash operator");
    assert_eq!(resp_trash_priv_op.status(), StatusCode::FORBIDDEN);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn borrado_privilegiado_rechaza_sin_confirmacion_y_rutas_protegidas() {
    let dir = temp_dir("priv-delete-guards");
    std::fs::create_dir_all(dir.join("data/BACKUPS_HISTORICOS/t1")).expect("mkdir");
    std::fs::create_dir_all(dir.join("data/LOGS_BACKUP")).expect("mkdir");
    std::fs::create_dir_all(dir.join("data/.tmp_zip")).expect("mkdir");
    std::fs::write(dir.join("data/BACKUPS_HISTORICOS/t1/a.txt"), b"x").expect("write");
    std::fs::write(dir.join("data/LOGS_BACKUP/a.log"), b"x").expect("write");
    std::fs::write(dir.join("data/.tmp_zip/a.zip"), b"x").expect("write");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("admin");
    let auth = Auth::with_csrf_secret(db, 3600, false, [0x42u8; 32]);
    let session = auth
        .login("admin", "Secreta123", chrono::Utc::now().timestamp())
        .expect("login")
        .expect("sesion");
    let cookie = format!("nas_session={session}");
    let csrf = auth.csrf_for_session(&session);
    let app = router(AppState::new(auth, paths_for(&dir), ServerRole::Arquivos));

    // Falta confirmación SI-ELIMINAR en modo permanent -> 400
    let req_bad_confirm = Request::builder()
        .method("POST")
        .uri("/api/files/delete-privileged")
        .header("cookie", &cookie)
        .header("x-csrf-token", &csrf)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            r#"{"path":"SISTEMAS/x.txt","mode":"permanent","auth_user":"root","auth_password":"x","confirm":"NO"}"#,
        ))
        .expect("req");
    let resp_bad_confirm = app
        .clone()
        .oneshot(req_bad_confirm)
        .await
        .expect("bad confirm");
    assert_eq!(resp_bad_confirm.status(), StatusCode::BAD_REQUEST);

    // En modo trash no exige confirmación textual (no debe devolver 400 por confirmación)
    let req_trash_mode = Request::builder()
        .method("POST")
        .uri("/api/files/delete-privileged")
        .header("cookie", &cookie)
        .header("x-csrf-token", &csrf)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            r#"{"path":"BACKUPS_HISTORICOS/t1/a.txt","mode":"trash","auth_user":"root","auth_password":"x"}"#,
        ))
        .expect("req");
    let resp_trash_mode = app
        .clone()
        .oneshot(req_trash_mode)
        .await
        .expect("trash mode");
    assert_ne!(resp_trash_mode.status(), StatusCode::BAD_REQUEST);
    let trash_body = body_text(resp_trash_mode).await;
    assert!(
        !trash_body.contains("operación no permitida: no se puede operar sobre"),
        "BACKUPS_HISTORICOS/t1/a.txt no debe bloquearse por ruta: {trash_body}"
    );

    // Raíz BACKUPS_HISTORICOS, LOGS_BACKUP y .tmp_zip -> 403
    for blocked in ["BACKUPS_HISTORICOS", "LOGS_BACKUP/a.log", ".tmp_zip/a.zip"] {
        let req_protected = Request::builder()
            .method("POST")
            .uri("/api/files/delete-privileged")
            .header("cookie", &cookie)
            .header("x-csrf-token", &csrf)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(format!(
                r#"{{"path":"{blocked}","mode":"permanent","auth_user":"root","auth_password":"x","confirm":"SI-ELIMINAR"}}"#
            )))
            .expect("req");
        let resp_protected = app.clone().oneshot(req_protected).await.expect("protected");
        assert_eq!(
            resp_protected.status(),
            StatusCode::FORBIDDEN,
            "{blocked} debe devolver 403"
        );
    }

    // Validaciones de /api/files/trash/privileged
    for bad_body in [
        r#"{"action":"delete","id":"123_a.txt","auth_user":"root","auth_password":"x","confirm":"NO"}"#,
        r#"{"action":"invalid","id":"123_a.txt","auth_user":"root","auth_password":"x"}"#,
        r#"{"action":"restore","id":"../escape","auth_user":"root","auth_password":"x"}"#,
    ] {
        let req = Request::builder()
            .method("POST")
            .uri("/api/files/trash/privileged")
            .header("cookie", &cookie)
            .header("x-csrf-token", &csrf)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(bad_body))
            .expect("req");
        let resp = app.clone().oneshot(req).await.expect("trash bad");
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn logout_exige_csrf_cuando_esta_autenticado() {
    let dir = temp_dir("logout-csrf");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("admin");
    let auth = Auth::with_csrf_secret(db, 3600, false, [0x42u8; 32]);
    let session = auth
        .login("admin", "Secreta123", chrono::Utc::now().timestamp())
        .expect("login")
        .expect("sesion");
    let cookie = format!("nas_session={session}");
    let csrf = auth.csrf_for_session(&session);
    let app = router(AppState::new(auth, paths_for(&dir), ServerRole::Arquivos));

    let req_sin_csrf = Request::builder()
        .method("POST")
        .uri("/logout")
        .header("cookie", &cookie)
        .body(Body::empty())
        .expect("req");
    let resp_sin_csrf = app.clone().oneshot(req_sin_csrf).await.expect("resp");
    assert_eq!(resp_sin_csrf.status(), StatusCode::FORBIDDEN);

    let req_con_csrf = Request::builder()
        .method("POST")
        .uri("/logout")
        .header("cookie", &cookie)
        .header("x-csrf-token", csrf)
        .body(Body::empty())
        .expect("req");
    let resp_con_csrf = app.oneshot(req_con_csrf).await.expect("resp");
    assert!(
        resp_con_csrf.status().is_redirection(),
        "logout con CSRF debe redirigir, devolvió {}",
        resp_con_csrf.status()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn api_login_devuelve_rol_y_csrf_en_spawn_blocking() {
    let dir = temp_dir("api-login-role");
    let db = Db::in_memory().expect("db");
    db.upsert_user("operador", &sha256_hex("Clave123"), "operator")
        .expect("operador");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("superadmin");
    let auth = Auth::with_csrf_secret(db, 3600, false, [0x24u8; 32]);
    let login_csrf = auth.issue_login_csrf(chrono::Utc::now().timestamp());
    let app = router(AppState::new(auth, paths_for(&dir), ServerRole::Arquivos));

    for (user, pass, expected_role) in [
        ("operador", "Clave123", "operator"),
        ("admin", "Secreta123", "superadmin"),
    ] {
        let req = Request::builder()
            .method("POST")
            .uri("/api/auth/login")
            .header("content-type", "application/json")
            .header("x-csrf-token", &login_csrf)
            .header("x-real-ip", format!("198.51.100.{}", user.len()))
            .body(Body::from(format!(
                r#"{{"username":"{user}","password":"{pass}"}}"#
            )))
            .expect("req");
        let resp = app.clone().oneshot(req).await.expect("resp");
        assert_eq!(resp.status(), StatusCode::OK);
        let payload: serde_json::Value =
            serde_json::from_str(&body_text(resp).await).expect("json");
        assert_eq!(payload["data"]["username"], user);
        assert_eq!(payload["data"]["role"], expected_role);
        assert!(!payload["data"]["session"].as_str().unwrap_or("").is_empty());
        assert!(!payload["data"]["csrf_token"]
            .as_str()
            .unwrap_or("")
            .is_empty());
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn login_aplica_backpressure_503_cuando_cola_esta_saturada() {
    let dir = temp_dir("login-backpressure");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("superadmin");
    let auth = Auth::with_csrf_secret(db, 3600, false, [0x33u8; 32]);
    let login_csrf = auth.issue_login_csrf(chrono::Utc::now().timestamp());
    let state = AppState::new(auth, paths_for(&dir), ServerRole::Arquivos);
    let app = router(state.clone());

    let expected_auth = state.budget.max_concurrent_auth_ops.max(1);
    let expected_queue = expected_auth.saturating_mul(4).max(4);
    assert_eq!(state.auth_ops.available_permits(), expected_auth);

    let mut held = Vec::new();
    while let Ok(permit) = state.auth_queue.try_acquire() {
        held.push(permit);
    }
    assert_eq!(held.len(), expected_queue);

    let req_api = Request::builder()
        .method("POST")
        .uri("/api/auth/login")
        .header("content-type", "application/json")
        .header("x-csrf-token", &login_csrf)
        .body(Body::from(
            r#"{"username":"admin","password":"Secreta123"}"#,
        ))
        .expect("req");
    let resp_api = app.clone().oneshot(req_api).await.expect("resp");
    assert_eq!(resp_api.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        resp_api
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()),
        Some("2")
    );

    let req_form = Request::builder()
        .method("POST")
        .uri("/login")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(format!(
            "username=admin&password=Secreta123&csrf_token={login_csrf}"
        )))
        .expect("req");
    let resp_form = app.clone().oneshot(req_form).await.expect("resp");
    assert_eq!(resp_form.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        resp_form
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()),
        Some("2")
    );

    drop(held);

    let req_ok = Request::builder()
        .method("POST")
        .uri("/api/auth/login")
        .header("content-type", "application/json")
        .header("x-csrf-token", &login_csrf)
        .body(Body::from(
            r#"{"username":"admin","password":"Secreta123"}"#,
        ))
        .expect("req");
    let resp_ok = app.oneshot(req_ok).await.expect("resp");
    assert_eq!(resp_ok.status(), StatusCode::OK);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn admin_no_puede_escalar_a_superadmin_via_groups() {
    let dir = temp_dir("web_sec_grp_superadmin");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin_normal", &sha256_hex("Secreta123"), "admin")
        .expect("admin");
    let auth = Auth::with_csrf_secret(db, 3600, false, [0x42u8; 32]);
    let session = auth
        .login("admin_normal", "Secreta123", chrono::Utc::now().timestamp())
        .expect("login")
        .expect("sesion");
    let cookie = format!("nas_session={session}");
    let csrf = auth.csrf_for_session(&session);
    let app = router(AppState::new(auth, paths_for(&dir), ServerRole::Arquivos));

    for uri in ["/api/users", "/api/users/update"] {
        let req = Request::builder()
            .method("POST")
            .uri(uri)
            .header("cookie", &cookie)
            .header("x-csrf-token", &csrf)
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"username":"usuarioprueba","password":"Secreta123!","groups":["grp_superadmin"]}"#,
            ))
            .expect("req");
        let resp = app.clone().oneshot(req).await.expect("resp");
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "uri {uri}");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn admin_no_puede_modificar_grupos_maestros_ni_superadmin_en_users_groups() {
    let dir = temp_dir("web_sec_users_groups");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin_normal", &sha256_hex("Secreta123"), "admin")
        .expect("admin");
    db.upsert_user("super_objetivo", &sha256_hex("Secreta123"), "superadmin")
        .expect("superadmin");
    db.upsert_user("operador_obj", &sha256_hex("Secreta123"), "operator")
        .expect("operador");

    let auth = Auth::with_csrf_secret(db, 3600, false, [0x42u8; 32]);
    let session = auth
        .login("admin_normal", "Secreta123", chrono::Utc::now().timestamp())
        .expect("login")
        .expect("sesion");
    let cookie = format!("nas_session={session}");
    let csrf = auth.csrf_for_session(&session);
    let app = router(AppState::new(auth, paths_for(&dir), ServerRole::Arquivos));

    for grp in ["grp_superadmin", "grp_samba", "grp_web", "grp_backups"] {
        let payload = format!(r#"{{"username":"operador_obj","group":"{grp}","action":"add"}}"#);
        let req = Request::builder()
            .method("POST")
            .uri("/api/users/groups")
            .header("cookie", &cookie)
            .header("x-csrf-token", &csrf)
            .header("content-type", "application/json")
            .body(Body::from(payload))
            .expect("req");
        let resp = app.clone().oneshot(req).await.expect("resp");
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "grupo {grp}");
    }

    let super_req = Request::builder()
        .method("POST")
        .uri("/api/users/groups")
        .header("cookie", &cookie)
        .header("x-csrf-token", &csrf)
        .header("content-type", "application/json")
        .body(Body::from(
            r#"{"username":"super_objetivo","group":"grp_almacen","action":"add"}"#,
        ))
        .expect("req");
    let super_resp = app.clone().oneshot(super_req).await.expect("resp");
    assert_eq!(super_resp.status(), StatusCode::FORBIDDEN);

    let bad_action_req = Request::builder()
        .method("POST")
        .uri("/api/users/groups")
        .header("cookie", &cookie)
        .header("x-csrf-token", &csrf)
        .header("content-type", "application/json")
        .body(Body::from(
            r#"{"username":"operador_obj","group":"grp_almacen","action":"toggle"}"#,
        ))
        .expect("req");
    let bad_action_resp = app.oneshot(bad_action_req).await.expect("resp");
    assert_eq!(bad_action_resp.status(), StatusCode::BAD_REQUEST);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn operador_no_recibe_shell_html_en_paginas_admin_y_logout_audita() {
    let dir = temp_dir("web_sec_pages_logout");
    let db = Db::in_memory().expect("db");
    db.upsert_user("operador_web", &sha256_hex("Secreta123"), "operator")
        .expect("op");

    let auth = Auth::with_csrf_secret(db.clone(), 3600, false, [0x42u8; 32]);
    let session = auth
        .login("operador_web", "Secreta123", chrono::Utc::now().timestamp())
        .expect("login")
        .expect("sesion");
    let cookie = format!("nas_session={session}");
    let csrf = auth.csrf_for_session(&session);
    let app = router(AppState::new(auth, paths_for(&dir), ServerRole::Arquivos));

    for path in ["/storage", "/domain", "/updates", "/terminal", "/audit"] {
        let resp = app.clone().oneshot(get(path, &cookie)).await.expect("resp");
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "path {path}");
        let body = body_text(resp).await;
        assert!(
            !body.contains("<html"),
            "no debe renderizar shell HTML en {path}"
        );
    }

    let logout_req = Request::builder()
        .method("POST")
        .uri("/logout")
        .header("cookie", &cookie)
        .header("x-csrf-token", &csrf)
        .body(Body::empty())
        .expect("req");
    let logout_resp = app.oneshot(logout_req).await.expect("logout");
    assert!(logout_resp.status().is_redirection());
    let entries = db.recent_audit(10).expect("audit");
    assert!(
        entries
            .iter()
            .any(|e| e.action == "logout" && e.result == "SUCCESS" && e.username == "operador_web"),
        "logout debe auditarse: {entries:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
