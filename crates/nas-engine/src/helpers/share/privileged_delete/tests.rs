use std::time::{SystemTime, UNIX_EPOCH};

use super::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[test]
fn parse_shadow_entry_y_validacion_de_usuario() {
    assert!(is_valid_os_username("root"));
    assert!(is_valid_os_username("admin_01"));
    assert!(!is_valid_os_username(""));
    assert!(!is_valid_os_username("Root"));
    assert!(!is_valid_os_username("../root"));

    let shadow = "root:$y$j9T$abc$def:19000:0:99999:7:::\nnobody:*:19000:0:99999:7:::\nexp:$y$x:19000:0:99999:7::10:\n";
    assert_eq!(
        parse_shadow_entry(shadow, "root"),
        Some(("$y$j9T$abc$def".to_string(), None))
    );
    assert_eq!(
        parse_shadow_entry(shadow, "nobody"),
        Some(("*".to_string(), None))
    );
    assert_eq!(
        parse_shadow_entry(shadow, "exp"),
        Some(("$y$x".to_string(), Some(10)))
    );
}

#[test]
fn sudo_list_grants_root_all_distingue_privilegios_completos() {
    let full = "User sadmin may run the following commands on host:\n    (ALL : ALL) ALL\n";
    assert!(sudo_list_grants_root_all(full));

    let nopass = "User op may run the following commands:\n    (ALL) NOPASSWD: ALL\n";
    assert!(sudo_list_grants_root_all(nopass));

    let restricted = "User nas-web may run the following commands:\n    (root) NOPASSWD: /usr/bin/smbstatus -b\n";
    assert!(!sudo_list_grants_root_all(restricted));
    assert!(!sudo_list_grants_root_all(
        "User foo is not allowed to run sudo"
    ));
    assert!(!sudo_list_grants_root_all(
        "User foo may run the following commands:\n    (nobody : ALL) ALL\n"
    ));
    assert!(!sudo_list_grants_root_all(
        "User foo may run the following commands:\n    (root) ALL, !/usr/bin/su\n"
    ));
    assert!(sudo_list_grants_root_all(
        "User foo may run the following commands:\n    (root : grp) SETENV: NOPASSWD: ALL\n"
    ));
}

#[cfg(unix)]
#[test]
fn resolve_y_delete_preserva_permisos_padre_y_bloquea_protegidos() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("nas-priv-del-{}-{nanos}", std::process::id()));
    let share = root.join("SISTEMAS");
    let nested = share.join("subcarpeta");
    let outside = std::env::temp_dir().join(format!("nas-priv-out-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir_all(root.join("BACKUPS_HISTORICOS/t1")).unwrap();
    std::fs::create_dir_all(root.join("BACKUPS_PERMANENTES/t1")).unwrap();
    std::fs::create_dir_all(root.join("unidades/u1/BACKUPS_HISTORICOS/t1")).unwrap();
    std::fs::create_dir_all(root.join("unidades/u1/COMPARTIDA")).unwrap();
    std::fs::write(share.join("copiado_error.txt"), b"dato").unwrap();
    std::fs::write(nested.join("archivo.bin"), b"123").unwrap();
    std::fs::write(root.join("BACKUPS_HISTORICOS/t1/err.txt"), b"err").unwrap();
    std::fs::write(root.join("BACKUPS_PERMANENTES/t1/err.txt"), b"err").unwrap();
    std::fs::write(
        root.join("unidades/u1/BACKUPS_HISTORICOS/t1/err.txt"),
        b"err",
    )
    .unwrap();
    std::fs::write(&outside, b"externo").unwrap();
    std::os::unix::fs::symlink(&outside, share.join("enlace_externo")).unwrap();
    std::fs::set_permissions(&share, std::fs::Permissions::from_mode(0o750)).unwrap();

    // Bloqueos obligatorios (raíces de respaldo, logs, papelera y áreas temporales)
    for bad in [
        "BACKUPS_HISTORICOS",
        "BACKUPS_PERMANENTES",
        "LOGS_BACKUP",
        "LOGS_BACKUP/x",
        ".trash",
        ".trash/x",
        ".nas_staging",
        ".nas_staging/x",
        ".tmp_zip",
        ".tmp_zip/x",
        "unidades",
        "unidades/u1",
        "unidades/u1/BACKUPS_HISTORICOS",
        "unidades/u1/BACKUPS_PERMANENTES",
        "unidades/u1/LOGS_BACKUP/x",
        "../etc/passwd",
        "/etc/passwd",
        "SISTEMAS//copiado_error.txt",
        "SISTEMAS/./copiado_error.txt",
    ] {
        assert!(
            resolve_privileged_delete_target(&root, None, bad).is_err(),
            "debe rechazar ruta protegida/inválida: {bad}"
        );
    }
    assert!(resolve_privileged_delete_target(&root, Some("backups"), "").is_err());

    // Permitidos dentro de BACKUPS_HISTORICOS y BACKUPS_PERMANENTES
    assert!(resolve_privileged_delete_target(&root, None, "BACKUPS_HISTORICOS/t1/err.txt").is_ok());
    assert!(
        resolve_privileged_delete_target(&root, None, "BACKUPS_PERMANENTES/t1/err.txt").is_ok()
    );
    assert!(resolve_privileged_delete_target(&root, Some("backups"), "t1/err.txt").is_ok());
    assert!(resolve_privileged_delete_target(
        &root,
        Some("unidades/u1"),
        "BACKUPS_HISTORICOS/t1/err.txt"
    )
    .is_ok());

    // Borrar archivo regular, carpeta y symlink (sin tocar destino externo ni permisos del padre)
    let f_target =
        resolve_privileged_delete_target(&root, None, "SISTEMAS/copiado_error.txt").unwrap();
    delete_validated_target(&f_target).unwrap();
    assert!(!share.join("copiado_error.txt").exists());

    let s_target =
        resolve_privileged_delete_target(&root, None, "SISTEMAS/enlace_externo").unwrap();
    delete_validated_target(&s_target).unwrap();
    assert!(
        outside.exists(),
        "el destino externo del symlink no debe borrarse"
    );

    let d_target = resolve_privileged_delete_target(&root, None, "SISTEMAS/subcarpeta").unwrap();
    delete_validated_target(&d_target).unwrap();
    assert!(!nested.exists());

    let mode_after = std::fs::metadata(&share).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        mode_after, 0o750,
        "no debe alterar permisos del directorio padre"
    );

    // Unidad adicional válida
    std::fs::write(root.join("unidades/u1/COMPARTIDA/err.txt"), b"x").unwrap();
    let u_target =
        resolve_privileged_delete_target(&root, Some("unidades/u1"), "COMPARTIDA/err.txt").unwrap();
    delete_validated_target(&u_target).unwrap();
    assert!(!root.join("unidades/u1/COMPARTIDA/err.txt").exists());

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_file(&outside);
}

#[cfg(unix)]
#[test]
fn ciclo_papelera_privilegiada_en_backups_y_shares() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("nas-priv-trash-{}-{nanos}", std::process::id()));
    let backup_dir = root.join("BACKUPS_HISTORICOS/t1");
    std::fs::create_dir_all(&backup_dir).unwrap();
    std::fs::set_permissions(&backup_dir, std::fs::Permissions::from_mode(0o750)).unwrap();
    std::fs::write(backup_dir.join("err.txt"), b"copia_erronea").unwrap();

    let runner = Runner::new();
    let (base, target, rel) =
        resolve_privileged_target_with_base(&root, Some("backups"), "t1/err.txt").unwrap();
    assert_eq!(rel, "BACKUPS_HISTORICOS/t1/err.txt");

    trash_validated_target(&runner, &base, &target, &rel, "admin").unwrap();
    assert!(!backup_dir.join("err.txt").exists());

    // Debe existir entrada en .trash y metadato con privileged=true
    let meta_dir = base.join(".trash/.meta");
    let meta_entries: Vec<_> = std::fs::read_dir(&meta_dir).unwrap().flatten().collect();
    assert_eq!(meta_entries.len(), 1);
    let id = meta_entries[0].file_name().to_string_lossy().to_string();
    let meta = read_priv_trash_meta(&base, &id).unwrap();
    assert!(meta.privileged);
    assert_eq!(meta.original_path, "BACKUPS_HISTORICOS/t1/err.txt");

    // Restaurar a su ubicación dentro de BACKUPS_HISTORICOS
    restore_privileged_trash_entry(&runner, &root, &base, &id).unwrap();
    assert!(backup_dir.join("err.txt").exists());
    assert_eq!(
        std::fs::metadata(&backup_dir).unwrap().permissions().mode() & 0o777,
        0o750
    );

    // Enviar de nuevo a papelera y purgar
    let (base2, target2, rel2) =
        resolve_privileged_target_with_base(&root, None, "BACKUPS_HISTORICOS/t1/err.txt").unwrap();
    trash_validated_target(&runner, &base2, &target2, &rel2, "admin").unwrap();
    let id2 = std::fs::read_dir(base2.join(".trash/.meta"))
        .unwrap()
        .flatten()
        .next()
        .unwrap()
        .file_name()
        .to_string_lossy()
        .to_string();
    purge_privileged_trash_entry(&runner, &base2, &id2).unwrap();
    assert!(!base2.join(".trash").join(&id2).exists());
    assert!(!base2.join(".trash/.meta").join(&id2).exists());

    // Probar empty_privileged_trash con 2 elementos
    std::fs::write(backup_dir.join("e1.txt"), b"1").unwrap();
    std::fs::write(backup_dir.join("e2.txt"), b"2").unwrap();
    for f in [
        "BACKUPS_HISTORICOS/t1/e1.txt",
        "BACKUPS_HISTORICOS/t1/e2.txt",
    ] {
        let (b, t, r) = resolve_privileged_target_with_base(&root, None, f).unwrap();
        trash_validated_target(&runner, &b, &t, &r, "admin").unwrap();
    }
    let msg = empty_privileged_trash(&runner, &base).unwrap();
    assert!(msg.contains("2 elementos eliminados"));

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn rechaza_symlinks_en_trash_y_meta() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("nas-priv-sym-{}-{nanos}", std::process::id()));
    let outside =
        std::env::temp_dir().join(format!("nas-priv-sym-out-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(root.join("SISTEMAS")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(root.join("SISTEMAS/a.txt"), b"hola").unwrap();
    std::os::unix::fs::symlink(&outside, root.join(".trash")).unwrap();

    let runner = Runner::new();
    let (base, target, rel) =
        resolve_privileged_target_with_base(&root, None, "SISTEMAS/a.txt").unwrap();
    assert!(trash_validated_target(&runner, &base, &target, &rel, "admin").is_err());
    assert!(resolve_privileged_trash_entry(&base, "123_a.txt").is_err());
    assert!(empty_privileged_trash(&runner, &base).is_err());

    // Ahora .trash real, pero .trash/.meta como symlink externo
    std::fs::remove_file(root.join(".trash")).unwrap();
    std::fs::create_dir_all(root.join(".trash")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join(".trash/.meta")).unwrap();
    let rec = PrivTrashMetaRecord {
        original_path: "SISTEMAS/a.txt".into(),
        filename: "a.txt".into(),
        deleted_by: "admin".into(),
        deleted_at: "2026-01-01 00:00:00".into(),
        size_bytes: None,
        privileged: true,
        was_immutable: false,
    };
    assert!(write_privileged_trash_meta(&base, "123_a.txt", &rec).is_err());
    assert!(!outside.join("123_a.txt").exists());

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}

#[test]
fn pam_auth_no_usa_sudo_y_rechaza_credenciales_invalidas() {
    assert!(!PAM_AUTH_SCRIPT.contains("sudo"));
    assert!(!PAM_AUTH_SCRIPT.contains("runuser"));
    assert!(PAM_AUTH_SCRIPT.contains("libpam.so.0"));
    assert!(PAM_AUTH_SCRIPT.contains("pam_authenticate"));
    assert!(PAM_AUTH_SCRIPT.contains("pam_acct_mgmt"));

    let runner = Runner::new();
    assert!(verify_privileged_os_credentials(&runner, "no_existe_nas_pam_test", "").is_err());
    assert!(
        verify_privileged_os_credentials(&runner, "no_existe_nas_pam_test", "ClaveMala123")
            .is_err()
    );
}
