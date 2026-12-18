use super::*;

#[tokio::test]
async fn files_crea_lista_renombra_y_borra() {
    let (app, _dir) = app(ServerRole::Arquivos);
    let cookie = cookie_for(&app).await;

    let response = app
        .clone()
        .oneshot(post_json(
            "/api/files/mkdir",
            &cookie,
            r#"{"path":"SISTEMAS"}"#,
        ))
        .await
        .expect("mkdir");
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(get("/api/files?path=", &cookie))
        .await
        .expect("list");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    let entries = payload["data"]["items"].as_array().expect("arreglo");
    assert!(entries.iter().any(|entry| entry["name"] == "SISTEMAS"));
    assert_eq!(payload["data"]["current_path"], "");

    let response = app
        .clone()
        .oneshot(post_json(
            "/api/files/rename",
            &cookie,
            r#"{"from":"SISTEMAS","to":"SISTEMAS_2026"}"#,
        ))
        .await
        .expect("rename");
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(post_json(
            "/api/files/delete",
            &cookie,
            r#"{"path":"SISTEMAS_2026"}"#,
        ))
        .await
        .expect("delete");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    assert!(payload["data"]["trash"]
        .as_str()
        .unwrap_or_default()
        .contains(".trash"));

    let response = app
        .clone()
        .oneshot(post_json("/api/files/trash/empty", &cookie, ""))
        .await
        .expect("trash empty");
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn files_rechaza_escape_de_la_raiz() {
    let (app, _dir) = app(ServerRole::Arquivos);
    let cookie = cookie_for(&app).await;

    for uri in [
        "/api/files?path=../etc",
        "/api/files?path=/etc/passwd",
        "/api/files?path=docs/../../etc",
    ] {
        let response = app
            .clone()
            .oneshot(get(uri, &cookie))
            .await
            .expect("respuesta");
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "fallo en {uri}");
    }
}

#[tokio::test]
async fn files_sube_descarga_y_detecta_duplicados() {
    let (app, _dir) = app(ServerRole::Arquivos);
    let cookie = cookie_for(&app).await;
    let boundary = "XBOUNDARYX";

    let request = Request::builder()
        .method("POST")
        .uri("/api/files/upload")
        .header("cookie", &cookie)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(upload_body(
            boundary,
            "",
            "informe.txt",
            "contenido de prueba",
        ))
        .expect("petición");

    let response = app.clone().oneshot(request).await.expect("upload");
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    assert_eq!(payload["data"]["uploaded"][0], "informe.txt");

    let response = app
        .clone()
        .oneshot(get("/api/files/download?path=informe.txt", &cookie))
        .await
        .expect("download");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("accept-ranges")
            .and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
    assert!(response
        .headers()
        .get("content-disposition")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .contains("informe.txt"));
    assert_eq!(body_text(response).await, "contenido de prueba");

    // Range request parcial (206 Partial Content)
    let range_req = Request::builder()
        .uri("/api/files/download?path=informe.txt")
        .header("cookie", &cookie)
        .header("range", "bytes=0-8")
        .body(Body::empty())
        .expect("range req");
    let response = app
        .clone()
        .oneshot(range_req)
        .await
        .expect("range download");
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        response
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 0-8/19")
    );
    assert_eq!(
        response
            .headers()
            .get("accept-ranges")
            .and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
    assert_eq!(body_text(response).await, "contenido");

    // Range request sufijo (últimos 6 bytes)
    let suffix_req = Request::builder()
        .uri("/api/files/download?path=informe.txt")
        .header("cookie", &cookie)
        .header("range", "bytes=-6")
        .body(Body::empty())
        .expect("suffix req");
    let response = app
        .clone()
        .oneshot(suffix_req)
        .await
        .expect("suffix download");
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        response
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 13-18/19")
    );
    assert_eq!(body_text(response).await, "prueba");

    // Range insatisfactorio (416 Range Not Satisfiable)
    let bad_range = Request::builder()
        .uri("/api/files/download?path=informe.txt")
        .header("cookie", &cookie)
        .header("range", "bytes=100-")
        .body(Body::empty())
        .expect("bad range req");
    let response = app.clone().oneshot(bad_range).await.expect("bad range");
    assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(
        response
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes */19")
    );

    // Range en previsualización /api/files/raw
    let raw_range = Request::builder()
        .uri("/api/files/raw?path=informe.txt")
        .header("cookie", &cookie)
        .header("range", "bytes=0-3")
        .body(Body::empty())
        .expect("raw range req");
    let response = app.clone().oneshot(raw_range).await.expect("raw range");
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        response
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 0-3/19")
    );
    assert_eq!(body_text(response).await, "cont");

    // Múltiples rangos deben ignorarse y responder 200 OK completo según RFC 9110
    let multi_range = Request::builder()
        .uri("/api/files/download?path=informe.txt")
        .header("cookie", &cookie)
        .header("range", "bytes=0-3, 5-8")
        .body(Body::empty())
        .expect("multi range req");
    let response = app.clone().oneshot(multi_range).await.expect("multi range");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_text(response).await, "contenido de prueba");

    let request = Request::builder()
        .method("POST")
        .uri("/api/files/upload")
        .header("cookie", &cookie)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(upload_body(boundary, "", "informe.txt", "otra vez"))
        .expect("petición");
    let response = app.oneshot(request).await.expect("upload duplicado");
    assert_eq!(response.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn files_rechaza_duplicados_en_mismo_lote() {
    let (app, _dir) = app(ServerRole::Arquivos);
    let cookie = cookie_for(&app).await;
    let boundary = "XBOUNDARYMULTI";

    let crlf = "\r\n";
    let mut body = String::new();
    body.push_str(&format!("--{boundary}{crlf}"));
    body.push_str(&format!(
        "Content-Disposition: form-data; name=\"path\"{crlf}{crlf}"
    ));
    body.push_str("");
    body.push_str(&format!("{crlf}--{boundary}{crlf}"));
    body.push_str(&format!(
        "Content-Disposition: form-data; name=\"file\"; filename=\"duplicado.txt\"{crlf}"
    ));
    body.push_str(&format!("Content-Type: text/plain{crlf}{crlf}"));
    body.push_str("primero");
    body.push_str(&format!("{crlf}--{boundary}{crlf}"));
    body.push_str(&format!(
        "Content-Disposition: form-data; name=\"file\"; filename=\"duplicado.txt\"{crlf}"
    ));
    body.push_str(&format!("Content-Type: text/plain{crlf}{crlf}"));
    body.push_str("segundo");
    body.push_str(&format!("{crlf}--{boundary}--{crlf}"));

    let request = Request::builder()
        .method("POST")
        .uri("/api/files/upload")
        .header("cookie", &cookie)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .expect("petición");

    let response = app.oneshot(request).await.expect("upload");
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(response).await).expect("json");
    assert!(payload["message"]
        .as_str()
        .unwrap_or_default()
        .contains("está duplicado"));
}

#[tokio::test]
async fn files_requiere_sesion() {
    let (test_router, _dir) = app(ServerRole::Arquivos);
    let response = test_router
        .oneshot(
            Request::builder()
                .uri("/api/files")
                .body(Body::empty())
                .expect("petición"),
        )
        .await
        .expect("respuesta");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn files_upload_rechaza_content_length_mayor_al_espacio_y_satura_cola() {
    let dir = temp_dir("upload-guards");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);
    let mut budget = nas_core::ResourceBudget::from_resources(
        nas_core::SystemResources::from_snapshot(2, None, 2048, 1536, None, 0.1, 0.0, 0.0, 0.0),
    );
    budget.max_concurrent_upload_ops = 1;
    let state = AppState::new(auth, paths_for(&dir), ServerRole::Arquivos).with_budget(budget);
    let held_queue = state
        .upload_queue
        .acquire_many(state.upload_queue.available_permits() as u32)
        .await
        .expect("permits");
    let busy_app = router(state.clone());
    let cookie = cookie_for(&busy_app).await;

    let boundary = "XBOUNDARYBUSY";
    let req_busy = Request::builder()
        .method("POST")
        .uri("/api/files/upload")
        .header("cookie", &cookie)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(upload_body(boundary, "", "cola.txt", "hola"))
        .expect("petición");
    let res_busy = busy_app
        .clone()
        .oneshot(req_busy)
        .await
        .expect("upload busy");
    assert_eq!(res_busy.status(), StatusCode::SERVICE_UNAVAILABLE);
    drop(held_queue);

    // Content-Length absurdamente grande (10 PiB) debe fallar con 507 antes de escribir bytes.
    let huge_req = Request::builder()
        .method("POST")
        .uri("/api/files/upload")
        .header("cookie", &cookie)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header("content-length", "11258999068426240")
        .body(upload_body(boundary, "", "grande.txt", "hola"))
        .expect("petición");
    let res_huge = busy_app.oneshot(huge_req).await.expect("upload huge");
    assert_eq!(res_huge.status(), StatusCode::INSUFFICIENT_STORAGE);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn files_upload_usa_staging_de_unidad_cuando_root_viene_en_multipart() {
    let dir = temp_dir("upload-unit-staging");
    let paths = paths_for(&dir);
    let unit_dir = paths.data_root.join("unidades").join("disco2");
    std::fs::create_dir_all(&unit_dir).expect("unit dir");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);
    let state = AppState::new(auth, paths.clone(), ServerRole::Arquivos);
    let app = router(state);
    let cookie = cookie_for(&app).await;

    let boundary = "XUNITBOUNDARY";
    let body = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"root\"\r\n\r\n\
         disco2\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"path\"\r\n\r\n\
         \r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"dato.txt\"\r\n\
         Content-Type: text/plain\r\n\r\n\
         contenido en disco2\r\n\
         --{boundary}--\r\n"
    );
    let req = Request::builder()
        .method("POST")
        .uri("/api/files/upload")
        .header("cookie", &cookie)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(axum::body::Body::from(body))
        .expect("petición");
    let res = app.oneshot(req).await.expect("upload unit");
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(unit_dir.join("dato.txt")).expect("archivo destino"),
        "contenido en disco2"
    );
    assert!(
        unit_dir.join(".nas_staging").is_dir(),
        "debe crear .nas_staging en la unidad destino"
    );
    assert!(
        !paths.data_root.join(".nas_staging").exists(),
        "no debe crear .nas_staging en data_root cuando root es disco2"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn files_acepta_prefijo_unidades_slash_id() {
    let dir = temp_dir("files-unidades-prefix");
    let paths = paths_for(&dir);
    let unit_dir = paths.data_root.join("unidades").join("pool2");
    std::fs::create_dir_all(&unit_dir).expect("unit dir");
    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);
    let state = AppState::new(auth, paths, ServerRole::Arquivos);
    let app = router(state);
    let cookie = cookie_for(&app).await;

    let res_mkdir = app
        .clone()
        .oneshot(post_json(
            "/api/files/mkdir",
            &cookie,
            r#"{"root":"unidades/pool2","path":"docs"}"#,
        ))
        .await
        .expect("mkdir unidad");
    assert_eq!(res_mkdir.status(), StatusCode::OK);
    assert!(unit_dir.join("docs").is_dir());

    let res_list = app
        .clone()
        .oneshot(get("/api/files/list?root=unidades%2Fpool2&path=", &cookie))
        .await
        .expect("list unidad");
    assert_eq!(res_list.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_str(&body_text(res_list).await).expect("json");
    let items = payload["data"]["items"].as_array().expect("items");
    assert!(items.iter().any(|i| i["name"] == "docs"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn files_upload_bloquea_rutas_protegidas_y_permite_carpetas_legitimas() {
    let dir = temp_dir("upload-protected-paths");
    let paths = paths_for(&dir);
    for protected in [
        ".trash",
        ".trash/.meta",
        ".nas_staging",
        "LOGS_BACKUP",
        "BACKUPS_HISTORICOS",
        "BACKUPS_PERMANENTES",
        "unidades/u1/BACKUPS_HISTORICOS",
    ] {
        std::fs::create_dir_all(paths.data_root.join(protected)).expect("mkdir protected");
    }
    std::fs::create_dir_all(paths.data_root.join("SISTEMAS")).expect("mkdir SISTEMAS");
    let db = Db::in_memory().expect("db");
    db.upsert_user("operador", &sha256_hex("Secreta123"), "operator")
        .expect("operador");
    let auth = Auth::new(db, 3600, false);
    let state = AppState::new(auth, paths.clone(), ServerRole::ArquivosBackup);
    let app = router(state);

    let login = app
        .clone()
        .oneshot(login_request("operador", "Secreta123"))
        .await
        .expect("login");
    let cookie = login
        .headers()
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("cookie")
        .split(';')
        .next()
        .expect("pair")
        .to_string();

    for blocked in [
        ".trash",
        ".trash/.meta",
        "./.trash",
        ".nas_staging",
        "LOGS_BACKUP",
        "BACKUPS_HISTORICOS",
        "BACKUPS_PERMANENTES",
        "unidades/u1/BACKUPS_HISTORICOS",
    ] {
        let boundary = "PROTBOUNDARY";
        let req = Request::builder()
            .method("POST")
            .uri("/api/files/upload")
            .header("cookie", &cookie)
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(upload_body(boundary, blocked, "evil.txt", "payload"))
            .expect("req");
        let resp = app.clone().oneshot(req).await.expect("upload protected");
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "subida a '{blocked}' debe bloquearse con 403"
        );
        assert!(
            !paths.data_root.join(blocked).join("evil.txt").exists(),
            "no debe escribir archivo en ruta protegida '{blocked}'"
        );
    }

    // Subida con root=backups también debe rechazarse
    let boundary = "PROTROOT";
    let body_backups = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"root\"\r\n\r\n\
         backups\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"evil.txt\"\r\n\
         Content-Type: text/plain\r\n\r\n\
         payload\r\n\
         --{boundary}--\r\n"
    );
    let req_bkp = Request::builder()
        .method("POST")
        .uri("/api/files/upload")
        .header("cookie", &cookie)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(axum::body::Body::from(body_backups))
        .expect("req bkp");
    let resp_bkp = app.clone().oneshot(req_bkp).await.expect("upload bkp");
    assert_eq!(resp_bkp.status(), StatusCode::FORBIDDEN);

    // Subir un archivo llamado literalmente BACKUPS_HISTORICOS o .trash a la raíz también debe dar 403
    for reserved_name in ["BACKUPS_HISTORICOS", ".trash", ".nas_staging"] {
        let boundary = "RESNAMEBOUNDARY";
        let req_res = Request::builder()
            .method("POST")
            .uri("/api/files/upload")
            .header("cookie", &cookie)
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(upload_body(boundary, "", reserved_name, "evil"))
            .expect("req reserved");
        let resp_res = app.clone().oneshot(req_res).await.expect("upload reserved");
        assert_eq!(
            resp_res.status(),
            StatusCode::FORBIDDEN,
            "archivo llamado '{reserved_name}' debe rechazarse con 403"
        );
    }

    // Flujo legítimo en carpeta compartida sigue funcionando
    let ok_boundary = "OKBOUNDARY";
    let ok_req = Request::builder()
        .method("POST")
        .uri("/api/files/upload")
        .header("cookie", &cookie)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={ok_boundary}"),
        )
        .body(upload_body(ok_boundary, "SISTEMAS", "readme.txt", "ok"))
        .expect("req ok");
    let ok_resp = app.oneshot(ok_req).await.expect("upload ok");
    assert_eq!(ok_resp.status(), StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(paths.data_root.join("SISTEMAS/readme.txt")).expect("read"),
        "ok"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn files_root_permanent_respeta_rol_y_lista_backups_permanentes() {
    let dir = temp_dir("files-permanent-root");
    let paths = paths_for(&dir);
    std::fs::create_dir_all(
        paths
            .data_root
            .join("BACKUPS_PERMANENTES/tarea1/FULL_2026-12-01"),
    )
    .expect("perm");
    std::fs::create_dir_all(paths.data_root.join("BACKUPS_HISTORICOS/tarea1")).expect("hist");

    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);

    let app_archivos = router(AppState::new(
        auth.clone(),
        paths.clone(),
        ServerRole::Arquivos,
    ));
    let cookie_a = cookie_for(&app_archivos).await;
    let res_forbidden = app_archivos
        .oneshot(
            Request::builder()
                .uri("/api/files/list?root=permanent&path=")
                .header("cookie", &cookie_a)
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(res_forbidden.status(), StatusCode::FORBIDDEN);

    let app_backup = router(AppState::new(auth, paths, ServerRole::Backup));
    let cookie_b = cookie_for(&app_backup).await;
    let res_ok = app_backup
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/files/list?root=permanent&path=")
                .header("cookie", &cookie_b)
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(res_ok.status(), StatusCode::OK);
    let body = body_text(res_ok).await;
    assert!(body.contains("tarea1"));

    let dash = app_backup
        .oneshot(
            Request::builder()
                .uri("/dashboard")
                .header("cookie", &cookie_b)
                .body(Body::empty())
                .expect("dash"),
        )
        .await
        .expect("dash resp");
    assert_eq!(dash.status(), StatusCode::OK);
    let html = body_text(dash).await;
    assert!(!html.contains(r#"<option value="nas">"#));
    assert!(html.contains(r#"<option value="backups">"#));
    assert!(html.contains(r#"<option value="permanent">"#));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn files_search_encuentra_en_subcarpetas_y_omite_ocultos() {
    let dir = temp_dir("files-search");
    let paths = paths_for(&dir);
    std::fs::create_dir_all(paths.data_root.join("SISTEMAS/2026/diciembre")).expect("mkdir");
    std::fs::write(
        paths
            .data_root
            .join("SISTEMAS/2026/diciembre/reporte_anual.pdf"),
        b"pdf",
    )
    .expect("write");
    std::fs::create_dir_all(paths.data_root.join(".trash/123")).expect("trash");
    std::fs::write(
        paths.data_root.join(".trash/123/reporte_anual_borrado.pdf"),
        b"old",
    )
    .expect("write trash");

    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);
    let app = router(AppState::new(auth, paths, ServerRole::Arquivos));
    let cookie = cookie_for(&app).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/files/search?root=nas&path=&q=reporte_anual")
                .header("cookie", &cookie)
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(res.status(), StatusCode::OK);
    let json: serde_json::Value = serde_json::from_str(&body_text(res).await).expect("json");
    let items = json["data"]["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0]["path"].as_str(),
        Some("SISTEMAS/2026/diciembre/reporte_anual.pdf")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn files_dir_sizes_deduplica_hardlinks() {
    let dir = temp_dir("files-dir-sizes");
    let paths = paths_for(&dir);
    let snap1 = paths
        .data_root
        .join("BACKUPS_HISTORICOS/tarea1/snapshot_2026-12-01");
    let snap2 = paths
        .data_root
        .join("BACKUPS_HISTORICOS/tarea1/snapshot_2026-12-02");
    std::fs::create_dir_all(&snap1).expect("s1");
    std::fs::create_dir_all(&snap2).expect("s2");
    let f1 = snap1.join("grande.bin");
    std::fs::write(&f1, vec![0x55u8; 65_536]).expect("write");
    std::fs::hard_link(&f1, snap2.join("grande.bin")).expect("hardlink");

    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);
    let app = router(AppState::new(auth, paths, ServerRole::Backup));
    let cookie = cookie_for(&app).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/files/dir-sizes?root=backups&path=")
                .header("cookie", &cookie)
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(res.status(), StatusCode::OK);
    let json: serde_json::Value = serde_json::from_str(&body_text(res).await).expect("json");
    let sz = json["data"]["sizes"]["tarea1"]["size_bytes"]
        .as_u64()
        .expect("size_bytes");
    assert!(
        (65_536..100_000).contains(&sz),
        "debe deduplicar el hardlink entre snapshots (sz={sz})"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn files_bloquea_rutas_internas_y_nas_en_rol_backup() {
    let dir = temp_dir("files-backup-internal");
    let paths = paths_for(&dir);
    std::fs::create_dir_all(paths.data_root.join(".trash/.meta")).expect("trash");
    std::fs::create_dir_all(paths.data_root.join(".nas_staging")).expect("staging");
    std::fs::create_dir_all(paths.data_root.join(".tmp_zip")).expect("tmp_zip");
    std::fs::create_dir_all(paths.data_root.join("LOGS_BACKUP")).expect("logs");
    std::fs::create_dir_all(paths.data_root.join("BACKUPS_HISTORICOS/LOGS_BACKUP"))
        .expect("logs_bkp");
    std::fs::create_dir_all(paths.data_root.join("BACKUPS_HISTORICOS/tarea1")).expect("bkp");
    std::fs::create_dir_all(paths.data_root.join("BACKUPS_PERMANENTES/mensual")).expect("perm");
    std::fs::write(paths.data_root.join(".trash/.meta/x.json"), "{}").expect("w1");
    std::fs::write(paths.data_root.join("LOGS_BACKUP/run.log"), "secret").expect("w2");
    std::fs::write(paths.data_root.join(".nas_staging/a.txt"), "tmp").expect("w3");

    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);
    let app = router(AppState::new(auth, paths, ServerRole::Backup));
    let cookie = cookie_for(&app).await;

    for nas_uri in [
        "/api/files/list?root=nas&path=",
        "/api/files/search?root=nas&q=a",
        "/api/files/dir-sizes?root=nas&path=",
    ] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(nas_uri)
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "uri {nas_uri}");
    }

    for blocked_uri in [
        "/api/files/list?root=backups&path=LOGS_BACKUP",
        "/api/files/read?root=backups&path=.trash/.meta/x.json",
        "/api/files/download?root=backups&path=.nas_staging/a.txt",
        "/api/files/dir-sizes?root=backups&path=.trash",
    ] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(blocked_uri)
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert!(
            !res.status().is_success(),
            "ruta interna debe bloquearse en {blocked_uri}, status={}",
            res.status()
        );
    }

    for ok_uri in [
        "/api/files/list?root=backups&path=tarea1",
        "/api/files/list?root=permanent&path=mensual",
    ] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(ok_uri)
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(res.status(), StatusCode::OK, "uri {ok_uri}");
    }

    let sizes_res = app
        .oneshot(
            Request::builder()
                .uri("/api/files/dir-sizes?root=backups&path=")
                .header("cookie", &cookie)
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(sizes_res.status(), StatusCode::OK);
    let json: serde_json::Value = serde_json::from_str(&body_text(sizes_res).await).expect("json");
    assert!(json["data"]["sizes"].get("LOGS_BACKUP").is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn files_upload_rechaza_root_backups_sin_escribir_en_staging() {
    let dir = temp_dir("files-upload-precheck");
    let paths = paths_for(&dir);
    let staging = paths.data_root.join(".nas_staging");
    std::fs::create_dir_all(&staging).expect("staging");
    std::fs::create_dir_all(paths.data_root.join("BACKUPS_HISTORICOS/t1")).expect("bkp");

    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::with_csrf_secret(db, 3600, false, [0x42u8; 32]);
    let session = auth
        .login("admin", "Secreta123", chrono::Utc::now().timestamp())
        .expect("login")
        .expect("sesion");
    let cookie = format!("nas_session={session}");
    let csrf = auth.csrf_for_session(&session);
    let app = router(AppState::new(auth, paths, ServerRole::Backup));

    let boundary = "BOUNDARY_PRECHECK_123";
    let body = upload_body(boundary, "t1", "payload.txt", "no debe escribirse");
    let req = Request::builder()
        .method("POST")
        .uri("/api/files/upload?root=backups&path=t1")
        .header("cookie", &cookie)
        .header("x-csrf-token", &csrf)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .expect("req");
    let res = app.oneshot(req).await.expect("resp");
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let leftover = std::fs::read_dir(&staging).expect("read_dir").count();
    assert_eq!(
        leftover, 0,
        "no debe crear temporales .upload-* antes de validar destino"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn files_trash_respeta_rol_backup_y_lista_papelera_de_raiz() {
    struct CleanupGuard(std::path::PathBuf);
    impl Drop for CleanupGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let dir = temp_dir("files-trash-backup-role");
    let _guard = CleanupGuard(dir.clone());
    let paths = paths_for(&dir);
    std::fs::create_dir_all(paths.data_root.join(".trash/.meta")).expect("trash meta");
    std::fs::create_dir_all(paths.data_root.join("BACKUPS_HISTORICOS/t1")).expect("bkp");
    std::fs::write(
        paths.data_root.join(".trash/1700000000_bkp.txt"),
        "respaldo",
    )
    .expect("trash file");
    std::fs::write(
        paths.data_root.join(".trash/.meta/1700000000_bkp.txt"),
        r#"{"original_path":"BACKUPS_HISTORICOS/t1/bkp.txt","filename":"bkp.txt","deleted_by":"admin","deleted_at":"2026-12-18 12:00:00","privileged":true}"#,
    )
    .expect("trash meta file");

    let db = Db::in_memory().expect("db");
    db.upsert_user("admin", &sha256_hex("Secreta123"), "superadmin")
        .expect("usuario");
    let auth = Auth::new(db, 3600, false);
    let app_backup = router(AppState::new(auth, paths.clone(), ServerRole::Backup));
    let cookie = cookie_for(&app_backup).await;

    let forbidden_res = app_backup
        .clone()
        .oneshot(get("/api/files/trash?root=nas", &cookie))
        .await
        .expect("req");
    assert_eq!(forbidden_res.status(), StatusCode::FORBIDDEN);

    for ok_uri in [
        "/api/files/trash?root=backups",
        "/api/files/trash?root=permanent",
        "/api/files/trash",
    ] {
        let res = app_backup
            .clone()
            .oneshot(get(ok_uri, &cookie))
            .await
            .expect("req");
        assert_eq!(res.status(), StatusCode::OK, "uri {ok_uri}");
        let payload: serde_json::Value = serde_json::from_str(&body_text(res).await).expect("json");
        assert_eq!(payload["data"]["count"], 1, "uri {ok_uri}");
        assert_eq!(
            payload["data"]["items"][0]["filename"], "bkp.txt",
            "uri {ok_uri}"
        );
    }

    let (app_files, _dir_files) = app(ServerRole::Arquivos);
    let files_cookie = cookie_for(&app_files).await;
    let archivos_forbidden = app_files
        .clone()
        .oneshot(get("/api/files/trash?root=backups", &files_cookie))
        .await
        .expect("req");
    assert_eq!(archivos_forbidden.status(), StatusCode::FORBIDDEN);
}
