//! Migración controlada en segundo plano de respaldos permanentes (`BACKUPS_PERMANENTES`) entre unidades.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nas_core::{NasError, NasPaths, NasResult, ResourceBudget};
use nas_exec::{CommandSpec, Runner};
use serde::{Deserialize, Serialize};

use crate::backup_control::valid_id;
use crate::storage::check_path_storage_health;

use super::install::ensure_unit_mounted;
use super::permanent::{delete_permanent_dir, dir_stats, PermanentBackupInfo};

/// Plan previo de migración de respaldos permanentes hacia una unidad destino.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermanentMigrationPlan {
    /// Identificador de la tarea de respaldo.
    pub task_id: String,
    /// Unidad origen (`principal` o nombre de unidad).
    pub source_unit: String,
    /// Ruta origen (`.../BACKUPS_PERMANENTES/<id>`).
    pub source_dir: String,
    /// Unidad destino (`principal` o nombre de unidad).
    pub target_unit: String,
    /// Ruta destino (`.../BACKUPS_PERMANENTES/<id>`).
    pub target_dir: String,
    /// Cantidad de carpetas `FULL_*` detectadas en la unidad origen.
    pub items_count: usize,
    /// Bytes físicos deduplicados estimados en disco para migrar.
    pub physical_bytes: u64,
    /// Tamaño físico legible (`"1.4 GB"`).
    pub physical_formatted: String,
    /// Bytes libres disponibles en el volumen destino.
    pub dest_free_bytes: u64,
    /// Espacio libre legible en el volumen destino.
    pub dest_free_formatted: String,
    /// `true` cuando la unidad destino tiene espacio seguro suficiente.
    pub has_sufficient_space: bool,
    /// Advertencia descriptiva sobre espacio o colisiones en destino.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Nombres `FULL_*` que ya existen en el destino (no se sobrescribirán).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflict_names: Vec<String>,
}

/// Estado persistido de una migración de respaldos permanentes en segundo plano.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermanentMigrationStatus {
    /// Identificador de la tarea.
    pub task_id: String,
    /// Estado actual (`running`, `completed`, `failed`).
    pub state: String,
    /// Unidad origen.
    pub source_unit: String,
    /// Unidad destino.
    pub target_unit: String,
    /// Total de carpetas `FULL_*` detectadas.
    pub total_items: usize,
    /// Carpetas procesadas hasta el momento.
    pub completed_items: usize,
    /// Carpeta `FULL_*` en transferencia actual.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_item: Option<String>,
    /// Copias transferidas y verificadas en destino.
    pub migrated_items: usize,
    /// Copias omitidas por existir ya en destino con el mismo nombre.
    pub skipped_conflicts: usize,
    /// Bytes físicos acumulados transferidos.
    pub bytes_transferred: u64,
    /// Mensaje legible de estado o resultado.
    pub message: String,
    /// Detalle de error en caso de fallo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Marca temporal UNIX de inicio.
    pub started_at: i64,
    /// Marca temporal UNIX de última actualización.
    pub updated_at: i64,
    /// Marca temporal UNIX de finalización (`None` si sigue en curso).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
}

fn normalize_unit_name(unit: &str) -> NasResult<String> {
    let trimmed = unit.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("principal") {
        return Ok("principal".to_string());
    }
    if !crate::storage_ops::valid_name(trimmed) {
        return Err(NasError::Invalid(format!(
            "identificador de unidad inválido: '{trimmed}'"
        )));
    }
    Ok(trimmed.to_string())
}

fn reject_symlink_path(path: &Path) -> NasResult<()> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(NasError::Denied(format!(
                "se rechazó un enlace simbólico en ruta de respaldos permanentes: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn unit_base_dir(data_root: &Path, unit: &str) -> NasResult<PathBuf> {
    let norm = normalize_unit_name(unit)?;
    reject_symlink_path(data_root)?;
    if norm == "principal" {
        return Ok(data_root.to_path_buf());
    }
    let units_dir = data_root.join("unidades");
    reject_symlink_path(&units_dir)?;
    let unit_dir = units_dir.join(&norm);
    reject_symlink_path(&unit_dir)?;
    Ok(unit_dir)
}

fn perm_task_dir_for_unit(data_root: &Path, unit: &str, task_id: &str) -> NasResult<PathBuf> {
    if !valid_id(task_id) {
        return Err(NasError::Invalid(format!(
            "identificador de tarea inválido: '{task_id}'"
        )));
    }
    let base = unit_base_dir(data_root, unit)?;
    let perm_root = base.join("BACKUPS_PERMANENTES");
    reject_symlink_path(&perm_root)?;
    let task_dir = perm_root.join(task_id);
    reject_symlink_path(&task_dir)?;
    Ok(task_dir)
}

fn list_full_dir_names(perm_task_dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(perm_task_dir) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        if let Some(name) = entry.file_name().to_str() {
            if name.starts_with("FULL_") {
                names.push(name.to_string());
            }
        }
    }
    names.sort();
    names
}

fn physical_bytes_for_full_dirs(runner: &Runner, perm_task_dir: &Path, names: &[String]) -> u64 {
    if names.is_empty() {
        return 0;
    }
    let mut args = vec!["-sc".to_string(), "-B1".to_string()];
    for name in names {
        args.push(perm_task_dir.join(name).to_string_lossy().to_string());
    }
    if let Ok(out) = runner.run(
        &CommandSpec::new("du")
            .args(args.iter().map(String::as_str))
            .timeout(Duration::from_secs(60)),
    ) {
        if out.is_success() {
            if let Some(last) = out.stdout.lines().rev().find(|l| !l.trim().is_empty()) {
                if let Some(tok) = last.split_whitespace().next() {
                    if let Ok(bytes) = tok.parse::<u64>() {
                        return bytes;
                    }
                }
            }
        }
    }
    names
        .iter()
        .map(|name| dir_stats(&perm_task_dir.join(name)).1)
        .sum()
}

fn volume_space_bytes(runner: &Runner, dir: &Path) -> Option<(u64, u64)> {
    let mut probe = dir;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    let out = runner
        .run(
            &CommandSpec::new("df")
                .args(["-Pk", &probe.to_string_lossy()])
                .timeout(Duration::from_secs(10)),
        )
        .ok()?;
    if !out.is_success() {
        return None;
    }
    let df = crate::storage::parse_df_full(&out.stdout)?;
    Some((
        df.total_kb.saturating_mul(1024),
        df.available_kb.saturating_mul(1024),
    ))
}

/// Ruta del archivo de estado de migración permanente para una tarea.
pub fn permanent_migration_status_path(state_dir: &Path, task_id: &str) -> PathBuf {
    state_dir
        .join("migrations")
        .join(format!("perm_{task_id}.json"))
}

/// Lee el estado persistido de migración permanente de una tarea.
pub fn read_permanent_migration_status(
    state_dir: &Path,
    task_id: &str,
) -> Option<PermanentMigrationStatus> {
    if !valid_id(task_id) {
        return None;
    }
    let path = permanent_migration_status_path(state_dir, task_id);
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<PermanentMigrationStatus>(&raw).ok()
}

/// Lista todos los estados persistidos de migración permanente en `state_dir/migrations`.
pub fn list_permanent_migration_statuses(state_dir: &Path) -> Vec<PermanentMigrationStatus> {
    let dir = state_dir.join("migrations");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("perm_") && n.ends_with(".json"))
        {
            if let Ok(raw) = std::fs::read_to_string(&p) {
                if let Ok(st) = serde_json::from_str::<PermanentMigrationStatus>(&raw) {
                    out.push(st);
                }
            }
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
    out
}

fn write_status_atomic(state_dir: &Path, status: &PermanentMigrationStatus) {
    let path = permanent_migration_status_path(state_dir, &status.task_id);
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(json) = serde_json::to_string_pretty(status) else {
        return;
    };
    let tmp = parent.join(format!(
        ".perm_{}.tmp.{}.{}",
        status.task_id,
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let Ok(mut f) = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
    else {
        return;
    };
    if f.write_all(json.as_bytes()).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644));
    }
    if std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Busca respaldos permanentes existentes de `task_id` en unidades distintas a `target_unit`.
pub fn inspect_permanent_migration_candidates(
    runner: &Runner,
    data_root: &Path,
    task_id: &str,
    target_unit: &str,
) -> NasResult<Vec<PermanentMigrationPlan>> {
    if !valid_id(task_id) {
        return Err(NasError::Invalid(format!(
            "identificador de tarea inválido: '{task_id}'"
        )));
    }
    let target_unit_norm = normalize_unit_name(target_unit)?;
    let target_task_dir = perm_task_dir_for_unit(data_root, &target_unit_norm, task_id)?;
    let target_base = unit_base_dir(data_root, &target_unit_norm)?;
    let existing_target_names = list_full_dir_names(&target_task_dir);

    let mut units_to_check = vec!["principal".to_string()];
    let units_root = data_root.join("unidades");
    if let Ok(entries) = std::fs::read_dir(&units_root) {
        let mut extra = Vec::new();
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() && !p.is_symlink() {
                if let Some(name) = entry.file_name().to_str() {
                    if crate::storage_ops::valid_name(name) {
                        extra.push(name.to_string());
                    }
                }
            }
        }
        extra.sort();
        units_to_check.extend(extra);
    }

    let (dest_total_bytes, dest_free_bytes) =
        volume_space_bytes(runner, &target_base).unwrap_or((0, 0));
    let dest_free_formatted = crate::parsers::lsblk::format_bytes(dest_free_bytes);

    let mut plans = Vec::new();
    for src_unit in units_to_check {
        if src_unit == target_unit_norm {
            continue;
        }
        let Ok(src_task_dir) = perm_task_dir_for_unit(data_root, &src_unit, task_id) else {
            continue;
        };
        if !src_task_dir.is_dir() {
            continue;
        }
        let full_names = list_full_dir_names(&src_task_dir);
        if full_names.is_empty() {
            continue;
        }
        let physical_bytes = physical_bytes_for_full_dirs(runner, &src_task_dir, &full_names);
        let conflict_names: Vec<String> = full_names
            .iter()
            .filter(|name| existing_target_names.iter().any(|ex| ex == *name))
            .cloned()
            .collect();

        // Exigir que la unidad destino conserve al menos el margen mínimo seguro tras copiar.
        let min_reserve = crate::backup::min_free_bytes_for_volume(dest_total_bytes);
        let has_sufficient_space = if dest_total_bytes == 0 {
            true
        } else {
            dest_free_bytes > physical_bytes.saturating_add(min_reserve)
        };

        let mut warnings = Vec::new();
        if !has_sufficient_space {
            warnings.push(format!(
                "Espacio insuficiente en '{target_unit_norm}': se requieren {} físicos + reserva mínima de seguridad ({}), pero solo hay {} libres.",
                crate::parsers::lsblk::format_bytes(physical_bytes),
                crate::parsers::lsblk::format_bytes(min_reserve),
                dest_free_formatted
            ));
        }
        if !conflict_names.is_empty() {
            warnings.push(format!(
                "El destino ya contiene {} respaldo(s) con el mismo nombre ({}); no se sobrescribirán y permanecerán intactos en el origen.",
                conflict_names.len(),
                conflict_names.join(", ")
            ));
        }

        plans.push(PermanentMigrationPlan {
            task_id: task_id.to_string(),
            source_unit: src_unit,
            source_dir: src_task_dir.to_string_lossy().to_string(),
            target_unit: target_unit_norm.clone(),
            target_dir: target_task_dir.to_string_lossy().to_string(),
            items_count: full_names.len(),
            physical_bytes,
            physical_formatted: crate::parsers::lsblk::format_bytes(physical_bytes),
            dest_free_bytes,
            dest_free_formatted: dest_free_formatted.clone(),
            has_sufficient_space,
            warning: if warnings.is_empty() {
                None
            } else {
                Some(warnings.join(" "))
            },
            conflict_names,
        });
    }

    Ok(plans)
}

fn clean_stale_migrating_dirs(perm_task_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(perm_task_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir()
            && p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(".migrating_"))
        {
            let _ = std::fs::remove_dir_all(&p);
        }
    }
}

fn append_task_log(data_root: &Path, task_id: &str, msg: &str) {
    let log_dir = data_root.join("LOGS_BACKUP");
    let _ = std::fs::create_dir_all(&log_dir);
    let log_path = log_dir.join(format!("backup_{task_id}.log"));
    let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    {
        let _ = writeln!(f, "[{stamp}] [MIGRATE-PERM] {msg}");
    }
}

fn update_stage_freeze_meta(
    stage_dir: &Path,
    task_id: &str,
    folder_name: &str,
    final_dest_dir: &Path,
) {
    let meta_path = stage_dir.join(".freeze_meta.json");
    let final_s = final_dest_dir.to_string_lossy().to_string();
    let mut info = if let Ok(raw) = std::fs::read_to_string(&meta_path) {
        serde_json::from_str::<PermanentBackupInfo>(&raw).ok()
    } else {
        None
    }
    .unwrap_or_else(|| {
        let remainder = folder_name.trim_start_matches("FULL_");
        let parts: Vec<&str> = remainder.split('_').collect();
        let (date, tag) = if parts.len() >= 3 {
            (
                format!("{}_{}", parts[0], parts[1]),
                Some(parts[2..].join("_")),
            )
        } else if parts.len() == 2 {
            (format!("{}_{}", parts[0], parts[1]), None)
        } else {
            (parts.first().unwrap_or(&"desconocida").to_string(), None)
        };
        let (files_count, size_bytes) = dir_stats(stage_dir);
        PermanentBackupInfo {
            task: task_id.to_string(),
            name: folder_name.to_string(),
            path: final_s.clone(),
            date,
            tag,
            size_bytes,
            files_count,
        }
    });
    info.path = final_s;
    if let Ok(json) = serde_json::to_string_pretty(&info) {
        let _ = std::fs::write(meta_path, json);
    }
}

/// Lanza la migración de respaldos permanentes de una tarea en segundo plano (`systemd-run`).
pub fn launch_permanent_migration(
    runner: &Runner,
    paths: &NasPaths,
    task_id: &str,
    source_unit: &str,
    target_unit: &str,
) -> NasResult<String> {
    if !valid_id(task_id) {
        return Err(NasError::Invalid(format!(
            "identificador de tarea inválido: '{task_id}'"
        )));
    }
    let src_unit = normalize_unit_name(source_unit)?;
    let dst_unit = normalize_unit_name(target_unit)?;
    if src_unit == dst_unit {
        return Err(NasError::Invalid(
            "la unidad origen y destino de migración son idénticas".into(),
        ));
    }

    if let Some(existing) = read_permanent_migration_status(&paths.state_dir, task_id) {
        if existing.state == "running" {
            return Err(NasError::Invalid(format!(
                "ya hay una migración permanente en curso para la tarea '{task_id}'"
            )));
        }
    }

    let src_base = unit_base_dir(&paths.data_root, &src_unit)?;
    let dst_base = unit_base_dir(&paths.data_root, &dst_unit)?;
    if paths.data_root == Path::new("/srv/nas") {
        ensure_unit_mounted(runner, &src_base.to_string_lossy())?;
        ensure_unit_mounted(runner, &dst_base.to_string_lossy())?;
    }

    let health = check_path_storage_health(runner, &dst_base);
    if !health.healthy {
        return Err(NasError::Denied(format!(
            "unidad destino no apta para migración: {}",
            health.detail
        )));
    }

    let candidates =
        inspect_permanent_migration_candidates(runner, &paths.data_root, task_id, &dst_unit)?;
    let plan = candidates
        .into_iter()
        .find(|p| p.source_unit == src_unit)
        .ok_or_else(|| {
            NasError::NotFound(format!(
                "no existen respaldos permanentes de '{task_id}' en la unidad '{src_unit}'"
            ))
        })?;
    if !plan.has_sufficient_space {
        return Err(NasError::Invalid(plan.warning.unwrap_or_else(|| {
            "espacio insuficiente en la unidad destino".into()
        })));
    }

    // Probar brevemente que la tarea no esté bloqueada antes de lanzar en segundo plano.
    let lock_path = format!("/var/lock/backup_{task_id}.lock");
    match crate::lock::TaskLock::acquire(&lock_path) {
        Ok(probe_lock) => drop(probe_lock),
        Err(NasError::Denied(msg)) => return Err(NasError::Denied(msg)),
        Err(_) => {}
    }

    let now = chrono::Utc::now().timestamp();
    write_status_atomic(
        &paths.state_dir,
        &PermanentMigrationStatus {
            task_id: task_id.to_string(),
            state: "running".to_string(),
            source_unit: src_unit.clone(),
            target_unit: dst_unit.clone(),
            total_items: plan.items_count,
            completed_items: 0,
            current_item: None,
            migrated_items: 0,
            skipped_conflicts: 0,
            bytes_transferred: 0,
            message: format!(
                "Migrando {} respaldo(s) permanente(s) desde '{src_unit}' hacia '{dst_unit}'...",
                plan.items_count
            ),
            error: None,
            started_at: now,
            updated_at: now,
            finished_at: None,
        },
    );

    if Path::new("/run/systemd/system").exists() && Path::new("/run/systemd/private").exists() {
        let unit_name = format!("nas-perm-migrate-{task_id}");
        let (mem_high_mb, mem_max_mb, io_weight) =
            ResourceBudget::detect().dedup_migration_systemd_limits();
        let args = vec![
            "--quiet".to_string(),
            "--no-block".to_string(),
            "--collect".to_string(),
            format!("--unit={unit_name}"),
            "-p".to_string(),
            "Nice=19".to_string(),
            "-p".to_string(),
            "IOSchedulingClass=idle".to_string(),
            "-p".to_string(),
            format!("IOWeight={io_weight}"),
            "-p".to_string(),
            format!("MemoryHigh={mem_high_mb}M"),
            "-p".to_string(),
            format!("MemoryMax={mem_max_mb}M"),
            "-p".to_string(),
            "TasksMax=64".to_string(),
            "/usr/local/bin/nas".to_string(),
            "helper".to_string(),
            "backup-manage".to_string(),
            "migrate-permanent-worker".to_string(),
            task_id.to_string(),
            src_unit.clone(),
            dst_unit.clone(),
        ];
        let out = runner.run(
            &CommandSpec::new("/usr/bin/systemd-run")
                .args(args.iter().map(String::as_str))
                .timeout(Duration::from_secs(30)),
        )?;
        if out.is_success() {
            return Ok(format!(
                "Migración de respaldos permanentes de '{task_id}' iniciada en segundo plano ({src_unit} -> {dst_unit})"
            ));
        }
        if out.stderr.contains("already exists") || out.stdout.contains("already exists") {
            return Err(NasError::Invalid(format!(
                "la unidad de migración '{unit_name}' ya está en ejecución"
            )));
        }
        let err_msg = if out.stderr.trim().is_empty() {
            out.stdout.trim().to_string()
        } else {
            out.stderr.trim().to_string()
        };
        let fail_ts = chrono::Utc::now().timestamp();
        write_status_atomic(
            &paths.state_dir,
            &PermanentMigrationStatus {
                task_id: task_id.to_string(),
                state: "failed".to_string(),
                source_unit: src_unit,
                target_unit: dst_unit,
                total_items: plan.items_count,
                completed_items: 0,
                current_item: None,
                migrated_items: 0,
                skipped_conflicts: 0,
                bytes_transferred: 0,
                message: "No se pudo iniciar la migración en segundo plano.".to_string(),
                error: Some(err_msg.clone()),
                started_at: now,
                updated_at: fail_ts,
                finished_at: Some(fail_ts),
            },
        );
        return Err(NasError::Denied(format!(
            "no se pudo iniciar migración con systemd-run: {err_msg}"
        )));
    }

    let status = execute_permanent_migration(runner, paths, task_id, &src_unit, &dst_unit)?;
    Ok(status.message)
}

/// Ejecuta la migración de respaldos permanentes (`worker` llamado por `systemd-run`).
pub fn execute_permanent_migration(
    runner: &Runner,
    paths: &NasPaths,
    task_id: &str,
    source_unit: &str,
    target_unit: &str,
) -> NasResult<PermanentMigrationStatus> {
    let started_at = read_permanent_migration_status(&paths.state_dir, task_id)
        .map(|s| s.started_at)
        .unwrap_or_else(|| chrono::Utc::now().timestamp());

    let res = execute_permanent_migration_inner(
        runner,
        paths,
        task_id,
        source_unit,
        target_unit,
        started_at,
    );
    match res {
        Ok(status) => {
            write_status_atomic(&paths.state_dir, &status);
            append_task_log(&paths.data_root, task_id, &status.message);
            Ok(status)
        }
        Err(err) => {
            let now = chrono::Utc::now().timestamp();
            let err_str = err.to_string();
            let fail_status = PermanentMigrationStatus {
                task_id: task_id.to_string(),
                state: "failed".to_string(),
                source_unit: source_unit.to_string(),
                target_unit: target_unit.to_string(),
                total_items: 0,
                completed_items: 0,
                current_item: None,
                migrated_items: 0,
                skipped_conflicts: 0,
                bytes_transferred: 0,
                message: format!("Error al migrar respaldos permanentes de '{task_id}': {err_str}"),
                error: Some(err_str.clone()),
                started_at,
                updated_at: now,
                finished_at: Some(now),
            };
            write_status_atomic(&paths.state_dir, &fail_status);
            append_task_log(
                &paths.data_root,
                task_id,
                &format!("ERROR en migración ({source_unit} -> {target_unit}): {err_str}"),
            );
            Err(err)
        }
    }
}

fn execute_permanent_migration_inner(
    runner: &Runner,
    paths: &NasPaths,
    task_id: &str,
    source_unit: &str,
    target_unit: &str,
    started_at: i64,
) -> NasResult<PermanentMigrationStatus> {
    if !valid_id(task_id) {
        return Err(NasError::Invalid(format!(
            "identificador de tarea inválido: '{task_id}'"
        )));
    }
    let src_unit = normalize_unit_name(source_unit)?;
    let dst_unit = normalize_unit_name(target_unit)?;
    if src_unit == dst_unit {
        return Err(NasError::Invalid(
            "la unidad origen y destino son iguales".into(),
        ));
    }

    let lock_path = format!("/var/lock/backup_{task_id}.lock");
    let _task_lock = match crate::lock::TaskLock::acquire(&lock_path) {
        Ok(lock) => Some(lock),
        Err(NasError::Denied(msg)) => return Err(NasError::Denied(msg)),
        Err(_) => None,
    };

    let src_base = unit_base_dir(&paths.data_root, &src_unit)?;
    let dst_base = unit_base_dir(&paths.data_root, &dst_unit)?;
    let src_dir = perm_task_dir_for_unit(&paths.data_root, &src_unit, task_id)?;
    let dst_dir = perm_task_dir_for_unit(&paths.data_root, &dst_unit, task_id)?;

    if paths.data_root == Path::new("/srv/nas") {
        ensure_unit_mounted(runner, &src_base.to_string_lossy())?;
        ensure_unit_mounted(runner, &dst_base.to_string_lossy())?;
    }

    let health = check_path_storage_health(runner, &dst_base);
    if !health.healthy {
        return Err(NasError::Denied(format!(
            "unidad destino no saludable: {}",
            health.detail
        )));
    }

    let full_names = list_full_dir_names(&src_dir);
    if full_names.is_empty() {
        return Err(NasError::NotFound(format!(
            "no se encontraron respaldos permanentes en {}",
            src_dir.display()
        )));
    }

    let phys_bytes = physical_bytes_for_full_dirs(runner, &src_dir, &full_names);
    if let Some((total_b, free_b)) = volume_space_bytes(runner, &dst_base) {
        let min_res = crate::backup::min_free_bytes_for_volume(total_b);
        if total_b > 0 && free_b <= phys_bytes.saturating_add(min_res) {
            return Err(NasError::Invalid(format!(
                "espacio insuficiente en '{}': se requieren {} físicos y reserva mínima {}, libres {}",
                dst_unit,
                crate::parsers::lsblk::format_bytes(phys_bytes),
                crate::parsers::lsblk::format_bytes(min_res),
                crate::parsers::lsblk::format_bytes(free_b),
            )));
        }
    }

    std::fs::create_dir_all(&dst_dir).map_err(|e| NasError::io(&dst_dir, e))?;
    let dst_dir_s = dst_dir.to_string_lossy().to_string();
    let _ = runner.run(&CommandSpec::new("chown").args(["root:grp_samba", &dst_dir_s]));
    let _ = runner.run(&CommandSpec::new("chmod").args(["2770", &dst_dir_s]));
    let _ = runner.run(&CommandSpec::new("chattr").args(["-i", &dst_dir_s]));
    clean_stale_migrating_dirs(&dst_dir);

    append_task_log(
        &paths.data_root,
        task_id,
        &format!(
            "Iniciando migración de {} respaldo(s) permanente(s) ({} -> {})",
            full_names.len(),
            src_unit,
            dst_unit
        ),
    );

    struct ImmGuard<'a> {
        runner: &'a Runner,
        path: String,
    }
    impl Drop for ImmGuard<'_> {
        fn drop(&mut self) {
            let _ = self
                .runner
                .run(&CommandSpec::new("chattr").args(["+i", &self.path]));
        }
    }

    let mut prev_dest_full = list_full_dir_names(&dst_dir)
        .pop()
        .map(|name| dst_dir.join(name));
    let mut migrated_sources: Vec<(String, PathBuf)> = Vec::new();
    let mut skipped_conflicts: usize = 0;
    let mut bytes_transferred: u64 = 0;
    let total_items = full_names.len();

    for (idx, full_name) in full_names.iter().enumerate() {
        let now = chrono::Utc::now().timestamp();
        write_status_atomic(
            &paths.state_dir,
            &PermanentMigrationStatus {
                task_id: task_id.to_string(),
                state: "running".to_string(),
                source_unit: src_unit.clone(),
                target_unit: dst_unit.clone(),
                total_items,
                completed_items: idx,
                current_item: Some(full_name.clone()),
                migrated_items: migrated_sources.len(),
                skipped_conflicts,
                bytes_transferred,
                message: format!(
                    "Copiando {full_name} ({}/{total_items}) hacia '{dst_unit}'...",
                    idx + 1
                ),
                error: None,
                started_at,
                updated_at: now,
                finished_at: None,
            },
        );

        let src_full = src_dir.join(full_name);
        reject_symlink_path(&src_full)?;
        let final_dst_full = dst_dir.join(full_name);
        if final_dst_full.exists() {
            skipped_conflicts += 1;
            prev_dest_full = Some(final_dst_full);
            append_task_log(
                &paths.data_root,
                task_id,
                &format!(
                    "Aviso: '{full_name}' ya existe en '{dst_unit}'; se omite para no sobrescribir y se conserva en origen."
                ),
            );
            continue;
        }

        let stage_dst = dst_dir.join(format!(".migrating_{full_name}"));
        let _ = std::fs::remove_dir_all(&stage_dst);
        std::fs::create_dir_all(&stage_dst).map_err(|e| NasError::io(&stage_dst, e))?;

        let src_s = src_full.to_string_lossy().to_string();
        let _ = runner.run(&CommandSpec::new("chattr").args(["-i", &src_s]));
        let imm_guard = ImmGuard {
            runner,
            path: src_s.clone(),
        };

        let mut rsync_args: Vec<String> = vec![
            "-aAXH".into(),
            "--numeric-ids".into(),
            "--safe-links".into(),
        ];
        if let Some(prev) = &prev_dest_full {
            if prev.is_dir() {
                rsync_args.push(format!("--link-dest={}", prev.to_string_lossy()));
            }
        }
        rsync_args.push(format!("{src_s}/"));
        rsync_args.push(format!("{}/", stage_dst.to_string_lossy()));

        let rsync_out = runner.run(
            &CommandSpec::new("rsync")
                .args(rsync_args.iter().map(String::as_str))
                .timeout(Duration::from_secs(14_400)),
        );
        drop(imm_guard);

        match rsync_out {
            Ok(out) if out.is_success() => {}
            Ok(out) => {
                let _ = std::fs::remove_dir_all(&stage_dst);
                let detail = if out.stderr.trim().is_empty() {
                    out.stdout.trim()
                } else {
                    out.stderr.trim()
                };
                return Err(NasError::Invalid(format!(
                    "error al copiar '{full_name}': {detail}"
                )));
            }
            Err(err) => {
                let _ = std::fs::remove_dir_all(&stage_dst);
                return Err(err);
            }
        }

        update_stage_freeze_meta(&stage_dst, task_id, full_name, &final_dst_full);
        let stage_s = stage_dst.to_string_lossy().to_string();
        let _ = runner.run(&CommandSpec::new("chown").args(["root:grp_samba", &stage_s]));
        let _ = runner.run(&CommandSpec::new("chmod").args(["2770", &stage_s]));

        if let Err(err) = std::fs::rename(&stage_dst, &final_dst_full) {
            let _ = std::fs::remove_dir_all(&stage_dst);
            return Err(NasError::io(&final_dst_full, err));
        }

        let final_s = final_dst_full.to_string_lossy().to_string();
        let _ = runner.run(&CommandSpec::new("chattr").args(["+i", &final_s]));

        bytes_transferred = bytes_transferred.saturating_add(dir_stats(&final_dst_full).1);
        prev_dest_full = Some(final_dst_full);
        migrated_sources.push((full_name.clone(), src_full));
    }

    // Purgar origen solo cuando todas las transferencias terminaron sin error.
    let mut cleanup_warnings = Vec::new();
    for (full_name, src_full) in &migrated_sources {
        if let Err(err) = delete_permanent_dir(runner, src_full, full_name) {
            cleanup_warnings.push(format!("{full_name}: {err}"));
        }
    }
    if list_full_dir_names(&src_dir).is_empty() {
        let _ = runner.run(&CommandSpec::new("chattr").args(["-i", &src_dir.to_string_lossy()]));
        let _ = std::fs::remove_dir(&src_dir);
    }

    let finish_ts = chrono::Utc::now().timestamp();
    let migrated_items = migrated_sources.len();
    let mut summary = format!(
        "Migración completada ({src_unit} -> {dst_unit}): {migrated_items} respaldo(s) movido(s)"
    );
    if skipped_conflicts > 0 {
        summary.push_str(&format!(
            "; {skipped_conflicts} omitido(s) por existir ya en destino (conservados en origen)"
        ));
    }
    if !cleanup_warnings.is_empty() {
        summary.push_str(&format!(
            "; aviso al limpiar origen: {}",
            cleanup_warnings.join(", ")
        ));
    }

    Ok(PermanentMigrationStatus {
        task_id: task_id.to_string(),
        state: "completed".to_string(),
        source_unit: src_unit,
        target_unit: dst_unit,
        total_items,
        completed_items: total_items,
        current_item: None,
        migrated_items,
        skipped_conflicts,
        bytes_transferred,
        message: summary,
        error: None,
        started_at,
        updated_at: finish_ts,
        finished_at: Some(finish_ts),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempGuard(PathBuf);
    impl Drop for TempGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn inspeccion_y_migracion_mueven_permanentes_actualizando_meta_y_conservando_conflictos() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("nas-perm-mig-{}-{nanos}", std::process::id()));
        let _guard = TempGuard(dir.clone());

        let mut paths = NasPaths::development();
        paths.data_root = dir.join("data");
        paths.state_dir = dir.join("state");

        let old_dir = paths.data_root.join("BACKUPS_PERMANENTES/tarea1");
        let new_dir = paths
            .data_root
            .join("unidades/ssd_perm/BACKUPS_PERMANENTES/tarea1");
        let f1 = old_dir.join("FULL_2026-11-01_020000_MENSUAL");
        let f2 = old_dir.join("FULL_2026-12-01_020000_MENSUAL");
        let f_conflict_src = old_dir.join("FULL_2026-12-18_151600_INICIAL");
        let f_conflict_dst = new_dir.join("FULL_2026-12-18_151600_INICIAL");
        for p in [&f1, &f2, &f_conflict_src, &f_conflict_dst] {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(f1.join("doc.txt"), "noviembre").unwrap();
        std::fs::write(
            f1.join(".freeze_meta.json"),
            serde_json::to_string(&PermanentBackupInfo {
                task: "tarea1".into(),
                name: "FULL_2026-11-01_020000_MENSUAL".into(),
                path: f1.to_string_lossy().to_string(),
                date: "2026-11-01_020000".into(),
                tag: Some("MENSUAL".into()),
                size_bytes: 9,
                files_count: 1,
            })
            .unwrap(),
        )
        .unwrap();
        std::fs::write(f2.join("doc.txt"), "diciembre").unwrap();
        std::fs::write(f_conflict_src.join("old.txt"), "v1").unwrap();
        std::fs::write(f_conflict_dst.join("new.txt"), "v2").unwrap();

        let runner = Runner::new();
        let plans =
            inspect_permanent_migration_candidates(&runner, &paths.data_root, "tarea1", "ssd_perm")
                .expect("candidates");
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].source_unit, "principal");
        assert_eq!(plans[0].items_count, 3);
        assert_eq!(
            plans[0].conflict_names,
            vec!["FULL_2026-12-18_151600_INICIAL".to_string()]
        );

        let status =
            execute_permanent_migration(&runner, &paths, "tarea1", "principal", "ssd_perm")
                .expect("migrate");
        assert_eq!(status.state, "completed");
        assert_eq!(status.migrated_items, 2);
        assert_eq!(status.skipped_conflicts, 1);

        // En destino deben existir los 2 migrados + el conflicto preservado intacto
        assert!(new_dir
            .join("FULL_2026-11-01_020000_MENSUAL/doc.txt")
            .is_file());
        assert!(new_dir
            .join("FULL_2026-12-01_020000_MENSUAL/doc.txt")
            .is_file());
        assert!(f_conflict_dst.join("new.txt").is_file());

        // .freeze_meta.json debe apuntar al nuevo path
        let meta_raw = std::fs::read_to_string(
            new_dir.join("FULL_2026-11-01_020000_MENSUAL/.freeze_meta.json"),
        )
        .unwrap();
        let meta: PermanentBackupInfo = serde_json::from_str(&meta_raw).unwrap();
        assert_eq!(
            meta.path,
            new_dir
                .join("FULL_2026-11-01_020000_MENSUAL")
                .to_string_lossy()
        );

        // Los 2 migrados deben haberse purgado de origen, mientras el conflicto queda en origen
        assert!(!f1.exists());
        assert!(!f2.exists());
        assert!(f_conflict_src.exists());

        // El estado persistido debe ser legible por nas-web
        let persisted = read_permanent_migration_status(&paths.state_dir, "tarea1").unwrap();
        assert_eq!(persisted.state, "completed");
        assert_eq!(persisted.migrated_items, 2);
    }

    #[test]
    fn rechaza_migracion_con_misma_unidad_o_id_invalido() {
        let runner = Runner::new();
        let paths = NasPaths::development();
        assert!(launch_permanent_migration(&runner, &paths, "../bad", "principal", "u1").is_err());
        assert!(
            launch_permanent_migration(&runner, &paths, "tarea1", "principal", "principal")
                .is_err()
        );
    }
}
