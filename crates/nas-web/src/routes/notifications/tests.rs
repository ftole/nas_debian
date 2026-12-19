use super::sounds::xp_wav_bytes;
use super::*;

#[test]
fn evaluate_storage_y_services_respetan_umbral_y_rol() {
    let overview = StorageOverview {
        path: "/srv/nas".into(),
        filesystem: "btrfs".into(),
        device: Some("/dev/sdb1".into()),
        total_gb: 100.0,
        used_gb: 92.0,
        free_gb: 8.0,
        usage_percent: 92.0,
        is_btrfs: true,
        supports_trim: false,
        device_type: "HDD".into(),
        data_root_on_os_disk: false,
        is_readonly: true,
        pool_devices: vec![],
        data_profile: None,
        metadata_profile: None,
        io_errors_total: 3,
        io_errors_detail: vec![],
    };
    let fstab = FstabAudit {
        healthy: false,
        fixable_count: 1,
        issues: vec![],
    };
    let ups = UpsStatus {
        installed: true,
        configured: true,
        online: false,
        on_battery: true,
        low_battery: true,
        driver: Some("usbhid-ups".into()),
        model: None,
        battery_charge: Some(15),
        runtime_seconds: Some(120),
        load_percent: Some(25),
        min_battery_pct: 30,
        detail: "batería baja".into(),
    };

    let alerts = evaluate_storage_and_ups_alerts(&overview, &fstab, &ups, 1_700_000_000);
    let ids: Vec<&str> = alerts.iter().map(|a| a.id.as_str()).collect();
    assert!(ids.contains(&"storage:readonly"));
    assert!(ids.contains(&"storage:io_errors"));
    assert!(ids.contains(&"storage:space_critical"));
    assert!(ids.contains(&"storage:fstab"));
    assert!(ids.contains(&"ups:low_battery"));
    assert!(alerts.iter().all(|a| a.admin_only));

    let svcs = vec![
        serde_json::json!({ "service": "smbd", "name": "Samba", "active": false }),
        serde_json::json!({ "service": "wsdd2", "name": "WSD", "active": false, "enabled": true }),
        serde_json::json!({ "service": "cron", "name": "Cron", "active": false }),
    ];
    let bkp_svcs = evaluate_service_alerts(&svcs, ServerRole::Backup, 1_700_000_000);
    let bkp_ids: Vec<&str> = bkp_svcs.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(bkp_ids, vec!["service:down:wsdd2", "service:down:cron"]);

    let arch_svcs = evaluate_service_alerts(&svcs, ServerRole::Arquivos, 1_700_000_000);
    assert_eq!(arch_svcs.len(), 3);
}

#[test]
fn collect_backup_alerts_detecta_error_en_log() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("nas-notif-bkp-{}-{nanos}", std::process::id()));
    let _guard = crate::TestDirGuard(root.clone());
    let bkp_dir = root.join("runners");
    let log_dir = root.join("LOGS_BACKUP");
    let hist_dir = root.join("BACKUPS_HISTORICOS");
    std::fs::create_dir_all(&bkp_dir).unwrap();
    std::fs::create_dir_all(&log_dir).unwrap();
    std::fs::create_dir_all(&hist_dir).unwrap();

    let runner_script = format!(
        "#!/bin/bash\nSRC_PATH=\"/datos\"\nDEST_DIR=\"{}\"\nLOG_DIR=\"{}\"\n",
        hist_dir.display(),
        log_dir.display()
    );
    std::fs::write(bkp_dir.join("backup_t1.sh"), runner_script).unwrap();
    std::fs::write(
        log_dir.join("backup_t1.log"),
        "[2026-12-17 08:00:00] [t1] [BACKUP_FAILED] [err] Error de montaje CIFS\n",
    )
    .unwrap();

    let alerts = collect_backup_alerts(&bkp_dir, ServerRole::Backup, 1_700_000_000);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].id, "backup:failed:t1");
    assert_eq!(alerts[0].severity, "danger");
    assert!(!alerts[0].admin_only);
    assert!(!alerts[0].fingerprint.is_empty());
    assert!(!alerts[0].message.contains("[BACKUP_FAILED]"));

    let no_bkp = collect_backup_alerts(&bkp_dir, ServerRole::Arquivos, 1_700_000_000);
    assert!(no_bkp.is_empty());
}

#[test]
fn genera_wav_xp_validos_y_limpia_mensajes() {
    for kind in ["info", "warning", "danger"] {
        let bytes = xp_wav_bytes(kind);
        assert!(bytes.len() > 20_000, "{kind} too small");
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[36..40], b"data");
        let nonzero = bytes[44..].chunks_exact(2).any(|c| c != [0, 0]);
        assert!(nonzero, "{kind} silent");
    }
    assert_eq!(
        humanize_backup_error_line(
            "[2026-12-17 09:00:00] [t1] [BACKUP_FAILED] [err] Error de red CIFS"
        ),
        "No se pudo conectar a la carpeta compartida de origen. Verifica la red y credenciales."
    );
}
