use super::*;

#[test]
fn parsea_lynis_report_dat_correctamente() {
    let sample = "\
# Lynis report
lynis_version=3.1.4
hardening_index=74
tests_executed=228
warning[]=AUTH-9286|Sin expiración de contraseñas|Configurar /etc/login.defs|
warning[]=SSH-7408|Revisar MaxAuthTries|Ajustar sshd_config|
suggestion[]=KRNL-6000|Revisar parámetro kernel|Aplicar sysctl|
";
    let report = parse_lynis_report_dat(sample, 1_700_000_000);
    assert_eq!(report.hardening_index, Some(74));
    assert_eq!(report.lynis_version.as_deref(), Some("3.1.4"));
    assert_eq!(report.tests_executed, Some(228));
    assert_eq!(report.warnings_count, 2);
    assert_eq!(report.suggestions_count, 1);
    assert_eq!(report.warnings[0].test_id, "AUTH-9286");
    assert!(report.warnings[0].message.contains("contraseñas"));
    assert!(report.warnings[0].explanation.is_some());
    assert!(report.summary.contains("Índice de seguridad 74/100"));
}

#[test]
fn parsea_salida_aide_check_limpia_y_con_cambios() {
    let clean = "\
Start timestamp: 2026-12-18 17:00:00
AIDE found NO differences between database and filesystem. Looks okay!!

Total number of entries:      4120
Added entries:                0
Removed entries:              0
Changed entries:              0
";
    let r_clean = parse_aide_check_output(clean, 0, 100);
    assert_eq!(r_clean.status, "clean");
    assert_eq!(r_clean.total_entries, Some(4120));

    let dirty = "\
Total number of entries:      4121
Added entries:                1
Removed entries:              0
Changed entries:              1
added: /etc/cron.d/prueba
changed: /etc/hosts
";
    let r_dirty = parse_aide_check_output(dirty, 5, 200);
    assert_eq!(r_dirty.status, "changes");
    assert_eq!(r_dirty.added, 1);
    assert_eq!(r_dirty.changed, 1);
    assert_eq!(r_dirty.sample_entries.len(), 2);
}

struct TempDirGuard(std::path::PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn auditoria_rapida_nativa_persiste_estado_en_temp() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("nas-sec-audit-test-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let _guard = TempDirGuard(dir.clone());
    let mut paths = NasPaths::from_env();
    paths.state_dir = dir.clone();

    let runner = Runner::new();
    let state = run_quick_audit(&runner, &paths).unwrap();
    assert_eq!(state.last_mode.as_deref(), Some("quick"));
    assert!(state.quick.is_some());
    assert!(state_path(&dir).0.is_file());
}

#[test]
fn detalle_error_aide_recupera_log_cuando_stderr_esta_vacio() {
    const { assert!(AIDE_CMD_TIMEOUT_SECS >= 3600) };
    assert_eq!(
        format_aide_error_detail("fallo directo", "stdout", &[]),
        "fallo directo"
    );
    assert_eq!(
        format_aide_error_detail("  ", "salida stdout", &[]),
        "salida stdout"
    );

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("nas-aide-err-test-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let _guard = TempDirGuard(dir.clone());

    let log_file = dir.join("aideinit.errors");
    std::fs::write(
        &log_file,
        "linea 1\n\naide: received SIGTERM\nremove database_out: /var/lib/aide/aide.db.new\n",
    )
    .unwrap();

    let msg = format_aide_error_detail("", "", &[log_file.as_path()]);
    assert!(msg.contains("aide: received SIGTERM"));
    assert!(msg.contains("remove database_out"));

    let missing = dir.join("no-existe.log");
    assert_eq!(
        format_aide_error_detail("", "", &[missing.as_path()]),
        "revisa /var/log/aide/aideinit.errors"
    );
}
