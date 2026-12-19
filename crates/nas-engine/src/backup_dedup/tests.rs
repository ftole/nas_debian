use nas_core::SystemResources;

use super::*;

fn temp_root(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("nas-dedup-{name}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn patch_runner_content_elimina_chmod_aw_y_conserva_chattr_contenedor() {
    let old = r#"#!/bin/bash
if btrfs subvolume show "$FINAL" >/dev/null 2>&1; then btrfs property set "$FINAL" ro true 2>/dev/null || true; fi
chmod -R a-w "$FINAL" 2>/dev/null || true
if cp -al "$FINAL" "$PERM_DEST" 2>/dev/null; then
chmod -R a-w "$PERM_DEST" 2>/dev/null || true
chattr -R +i "$PERM_DEST" 2>/dev/null || true
fi
chattr -R +i "$FINAL" 2>/dev/null || true
"#;
    let patched = patch_runner_content(old);
    assert!(!patched.contains("chmod -R a-w"));
    assert!(!patched.contains("chattr -R +i"));
    assert!(patched.contains("chattr +i \"$FINAL\""));
    assert!(patched.contains("chattr +i \"$PERM_DEST\""));
    assert!(patched.contains("--reflink=always"));
    // Idempotente en segunda pasada.
    assert_eq!(patch_runner_content(&patched), patched);
}

#[test]
fn repair_runners_actualiza_solo_runners_obsoletos_y_valida_sintaxis() {
    let dir = temp_root("runners");
    let old_runner = dir.join("backup_cifs1.sh");
    let new_runner = dir.join("backup_ok.sh");
    fs::write(
        &old_runner,
        "#!/bin/bash\nchmod -R a-w \"$FINAL\" 2>/dev/null || true\nchattr +i \"$FINAL\" 2>/dev/null || true\n",
    )
    .unwrap();
    fs::write(
        &new_runner,
        "#!/bin/bash\nchattr +i \"$FINAL\" 2>/dev/null || true\n",
    )
    .unwrap();

    let runner = Runner::new();
    let rep = repair_runners(&runner, &dir).unwrap();
    assert_eq!(rep.inspected, 2);
    assert_eq!(rep.updated.len(), 1);
    assert_eq!(rep.already_ok, 1);
    assert!(rep.errors.is_empty());

    let rep2 = repair_runners(&runner, &dir).unwrap();
    assert_eq!(rep2.updated.len(), 0);
    assert_eq!(rep2.already_ok, 2);

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn deduplica_snapshots_y_full_preservando_contenido_y_permisos() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let root = temp_root("dedup");
    let hist = root.join("BACKUPS_HISTORICOS");
    let perm = root.join("BACKUPS_PERMANENTES");
    let runner_dir = root.join("bin");
    let lock_dir = root.join("lock");
    let log_dir = root.join("logs");
    fs::create_dir_all(&runner_dir).unwrap();
    fs::create_dir_all(&lock_dir).unwrap();
    fs::create_dir_all(&log_dir).unwrap();

    fs::write(
        runner_dir.join("backup_t1.sh"),
        "#!/bin/bash\nSOURCE_TYPE='cifs'\n",
    )
    .unwrap();

    let s1 = hist.join("t1/snapshot_2026-11-10_020000");
    let s2 = hist.join("t1/snapshot_2026-11-11_020000");
    let full = perm.join("t1/FULL_2026-11-01_020000_MENSUAL");
    let inprog = hist.join("t1/.inprogress_2026-11-12_020000");
    for d in [&s1, &s2, &full, &inprog] {
        fs::create_dir_all(d.join("sub")).unwrap();
    }

    let payload_same = vec![b'A'; 32 * 1024];
    let payload_diff = vec![b'B'; 32 * 1024];
    for p in [
        s1.join("sub/data.bin"),
        s2.join("sub/data.bin"),
        full.join("sub/data.bin"),
        inprog.join("sub/data.bin"),
    ] {
        fs::write(&p, &payload_same).unwrap();
    }
    fs::write(s2.join("sub/only_s2.bin"), &payload_diff).unwrap();

    // Igualar mtime en s1, s2, full (simulando copias idénticas separadas por culpa de chmod a-w).
    let fixed_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for p in [
        s1.join("sub/data.bin"),
        s2.join("sub/data.bin"),
        full.join("sub/data.bin"),
    ] {
        let f = File::options().write(true).open(&p).unwrap();
        f.set_modified(fixed_time).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o555)).unwrap();
    }
    // También marcar directorios como 0555 (resultado de chmod -R a-w).
    fs::set_permissions(s1.join("sub"), fs::Permissions::from_mode(0o555)).unwrap();
    fs::set_permissions(s2.join("sub"), fs::Permissions::from_mode(0o555)).unwrap();
    fs::set_permissions(full.join("sub"), fs::Permissions::from_mode(0o555)).unwrap();

    let opts = DeduplicateOptions {
        roots: vec![BackupRootPair {
            hist_root: hist.clone(),
            perm_root: perm.clone(),
        }],
        runner_dir: runner_dir.clone(),
        lock_dir: lock_dir.clone(),
        log_dir: log_dir.clone(),
        task_filter: None,
        dry_run: true,
        use_flock: true,
    };
    let dry = deduplicate_backups(&Runner::new(), &opts).unwrap();
    assert_eq!(dry.total_hardlinks, 2);
    assert_eq!(dry.total_bytes_reclaimed, 64 * 1024);

    // Verificar que dry-run no modificó inodos ni permisos.
    assert_ne!(
        fs::metadata(s1.join("sub/data.bin")).unwrap().ino(),
        fs::metadata(s2.join("sub/data.bin")).unwrap().ino()
    );
    assert_eq!(
        fs::metadata(s2.join("sub/data.bin"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o555
    );

    let real_opts = DeduplicateOptions {
        dry_run: false,
        ..opts
    };
    let res = deduplicate_backups(&Runner::new(), &real_opts).unwrap();
    assert!(
        res.errors.is_empty(),
        "errores inesperados: {:?}",
        res.errors
    );
    assert_eq!(res.total_hardlinks, 2);
    assert_eq!(res.total_bytes_reclaimed, 64 * 1024);

    // Todos apuntan al mismo inodo canónico (s2, el snapshot más reciente) y conservan contenido y 0777.
    let ino_s2 = fs::metadata(s2.join("sub/data.bin")).unwrap().ino();
    let ino_s1 = fs::metadata(s1.join("sub/data.bin")).unwrap().ino();
    let ino_full = fs::metadata(full.join("sub/data.bin")).unwrap().ino();
    let ino_inprog = fs::metadata(inprog.join("sub/data.bin")).unwrap().ino();
    assert_eq!(ino_s1, ino_s2);
    assert_eq!(ino_full, ino_s2);
    assert_ne!(ino_inprog, ino_s2, ".inprogress_* no debe tocarse");
    assert_eq!(
        fs::metadata(s2.join("sub/data.bin"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o777
    );
    assert_eq!(fs::read(full.join("sub/data.bin")).unwrap(), payload_same);
    assert_eq!(fs::read(s2.join("sub/only_s2.bin")).unwrap(), payload_diff);

    // Segunda ejecución es idempotente (0 nuevos hardlinks).
    let res2 = deduplicate_backups(&Runner::new(), &real_opts).unwrap();
    assert_eq!(res2.total_hardlinks, 0);
    assert_eq!(res2.total_bytes_reclaimed, 0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn migracion_unica_crea_marcador_y_no_se_repite() {
    let root = temp_root("migration");
    let state_dir = root.join("state");
    let runner_dir = root.join("bin");
    let lock_dir = root.join("lock");
    let hist = root.join("BACKUPS_HISTORICOS");
    let perm = root.join("BACKUPS_PERMANENTES");
    fs::create_dir_all(&runner_dir).unwrap();
    fs::create_dir_all(&lock_dir).unwrap();
    fs::create_dir_all(hist.join("t1/snapshot_2026-11-10_020000")).unwrap();

    let opts = MigrationOptions {
        state_dir: state_dir.clone(),
        dedup: DeduplicateOptions {
            roots: vec![BackupRootPair {
                hist_root: hist,
                perm_root: perm,
            }],
            runner_dir,
            lock_dir,
            log_dir: root.join("logs"),
            task_filter: None,
            dry_run: false,
            use_flock: true,
        },
        force: false,
    };

    let first = run_dedup_migration_if_needed(&Runner::new(), &opts).unwrap();
    assert!(!first.already_completed);
    assert!(first.marker_path.is_some());
    assert!(state_dir.join(DEDUP_MIGRATION_MARKER).is_file());

    let second = run_dedup_migration_if_needed(&Runner::new(), &opts).unwrap();
    assert!(second.already_completed);
    assert!(second.dedup.is_none());

    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn ssh_restaura_solo_uw_y_omite_tarea_con_lock_activo() {
    use std::os::unix::fs::PermissionsExt;

    let root = temp_root("ssh-lock");
    let hist = root.join("BACKUPS_HISTORICOS");
    let perm = root.join("BACKUPS_PERMANENTES");
    let runner_dir = root.join("bin");
    let lock_dir = root.join("lock");
    let state_dir = root.join("state");
    fs::create_dir_all(&runner_dir).unwrap();
    fs::create_dir_all(&lock_dir).unwrap();

    fs::write(
        runner_dir.join("backup_srv_ssh.sh"),
        "#!/bin/bash\nSOURCE_TYPE='ssh'\n",
    )
    .unwrap();
    fs::write(
        runner_dir.join("backup_srv_busy.sh"),
        "#!/bin/bash\nSOURCE_TYPE='local'\n",
    )
    .unwrap();

    let ssh_snap = hist.join("srv_ssh/snapshot_2026-11-10_020000");
    fs::create_dir_all(&ssh_snap).unwrap();
    let ssh_file = ssh_snap.join("config.yml");
    fs::write(&ssh_file, b"key: val\n").unwrap();
    fs::set_permissions(&ssh_file, fs::Permissions::from_mode(0o444)).unwrap();

    let busy_snap = hist.join("srv_busy/snapshot_2026-11-10_020000");
    fs::create_dir_all(&busy_snap).unwrap();
    fs::write(busy_snap.join("a.txt"), b"busy").unwrap();

    // Simular respaldo en curso en srv_busy.
    let held_lock = TaskLock::acquire(lock_dir.join("backup_srv_busy.lock")).unwrap();

    let opts = MigrationOptions {
        state_dir: state_dir.clone(),
        dedup: DeduplicateOptions {
            roots: vec![BackupRootPair {
                hist_root: hist,
                perm_root: perm,
            }],
            runner_dir,
            lock_dir,
            log_dir: root.join("logs"),
            task_filter: None,
            dry_run: false,
            use_flock: true,
        },
        force: false,
    };

    let rep = run_dedup_migration_if_needed(&Runner::new(), &opts).unwrap();
    assert!(
        rep.marker_path.is_none(),
        "no debe sellar migración mientras haya una tarea omitida por lock"
    );
    let dedup = rep.dedup.unwrap();
    assert_eq!(dedup.tasks_skipped, 1);

    // SSH debe restaurar u+w (0444 -> 0644), nunca 0666/0777.
    let mode = fs::metadata(&ssh_file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o644);

    drop(held_lock);

    // Al liberar el lock, la siguiente pasada completa todo y escribe el marcador.
    let rep2 = run_dedup_migration_if_needed(&Runner::new(), &opts).unwrap();
    assert!(rep2.marker_path.is_some());
    assert_eq!(rep2.dedup.unwrap().tasks_skipped, 0);

    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn rsync_link_dest_vuelve_a_deduplicar_tras_reparar_snapshot_aw() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let root = temp_root("rsync-verify");
    let src = root.join("src");
    let hist = root.join("BACKUPS_HISTORICOS");
    let perm = root.join("BACKUPS_PERMANENTES");
    let runner_dir = root.join("bin");
    let lock_dir = root.join("lock");
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(hist.join("t1")).unwrap();
    fs::create_dir_all(&perm).unwrap();
    fs::create_dir_all(&runner_dir).unwrap();
    fs::create_dir_all(&lock_dir).unwrap();

    fs::write(
        runner_dir.join("backup_t1.sh"),
        "#!/bin/bash\nSOURCE_TYPE='local'\n",
    )
    .unwrap();
    let src_file = src.join("grande.dat");
    fs::write(&src_file, vec![0x7Au8; 16 * 1024]).unwrap();
    fs::set_permissions(&src_file, fs::Permissions::from_mode(0o644)).unwrap();

    let snap1 = hist.join("t1/snapshot_2026-11-10_020000");
    let snap2 = hist.join("t1/snapshot_2026-11-11_020000");

    let runner = Runner::new();
    let r1 = runner
        .run(&CommandSpec::new("rsync").args([
            "-aAXH",
            "--numeric-ids",
            &format!("{}/", src.display()),
            &format!("{}/", snap1.display()),
        ]))
        .unwrap();
    assert!(r1.is_success(), "rsync snap1 falló: {}", r1.stderr);

    // Simular bug antiguo: chmod a-w en snap1.
    fs::set_permissions(snap1.join("grande.dat"), fs::Permissions::from_mode(0o444)).unwrap();

    // Reparar y deduplicar.
    let opts = DeduplicateOptions {
        roots: vec![BackupRootPair {
            hist_root: hist,
            perm_root: perm,
        }],
        runner_dir,
        lock_dir,
        log_dir: root.join("logs"),
        task_filter: None,
        dry_run: false,
        use_flock: true,
    };
    let rep = deduplicate_backups(&runner, &opts).unwrap();
    assert!(rep.errors.is_empty());

    // Nuevo rsync --link-dest contra snap1 reparado debe crear hardlink (mismo inodo).
    let r2 = runner
        .run(&CommandSpec::new("rsync").args([
            "-aAXH",
            "--numeric-ids",
            "--link-dest",
            &snap1.to_string_lossy(),
            &format!("{}/", src.display()),
            &format!("{}/", snap2.display()),
        ]))
        .unwrap();
    assert!(r2.is_success(), "rsync snap2 falló: {}", r2.stderr);
    assert_eq!(
        fs::metadata(snap1.join("grande.dat")).unwrap().ino(),
        fs::metadata(snap2.join("grande.dat")).unwrap().ino(),
        "rsync --link-dest debe enlazar inodos tras la reparación"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn patch_runner_content_protege_hardlinks_en_retencion() {
    let old = r#"#!/bin/bash
for ((i = 0; i < TO_REMOVE; i++)); do
    OLD="${ALL_SNAPS[$i]}"
    chattr -R -i "$OLD" 2>/dev/null || true
    chmod -R u+w "$OLD" 2>/dev/null || true
    if rm -rf -- "$OLD"; then
        log "retención: eliminado $(basename "$OLD")"
    fi
done
"#;
    let patched = patch_runner_content(old);
    assert!(!patched.contains("chmod -R u+w \"$OLD\""));
    assert!(patched.contains("find \"$OLD\" -type d -exec chmod u+w {} + 2>/dev/null || true"));
    assert_eq!(patch_runner_content(&patched), patched);
}

#[test]
fn parsea_extensiones_filefrag_compartidas() {
    let sample = "\
Filesystem type is: 9123683e
File size of /srv/nas/a.bin is 65536 (64 blocks of 1024 bytes)
 ext:     logical_offset:        physical_offset: length:   expected: flags:
   0:        0..      63:   12345678..  12345741:     64:             last,shared,eof
/srv/nas/a.bin: 1 extent found
";
    let exts = parse_filefrag_extents(sample).expect("extents");
    assert_eq!(exts.len(), 1);
    assert_eq!(exts[0].0, "0..      63");
    assert_eq!(exts[0].1, "12345678..  12345741");
    assert_eq!(exts[0].2, "64");
    assert!(exts[0].3);

    let inline = "\
Filesystem type is: 9123683e
 ext:     logical_offset:        physical_offset: length:   expected: flags:
   0:        0..       0:          0..         0:      1:             last,inline,eof
";
    assert!(parse_filefrag_extents(inline).is_none());
}

#[cfg(unix)]
#[test]
fn marcador_de_migracion_tiene_permisos_legibles() {
    use std::os::unix::fs::PermissionsExt;

    let root = temp_root("marker-perms");
    let state_dir = root.join("state");
    let runner_dir = root.join("bin");
    let lock_dir = root.join("lock");
    let hist_root = root.join("hist");
    let perm_root = root.join("perm");
    fs::create_dir_all(&runner_dir).unwrap();
    fs::create_dir_all(&lock_dir).unwrap();
    fs::create_dir_all(&hist_root).unwrap();
    fs::create_dir_all(&perm_root).unwrap();

    let opts = MigrationOptions {
        state_dir: state_dir.clone(),
        dedup: DeduplicateOptions {
            roots: vec![BackupRootPair {
                hist_root,
                perm_root,
            }],
            runner_dir,
            lock_dir,
            log_dir: root.join("logs"),
            task_filter: None,
            dry_run: false,
            use_flock: true,
        },
        force: false,
    };
    let rep = run_dedup_migration_if_needed(&Runner::new(), &opts).unwrap();
    let marker_path = PathBuf::from(rep.marker_path.expect("marcador"));
    let parent_mode = fs::metadata(marker_path.parent().unwrap())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    let file_mode = fs::metadata(&marker_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(parent_mode, 0o755);
    assert_eq!(file_mode, 0o644);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn dedup_throttle_pausa_segun_presion_e_intervalo() {
    use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
    use std::sync::Arc;

    let mode = Arc::new(AtomicU8::new(0));
    let probes = Arc::new(AtomicUsize::new(0));
    let mode_clone = Arc::clone(&mode);
    let probes_clone = Arc::clone(&probes);

    let mut throttle = DedupThrottle::new(4, Duration::from_secs(60), move || {
        probes_clone.fetch_add(1, Ordering::Relaxed);
        match mode_clone.load(Ordering::Relaxed) {
            1 => (MemoryPressure::Elevated, true),
            2 => (MemoryPressure::Critical, true),
            _ => (MemoryPressure::Normal, false),
        }
    });

    let mut slept = Vec::new();
    for _ in 0..3 {
        assert_eq!(
            throttle.tick_with_sleep(1, |d| slept.push(d)),
            PressureAction::Continue
        );
    }
    assert_eq!(probes.load(Ordering::Relaxed), 0);

    // 4a operación dispara verificación con presión Normal -> sin pausa.
    assert_eq!(
        throttle.tick_with_sleep(1, |d| slept.push(d)),
        PressureAction::Continue
    );
    assert_eq!(probes.load(Ordering::Relaxed), 1);
    assert!(slept.is_empty());

    // Sobrecarga -> pausa corta.
    mode.store(1, Ordering::Relaxed);
    assert_eq!(
        throttle.tick_with_sleep(4, |d| slept.push(d)),
        PressureAction::PauseOverloaded
    );
    assert_eq!(slept, vec![THROTTLE_PAUSE_OVERLOADED]);

    // Presión crítica -> pausa mayor.
    mode.store(2, Ordering::Relaxed);
    assert_eq!(
        throttle.tick_with_sleep(4, |d| slept.push(d)),
        PressureAction::PauseCritical
    );
    assert_eq!(
        slept,
        vec![THROTTLE_PAUSE_OVERLOADED, THROTTLE_PAUSE_CRITICAL]
    );

    // Intervalo vencido también dispara aunque ops < check_every_ops.
    let mut time_throttle =
        DedupThrottle::new(10_000, Duration::ZERO, || (MemoryPressure::Critical, true));
    let mut time_slept = Vec::new();
    assert_eq!(
        time_throttle.tick_with_sleep(1, |d| time_slept.push(d)),
        PressureAction::PauseCritical
    );
    assert_eq!(time_slept, vec![THROTTLE_PAUSE_CRITICAL]);
}

#[cfg(unix)]
#[test]
fn regulacion_intra_tarea_ejecuta_sondeos_periodicos_dentro_de_una_sola_tarea() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let root = temp_root("intra-throttle");
    let hist = root.join("BACKUPS_HISTORICOS");
    let perm = root.join("BACKUPS_PERMANENTES");
    let runner_dir = root.join("bin");
    let lock_dir = root.join("lock");
    let log_dir = root.join("logs");
    fs::create_dir_all(&runner_dir).unwrap();
    fs::create_dir_all(&lock_dir).unwrap();
    fs::create_dir_all(&log_dir).unwrap();

    let s1 = hist.join("t1/snapshot_2026-11-10_020000");
    let s2 = hist.join("t1/snapshot_2026-11-11_020000");
    fs::create_dir_all(&s1).unwrap();
    fs::create_dir_all(&s2).unwrap();

    let fixed_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for i in 0..300 {
        let content = format!("archivo-duplicado-{i:04}-datos-para-hashing");
        for dir in [&s1, &s2] {
            let p = dir.join(format!("f_{i:04}.txt"));
            fs::write(&p, content.as_bytes()).unwrap();
            let f = File::options().write(true).open(&p).unwrap();
            f.set_modified(fixed_time).unwrap();
        }
    }

    let pair = BackupRootPair {
        hist_root: hist,
        perm_root: perm,
    };
    let opts = DeduplicateOptions {
        roots: vec![pair.clone()],
        runner_dir,
        lock_dir,
        log_dir,
        task_filter: None,
        dry_run: false,
        use_flock: true,
    };

    let probes = Arc::new(AtomicUsize::new(0));
    let probes_clone = Arc::clone(&probes);
    let mut throttle = DedupThrottle::new(THROTTLE_CHECK_OPS, THROTTLE_CHECK_INTERVAL, move || {
        probes_clone.fetch_add(1, Ordering::Relaxed);
        (MemoryPressure::Critical, true)
    });

    let summary = deduplicate_task_with_throttle(&Runner::new(), &pair, "t1", &opts, &mut throttle);
    assert!(summary.errors.is_empty(), "errores: {:?}", summary.errors);
    assert_eq!(summary.files_scanned, 600);
    assert_eq!(summary.hardlinks_created, 300);
    assert!(
        probes.load(Ordering::Relaxed) >= 3,
        "se esperaban múltiples sondeos intra-tarea, hubo {}",
        probes.load(Ordering::Relaxed)
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sha256_file_regula_durante_lectura_de_archivo_grande() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let root = temp_root("sha-throttle");
    let file_path = root.join("grande.bin");
    // > 16 MiB para cruzar THROTTLE_SHA_CHUNK_OPS (256 bloques de 64 KiB).
    let payload = vec![0x5Au8; (THROTTLE_SHA_CHUNK_OPS + 8) * 64 * 1024];
    fs::write(&file_path, &payload).unwrap();

    let mut hasher = Sha256::new();
    hasher.update(&payload);
    let expected: [u8; 32] = hasher.finalize().into();

    let probes = Arc::new(AtomicUsize::new(0));
    let probes_clone = Arc::clone(&probes);
    let mut throttle = DedupThrottle::new(1, Duration::ZERO, move || {
        probes_clone.fetch_add(1, Ordering::Relaxed);
        (MemoryPressure::Critical, true)
    });

    let (digest, saw_critical) = sha256_file(&file_path, &mut throttle).unwrap();
    assert_eq!(digest, expected);
    assert!(saw_critical);
    assert!(probes.load(Ordering::Relaxed) >= 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn patch_runner_content_normaliza_cifs_file_mode_0777() {
    let old = "#!/bin/bash\nmount -t cifs \"//$SRC_IP/$SRC_SHARE\" \"$MOUNT\" -o \"credentials=$CRED,ro,iocharset=utf8,vers=3.1.1,noserverino,cache=none,soft,nobrl,file_mode=0755,dir_mode=0755\" 2>> \"$LOG\"\n";
    let patched = patch_runner_content(old);
    assert!(patched.contains("file_mode=0777,dir_mode=0777"));
    assert!(!patched.contains("file_mode=0755"));
    assert_eq!(patch_runner_content(&patched), patched);

    let legacy_no_mode = "#!/bin/bash\nmount -t cifs \"//$SRC_IP/$SRC_SHARE\" \"$MOUNT\" -o \"credentials=$CRED,ro,iocharset=utf8,vers=3.1.1,noserverino,cache=none,soft,nobrl\" 2>> \"$LOG\"\n";
    let patched2 = patch_runner_content(legacy_no_mode);
    assert!(patched2.contains(",nobrl,file_mode=0777,dir_mode=0777\""));
    assert_eq!(patch_runner_content(&patched2), patched2);
}

#[test]
fn repair_runners_actualiza_runner_legado_completo_con_watchdog_y_pool() {
    let dir = temp_root("upgrade-managed-runner");
    let legacy = "\
#!/bin/bash
set -euo pipefail
TASK='didi'
SOURCE_TYPE='cifs'
SRC_IP='didi.local'
SRC_SHARE='DIDI'
SRC_PATH=''
SRC_USER=''
SRC_PORT=22
RETENTION=30
AUTO_PERMANENT=true
DEST_ROOT='/srv/nas/BACKUPS_HISTORICOS'
LOG_DIR='/srv/nas/LOGS_BACKUP'
CRED_FILE='/etc/backup-credentials/didi.cred'
KEY_FILE=''
BKP_DIR=\"${BKP_DIR:-$DEST_ROOT/$TASK}\"
update_progress() { :; }
rsync -aAXH -- \"$SRC\" \"$STAGE\"
";
    let path = dir.join("backup_didi.sh");
    fs::write(&path, legacy).unwrap();

    let runner = Runner::new();
    let rep1 = repair_runners(&runner, &dir).unwrap();
    assert_eq!(rep1.updated.len(), 1);
    assert!(rep1.errors.is_empty(), "errores: {:?}", rep1.errors);

    let upgraded = fs::read_to_string(&path).unwrap();
    assert!(upgraded.contains("TASK='didi'"));
    assert!(upgraded.contains("SRC_USER=''"));
    assert!(upgraded.contains("CRED_FILE='/etc/backup-credentials/didi.cred'"));
    assert!(upgraded.contains("nas-pool-"));
    assert!(upgraded.contains("check_volume_space"));
    assert!(upgraded.contains("SPACE_WATCHDOG_PID"));
    assert!(upgraded.contains("file_mode=0777,dir_mode=0777"));

    let rep2 = repair_runners(&runner, &dir).unwrap();
    assert_eq!(rep2.updated.len(), 0);
    assert_eq!(rep2.already_ok, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn deduplica_cifs_0755_y_0777_y_prepara_link_dest() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let root = temp_root("cifs-mode-unify");
    let hist = root.join("BACKUPS_HISTORICOS");
    let perm = root.join("BACKUPS_PERMANENTES");
    let runner_dir = root.join("bin");
    let lock_dir = root.join("lock");
    let log_dir = root.join("logs");
    let cifs_src = root.join("cifs_src");
    fs::create_dir_all(&runner_dir).unwrap();
    fs::create_dir_all(&lock_dir).unwrap();
    fs::create_dir_all(&log_dir).unwrap();
    fs::create_dir_all(&cifs_src).unwrap();

    fs::write(
        runner_dir.join("backup_didi_cifs.sh"),
        "#!/bin/bash\nSOURCE_TYPE='cifs'\n",
    )
    .unwrap();

    let s_old = hist.join("didi_cifs/snapshot_2026-11-04_230001");
    let s_new = hist.join("didi_cifs/snapshot_2026-11-17_230001");
    let s_next = hist.join("didi_cifs/snapshot_2026-11-18_230001");
    fs::create_dir_all(&s_old).unwrap();
    fs::create_dir_all(&s_new).unwrap();

    let payload = vec![0x42u8; 24 * 1024];
    let fixed_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_123);

    for p in [
        s_old.join("reporte.xlsx"),
        s_new.join("reporte.xlsx"),
        cifs_src.join("reporte.xlsx"),
    ] {
        fs::write(&p, &payload).unwrap();
        let f = File::options().write(true).open(&p).unwrap();
        f.set_modified(fixed_time).unwrap();
    }
    // Simular snapshots antiguos 0755 vs recientes 0555/0777 y montaje CIFS 0777.
    fs::set_permissions(&s_old, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(
        s_old.join("reporte.xlsx"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::set_permissions(&s_new, fs::Permissions::from_mode(0o777)).unwrap();
    fs::set_permissions(
        s_new.join("reporte.xlsx"),
        fs::Permissions::from_mode(0o777),
    )
    .unwrap();
    fs::set_permissions(
        cifs_src.join("reporte.xlsx"),
        fs::Permissions::from_mode(0o777),
    )
    .unwrap();

    let opts = DeduplicateOptions {
        roots: vec![BackupRootPair {
            hist_root: hist,
            perm_root: perm,
        }],
        runner_dir,
        lock_dir,
        log_dir,
        task_filter: None,
        dry_run: true,
        use_flock: true,
    };

    let dry = deduplicate_backups(&Runner::new(), &opts).unwrap();
    assert_eq!(dry.total_hardlinks, 1);
    assert_eq!(dry.total_bytes_reclaimed, 24 * 1024);

    let real = deduplicate_backups(
        &Runner::new(),
        &DeduplicateOptions {
            dry_run: false,
            ..opts
        },
    )
    .unwrap();
    assert!(real.errors.is_empty(), "errores: {:?}", real.errors);
    assert_eq!(real.total_hardlinks, 1);
    assert_eq!(
        fs::metadata(s_old.join("reporte.xlsx")).unwrap().ino(),
        fs::metadata(s_new.join("reporte.xlsx")).unwrap().ino()
    );
    assert_eq!(
        fs::metadata(s_old.join("reporte.xlsx"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o777
    );

    // El siguiente rsync --link-dest con file_mode=0777 contra s_new debe crear hardlink (sin copiar).
    let r = Runner::new()
        .run(&CommandSpec::new("rsync").args([
            "-aAXH",
            "--numeric-ids",
            "--link-dest",
            &s_new.to_string_lossy(),
            &format!("{}/", cifs_src.display()),
            &format!("{}/", s_next.display()),
        ]))
        .unwrap();
    assert!(r.is_success(), "rsync falló: {}", r.stderr);
    assert_eq!(
        fs::metadata(s_next.join("reporte.xlsx")).unwrap().ino(),
        fs::metadata(s_new.join("reporte.xlsx")).unwrap().ino(),
        "rsync --link-dest debe compartir inodo tras normalizar 0755 -> 0777"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn probe_considera_io_psi_y_particionado_acota_ram_sin_perder_hardlinks() {
    let io_high = SystemResources::from_snapshot(4, None, 4096, 3072, None, 0.2, 0.0, 0.0, 30.0);
    assert_eq!(
        pressure_probe_from_resources(&io_high),
        (MemoryPressure::Normal, true)
    );
    let io_crit = SystemResources::from_snapshot(4, None, 4096, 3072, None, 0.2, 0.0, 0.0, 55.0);
    assert_eq!(
        pressure_probe_from_resources(&io_crit),
        (MemoryPressure::Critical, true)
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let root = temp_root("partitioned-parallel");
        let hist = root.join("BACKUPS_HISTORICOS");
        let perm = root.join("BACKUPS_PERMANENTES");
        let runner_dir = root.join("bin");
        let lock_dir = root.join("lock");
        let log_dir = root.join("logs");
        fs::create_dir_all(&runner_dir).unwrap();
        fs::create_dir_all(&lock_dir).unwrap();
        fs::create_dir_all(&log_dir).unwrap();

        let s1 = hist.join("t_part/snapshot_2026-11-10_020000");
        let s2 = hist.join("t_part/snapshot_2026-11-11_020000");
        fs::create_dir_all(&s1).unwrap();
        fs::create_dir_all(&s2).unwrap();

        let fixed_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_555);
        for i in 0..24u32 {
            let data = vec![b'X' + (i % 12) as u8; 4096 + (i as usize * 17)];
            for dir in [&s1, &s2] {
                let p = dir.join(format!("item_{i:02}.bin"));
                fs::write(&p, &data).unwrap();
                let f = File::options().write(true).open(&p).unwrap();
                f.set_modified(fixed_time).unwrap();
            }
        }

        let pair = BackupRootPair {
            hist_root: hist,
            perm_root: perm,
        };
        let opts = DeduplicateOptions {
            roots: vec![pair.clone()],
            runner_dir,
            lock_dir,
            log_dir,
            task_filter: None,
            dry_run: false,
            use_flock: true,
        };

        let mut throttle = DedupThrottle::new(100, Duration::from_secs(60), || {
            (MemoryPressure::Normal, false)
        });
        // Con techo agresivo (max_records_in_ram = 6) y 4 workers en SSD simulado.
        let summary =
            deduplicate_task_inner(&Runner::new(), &pair, "t_part", &opts, &mut throttle, 6, 4);
        assert!(summary.errors.is_empty(), "errores: {:?}", summary.errors);
        assert_eq!(summary.files_scanned, 48);
        assert_eq!(summary.hardlinks_created, 24);
        for i in 0..24u32 {
            assert_eq!(
                fs::metadata(s1.join(format!("item_{i:02}.bin")))
                    .unwrap()
                    .ino(),
                fs::metadata(s2.join(format!("item_{i:02}.bin")))
                    .unwrap()
                    .ino()
            );
        }

        let _ = fs::remove_dir_all(&root);
    }
}

#[test]
fn detecta_inmutabilidad_lsattr_y_genera_limites_systemd_migracion() {
    assert!(parse_lsattr_has_immutable(
        "----i---------e------- /srv/nas/BACKUPS_HISTORICOS/t1/snapshot_1/a.bin\n"
    ));
    assert!(!parse_lsattr_has_immutable(
        "--------------e------- /srv/nas/BACKUPS_HISTORICOS/t1/snapshot_1/a.bin\n"
    ));

    let args = migration_systemd_run_args("/usr/local/bin/nas");
    assert!(args.iter().any(|a| a.starts_with("MemoryHigh=")));
    assert!(args.iter().any(|a| a.starts_with("MemoryMax=")));
    assert!(args.iter().any(|a| a == "IOWeight=10"));
    assert!(args.iter().any(|a| a == "TasksMax=64"));
}

#[test]
fn guarda_de_proteccion_persiste_y_limpia_en_drop() {
    let dir = std::env::temp_dir().join(format!(
        "nas_dedup_guard_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).expect("mkdir");
    let snap = dir.join("snapshot_1");
    fs::create_dir_all(&snap).expect("mkdir snap");

    let runner = Runner::new();
    {
        let mut guard = ContainerProtectionGuard::new(&runner, &dir, true);
        guard.record_container(snap.clone());
        guard.record_ro_subvol(snap.clone());
        assert!(guard_state_path(&dir).is_file());
    }
    // Al salir de ámbito (`Drop`), el marcador transitorio se limpia tras restaurar protección.
    assert!(!guard_state_path(&dir).exists());

    // Simular estado dejado por corte eléctrico y recuperarlo en arranque posterior.
    let orphan = DedupProtectionState {
        ro_subvols: vec![snap.clone()],
        containers: vec![snap],
    };
    fs::write(
        guard_state_path(&dir),
        serde_json::to_string(&orphan).expect("json"),
    )
    .expect("write orphan");
    recover_interrupted_dedup_guard(&Runner::new(), &dir);
    assert!(!guard_state_path(&dir).exists());

    let _ = fs::remove_dir_all(&dir);
}
