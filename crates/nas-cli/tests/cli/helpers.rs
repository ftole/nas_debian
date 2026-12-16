use super::nas;

#[test]
fn helper_samba_apply_rechaza_rutas_invalidas() {
    let output = nas()
        .args(["--json", "helper", "samba-apply", "/etc/passwd"])
        .output()
        .expect("ejecuta");
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert_eq!(payload["success"], false);
    assert!(payload["error"]
        .as_str()
        .unwrap()
        .contains("ruta no permitida"));
}

#[test]
fn helper_share_dir_rechaza_nombres_invalidos() {
    let output = nas()
        .args(["--json", "helper", "share-dir", "--name", "../escape"])
        .output()
        .expect("ejecuta");
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert_eq!(payload["success"], false);
    assert!(payload["error"].as_str().unwrap().contains("inválido"));
}

#[test]
fn helper_share_acl_rechaza_rutas_invalidas() {
    let output = nas()
        .args([
            "--json",
            "helper",
            "share-acl",
            "--path",
            "/etc/samba",
            "--principal",
            "grp_samba",
            "--level",
            "read",
        ])
        .output()
        .expect("ejecuta");
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert_eq!(payload["success"], false);
    assert!(payload["error"]
        .as_str()
        .unwrap()
        .contains("ruta no permitida"));
}

#[test]
fn helper_files_delete_rechaza_json_invalido_y_rutas_protegidas() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = nas()
        .args(["--json", "helper", "files-delete"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"{json-roto")
        .unwrap();
    let output = child.wait_with_output().expect("wait");
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert_eq!(payload["success"], false);

    let mut child_purge = nas()
        .args(["--json", "helper", "files-delete"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    child_purge
        .stdin
        .take()
        .unwrap()
        .write_all(
            br#"{"action":"purge_trash","trash_id":"../escape","auth_user":"root","auth_password":"x"}"#,
        )
        .unwrap();
    let purge_out = child_purge.wait_with_output().expect("wait");
    assert!(!purge_out.status.success());
    let purge_payload: serde_json::Value = serde_json::from_slice(&purge_out.stderr).expect("json");
    assert_eq!(purge_payload["success"], false);
}

#[test]
fn helper_accounts_rechaza_usuarios_reservados() {
    for reserved in ["root", "nas", "nas-web"] {
        let output = nas()
            .args([
                "--json",
                "helper",
                "accounts",
                "create-user",
                reserved,
                "Cuenta Reservada",
                "ClaveSegura1!",
            ])
            .output()
            .expect("ejecuta");
        assert!(!output.status.success());
        let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
        assert_eq!(payload["success"], false);
        assert!(payload["error"]
            .as_str()
            .unwrap()
            .contains("inválido o reservado"));
    }
}

#[test]
fn helper_accounts_rechaza_contrasena_con_salto_de_linea() {
    use std::io::Write;
    use std::process::Stdio;

    let output = nas()
        .args([
            "--json",
            "helper",
            "accounts",
            "create-user",
            "operador_prueba",
            "Prueba",
            "Clave123\nroot:hack",
        ])
        .output()
        .expect("ejecuta");
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert_eq!(payload["success"], false);
    assert!(payload["error"]
        .as_str()
        .unwrap()
        .contains("caracteres de control"));

    let mut child = nas()
        .args([
            "--json",
            "helper",
            "accounts",
            "create-user",
            "operador_prueba",
            "Prueba",
            "-",
            "0",
            "0",
            "1",
            "",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"Clave123\nroot:hack\n")
        .unwrap();
    let stdin_out = child.wait_with_output().expect("wait");
    assert!(!stdin_out.status.success());
    let stdin_payload: serde_json::Value =
        serde_json::from_slice(&stdin_out.stderr).expect("json stdin");
    assert_eq!(stdin_payload["success"], false);
    assert!(stdin_payload["error"]
        .as_str()
        .unwrap()
        .contains("caracteres de control"));
}

#[test]
fn helper_accounts_create_group_valida_prefijo_grp() {
    let output = nas()
        .args(["--json", "helper", "accounts", "create-group", "sinprefijo"])
        .output()
        .expect("ejecuta");
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert_eq!(payload["success"], false);
    assert!(payload["error"]
        .as_str()
        .unwrap()
        .contains("grupo inválido"));
}

#[test]
fn helper_backup_manage_rechaza_id_invalido() {
    let output = nas()
        .args(["--json", "helper", "backup-manage", "install", "../escape"])
        .output()
        .expect("ejecuta");
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert_eq!(payload["success"], false);
    assert!(payload["error"].as_str().unwrap().contains("inválido"));
}

#[test]
fn helper_backup_manage_install_spec_rechaza_json_e_id_invalidos() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = nas()
        .args(["--json", "helper", "backup-manage", "install-spec"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"{\"id\":\"../escape\",\"proto\":\"local\",\"path\":\"/tmp\",\"cron\":\"0 2 * * *\",\"retention\":5}\n")
        .unwrap();
    let output = child.wait_with_output().expect("wait");
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert_eq!(payload["success"], false);
    assert!(payload["error"].as_str().unwrap().contains("identificador"));

    let mut bad_json = nas()
        .args(["--json", "helper", "backup-manage", "install-spec"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    bad_json
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"{no-es-json}\n")
        .unwrap();
    let bad_out = bad_json.wait_with_output().expect("wait");
    assert!(!bad_out.status.success());
    let bad_payload: serde_json::Value = serde_json::from_slice(&bad_out.stderr).expect("json");
    assert_eq!(bad_payload["success"], false);
    assert!(bad_payload["error"].as_str().unwrap().contains("JSON"));
}

#[test]
fn helper_storage_apply_exige_confirmacion() {
    let output = nas()
        .args([
            "--json",
            "helper",
            "storage-apply",
            "format",
            "no-confirmo",
            "/dev/sdb",
        ])
        .output()
        .expect("ejecuta");
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert_eq!(payload["success"], false);
    assert!(payload["error"]
        .as_str()
        .unwrap()
        .contains("confirmación requerida"));
}

#[test]
fn helper_terminal_rechaza_geometria_invalida() {
    let output = nas()
        .args([
            "--json", "helper", "terminal", "-u", "admin", "start", "5", "5",
        ])
        .output()
        .expect("ejecuta");
    assert!(!output.status.success());
}

#[test]
fn helper_terminal_raw_enter_acepta_alias_y_subcomando() {
    let output = nas()
        .args([
            "--json",
            "helper",
            "terminal",
            "-u",
            "root",
            "raw_enter",
            "echo test",
        ])
        .output()
        .expect("ejecuta");
    assert_ne!(output.status.code(), Some(2));
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert!(payload["error"]
        .as_str()
        .unwrap()
        .contains("inválido o reservado"));
}

#[test]
fn helper_storage_apply_aliases_reconocidos() {
    let output = nas()
        .args([
            "--json",
            "helper",
            "storage-apply",
            "wipe_disk",
            "no-confirmo",
            "/dev/sdb",
        ])
        .output()
        .expect("ejecuta");
    assert_ne!(output.status.code(), Some(2));
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert!(payload["error"]
        .as_str()
        .unwrap()
        .contains("confirmación textual requerida"));
}

#[test]
fn helper_backup_manage_aliases_reconocidos() {
    let output = nas()
        .args([
            "--json",
            "helper",
            "backup-manage",
            "test_cifs",
            "10.10.1.50",
            "share",
            "user",
        ])
        .output()
        .expect("ejecuta");
    assert_ne!(output.status.code(), Some(2));
}

#[test]
fn helper_backup_manage_rechaza_secretos_en_argv() {
    for args in [
        vec![
            "--json",
            "helper",
            "backup-manage",
            "test-cifs",
            "10.10.1.50",
            "share",
            "user",
            "--password",
            "Secreto123",
        ],
        vec![
            "--json",
            "helper",
            "backup-manage",
            "test-ssh",
            "10.10.1.50",
            "22",
            "user",
            "--password",
            "Secreto123",
        ],
        vec![
            "--json",
            "helper",
            "backup-manage",
            "write-cred",
            "srv1",
            "--content",
            "password=Secreto",
        ],
    ] {
        let output = nas().args(&args).output().expect("ejecuta");
        assert!(!output.status.success(), "debió rechazar {:?}", args);
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            combined.contains("stdin"),
            "se esperaba mensaje exigiendo stdin para {:?}, obtenido: {combined}",
            args
        );
    }
}

#[test]
fn helper_accounts_aliases_reconocidos() {
    let output = nas()
        .args([
            "--json",
            "helper",
            "accounts",
            "create_user",
            "root",
            "Root User",
            "123456",
        ])
        .output()
        .expect("ejecuta");
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert_eq!(payload["success"], false);
    assert!(payload["error"]
        .as_str()
        .unwrap()
        .contains("inválido o reservado"));
}

#[test]
fn helper_purge_recycle_valida_o_ejecuta() {
    let dir = std::env::temp_dir().join(format!("nas-cli-purge-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let output = nas()
        .env("NAS_DATA_ROOT", &dir)
        .args(["--json", "helper", "purge-recycle", "--days", "15"])
        .output()
        .expect("ejecuta");
    let _ = std::fs::remove_dir_all(&dir);
    let text = if !output.stderr.is_empty() {
        String::from_utf8_lossy(&output.stderr).to_string()
    } else {
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    let payload: serde_json::Value = serde_json::from_str(&text).expect("debe ser salida JSON");
    assert!(payload.get("success").is_some());
}

#[test]
fn helper_storage_apply_smart_y_write_cache_validan_dispositivo() {
    for sub in ["smart-health", "write-cache-status"] {
        let bad = nas()
            .args(["--json", "helper", "storage-apply", sub, "/etc/passwd"])
            .output()
            .expect("ejecuta");
        assert!(
            !bad.status.success(),
            "{sub} debe rechazar rutas ajenas a /dev"
        );
    }
}

#[test]
fn helper_backup_manage_freeze_rechaza_id_invalido() {
    let output = nas()
        .args(["--json", "helper", "backup-manage", "freeze", "id invalido"])
        .output()
        .expect("ejecuta");
    assert!(!output.status.success());
}

#[test]
fn deploy_rechaza_contrasena_vacia_y_roles_invalidos() {
    let bad_role = nas()
        .args([
            "--json",
            "deploy",
            "plan",
            "--disk",
            "/dev/sdb",
            "--workgroup",
            "TEAM",
            "--netbios",
            "SRV",
            "--admin",
            "admin",
            "--role",
            "INVENTADO",
        ])
        .output()
        .expect("ejecuta");
    assert!(!bad_role.status.success());

    let bad_fs = nas()
        .args([
            "deploy",
            "plan",
            "--disk",
            "/dev/sdb",
            "--workgroup",
            "TEAM",
            "--netbios",
            "SRV",
            "--admin",
            "admin",
            "--ext4",
            "--btrfs",
        ])
        .output()
        .expect("ejecuta");
    assert!(!bad_fs.status.success());
}

#[test]
fn uninstall_rechaza_alcance_desconocido_y_deploy_rechaza_disco_so() {
    let bad_scope = nas()
        .args(["uninstall", "--scope", "raiz"])
        .output()
        .expect("ejecuta");
    assert!(!bad_scope.status.success());

    let os_disk = nas()
        .args([
            "deploy",
            "apply",
            "--disk",
            "/dev/nvme0n1",
            "--workgroup",
            "TEAM",
            "--netbios",
            "SRV",
            "--admin",
            "admin",
            "--yes",
            "--format-token",
            "SI-FORMATEAR",
        ])
        .output()
        .expect("ejecuta");
    // Debe abortar sin ejecutar nada por disco del SO o validación, nunca éxito.
    assert!(!os_disk.status.success());
}

#[test]
fn helper_backup_congela_y_restaura_valida_id() {
    // Validaciones de entrada (sin ejecutar nada): IDs inválidos deben abortar
    // antes de tocar el runner o la base de datos.
    let run_bad = nas()
        .args(["--json", "helper"])
        .args(["backup-manage"])
        .args(["run"])
        .args(["../escape"])
        .output()
        .expect("ejecuta");
    assert!(!run_bad.status.success());

    let freeze_bad = nas()
        .args(["--json", "helper", "backup-manage", "freeze", "/etc", "x"])
        .output()
        .expect("ejecuta");
    assert!(!freeze_bad.status.success());
}

#[test]
fn update_verify_artefacto_relativo_resuelve_contra_el_padre_del_manifiesto() {
    use std::fs;
    use std::process::Command;

    // Base de directorios temporales, cada uno en un cwd distinto.
    let dir = std::env::temp_dir().join(format!(
        "nas-verify-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).expect("dir");

    // El artefacto y el manifiesto viven en el mismo subdirectorio; el CLI se
    // ejecuta desde otro working directory (p.ej. el padre).
    let artifact_path = dir.join("nas-probe.tar.gz");
    fs::write(&artifact_path, b"payload").expect("artifact");
    let manifest_path = dir.join("nas-probe.json");
    fs::write(&manifest_path, r#"{"version":"0.1.probe","commit":"x","artifact":"nas-probe.tar.gz","sha256":"AA","published_at":"2026-01-01T00:00:00Z","signature":null}"#).expect("manifest");

    // El directorio de trabajo del CLI será el PADRE del subdirectorio (~/).
    let cwd = dir.parent().unwrap().to_path_buf();
    let output = Command::new(env!("CARGO_BIN_EXE_nas"))
        .arg("--json")
        .arg("update")
        .arg("verify")
        .arg(&manifest_path)
        .arg("--pubkey")
        .arg("220d56af9dad91eb44fb9a6fa175adc96cc9ffb25b405a2db2e867b2a9153335")
        .current_dir(cwd)
        .output()
        .expect("run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // El error esperado ya no es "No such file or directory" por ruta relativa;
    // es SHA-256 mismatch (esperado porque no pasamos una firma válida), pero
    // importantly: no debe ser "No such file or directory".
    assert!(
        !stdout.contains("No such file or directory"),
        "el CLI debe resolver el nombre del artefacto desde el padre del manifiesto; obtuvo: {stdout}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn security_status_y_harden_dry_run_responden_json() {
    let status_out = nas()
        .args(["--json", "security", "status"])
        .output()
        .expect("security status");
    assert!(status_out.status.success());
    let status_json: serde_json::Value =
        serde_json::from_slice(&status_out.stdout).expect("json status");
    assert_eq!(status_json["success"], true);
    assert!(status_json["data"].get("firewall_active").is_some());

    let harden_out = nas()
        .args(["--json", "security", "harden", "--dry-run"])
        .output()
        .expect("security harden dry-run");
    assert!(harden_out.status.success());
    let harden_json: serde_json::Value =
        serde_json::from_slice(&harden_out.stdout).expect("json harden");
    assert_eq!(harden_json["success"], true);
    assert_eq!(harden_json["data"]["applied"], false);
}

#[test]
fn helper_accounts_rechaza_contrasena_posicional_en_argv() {
    let output = nas()
        .args([
            "--json",
            "helper",
            "accounts",
            "create-user",
            "operador_valido",
            "Operador",
            "ClaveSegura1!",
        ])
        .output()
        .expect("ejecuta");
    assert!(!output.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&output.stderr).expect("json");
    assert_eq!(payload["success"], false);
    assert!(payload["error"].as_str().unwrap().contains("stdin"));
}
