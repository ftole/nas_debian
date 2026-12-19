//! Descubrimiento de rutas de respaldo y reparación atómica de scripts `nas-bkp-*`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nas_core::{NasError, NasResult};
use nas_exec::{CommandSpec, Runner};
use serde::Serialize;

use crate::backup_spec::{BackupSpec, Proto};
use crate::tasks::{BackupTask, SourceKind};

/// Par de directorios de respaldos (históricos y permanentes) en una misma unidad.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupRootPair {
    /// Directorio raíz de snapshots rotativos (`BACKUPS_HISTORICOS`).
    pub hist_root: PathBuf,
    /// Directorio raíz de respaldos permanentes (`BACKUPS_PERMANENTES`).
    pub perm_root: PathBuf,
}

/// Resultado de la reparación de scripts `/usr/local/bin/backup_*.sh`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RunnerRepairReport {
    /// Runners inspeccionados.
    pub inspected: usize,
    /// Runners actualizados con éxito.
    pub updated: Vec<String>,
    /// Runners que ya estaban al día.
    pub already_ok: usize,
    /// Errores por runner (no fatales; el runner original permanece intacto).
    pub errors: Vec<String>,
}

/// Descubre automáticamente las raíces de respaldo en `/srv/nas` y `/srv/nas/unidades/*`.
pub fn discover_backup_roots() -> Vec<BackupRootPair> {
    let mut pairs = Vec::new();
    let main_hist = PathBuf::from("/srv/nas/BACKUPS_HISTORICOS");
    let main_perm = PathBuf::from("/srv/nas/BACKUPS_PERMANENTES");
    if main_hist.is_dir() || main_perm.is_dir() {
        pairs.push(BackupRootPair {
            hist_root: main_hist,
            perm_root: main_perm,
        });
    }

    if let Ok(entries) = fs::read_dir("/srv/nas/unidades") {
        let mut units: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        units.sort();
        for unit in units {
            let hist = unit.join("BACKUPS_HISTORICOS");
            let perm = unit.join("BACKUPS_PERMANENTES");
            if hist.is_dir() || perm.is_dir() {
                pairs.push(BackupRootPair {
                    hist_root: hist,
                    perm_root: perm,
                });
            }
        }
    }
    pairs
}

/// Parchea de forma idempotente el contenido de un script runner `backup_<id>.sh`.
pub fn patch_runner_content(content: &str) -> String {
    let mut out = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed == "chmod -R a-w \"$FINAL\" 2>/dev/null || true"
            || trimmed == "chmod -R a-w \"$PERM_DEST\" 2>/dev/null || true"
            || trimmed == "chmod -R a-w \"$FINAL\""
            || trimmed == "chmod -R a-w \"$PERM_DEST\""
        {
            continue;
        }

        let mut updated = line.to_string();
        if updated.contains("chattr -R +i \"$FINAL\"") {
            updated = updated.replace("chattr -R +i \"$FINAL\"", "chattr +i \"$FINAL\"");
        }
        if updated.contains("chattr -R +i \"$PERM_DEST\"") {
            updated = updated.replace("chattr -R +i \"$PERM_DEST\"", "chattr +i \"$PERM_DEST\"");
        }
        if updated.contains("chattr -R +i \"$PERM_DIR\"") {
            updated = updated.replace(
                "chattr -R +i \"$PERM_DIR\"",
                "find \"$PERM_DIR\" -mindepth 1 -maxdepth 1 -type d -name 'FULL_*' -exec chattr +i {} +",
            );
        }
        if updated.contains("chattr -R +i {}") {
            updated = updated.replace("chattr -R +i {}", "chattr +i {}");
        }
        if trimmed == "chmod -R u+w \"$OLD\" 2>/dev/null || true"
            || trimmed == "chmod -R u+w \"$OLD\""
        {
            let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            updated =
                format!("{indent}find \"$OLD\" -type d -exec chmod u+w {{}} + 2>/dev/null || true");
        }
        if updated.contains("if cp -al \"$FINAL\" \"$PERM_DEST\" 2>/dev/null; then") {
            updated = updated.replace(
                "if cp -al \"$FINAL\" \"$PERM_DEST\" 2>/dev/null; then",
                "if cp -al \"$FINAL\" \"$PERM_DEST\" 2>/dev/null || cp -a --reflink=always \"$FINAL\" \"$PERM_DEST\" 2>/dev/null; then",
            );
        }
        if updated.contains("mount -t cifs") {
            if updated.contains("file_mode=0755,dir_mode=0755") {
                updated = updated.replace(
                    "file_mode=0755,dir_mode=0755",
                    "file_mode=0777,dir_mode=0777",
                );
            } else if updated.contains(",nobrl\"") {
                updated = updated.replace(",nobrl\"", ",nobrl,file_mode=0777,dir_mode=0777\"");
            } else if updated.contains(",soft\"") {
                updated = updated.replace(",soft\"", ",soft,nobrl,file_mode=0777,dir_mode=0777\"");
            }
        }
        out.push(updated);
    }

    let mut result = out.join("\n");
    if content.ends_with('\n') && !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

pub(super) fn resolve_managed_dest_unit(dest_root: &str) -> Option<String> {
    if dest_root == "/srv/nas/BACKUPS_HISTORICOS" {
        return Some("principal".to_string());
    }
    let unit = dest_root
        .strip_prefix("/srv/nas/unidades/")?
        .strip_suffix("/BACKUPS_HISTORICOS")?;
    if unit.is_empty()
        || unit == "principal"
        || unit.len() > 32
        || !unit
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some(unit.to_string())
}

pub(super) fn valid_managed_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Si `original` corresponde a un runner completo generado por NAS con rutas estándar,
/// lo regenera con la plantilla actual de `BackupSpec::render_runner` preservando sus parámetros.
fn try_upgrade_managed_runner(id: &str, original: &str) -> Option<String> {
    if !valid_managed_id(id)
        || !original.contains("TASK=")
        || !original.contains("SOURCE_TYPE=")
        || !original.contains("DEST_ROOT=")
        || !original.contains("update_progress()")
        || !original.contains("rsync ")
    {
        return None;
    }

    let task = BackupTask::parse(id, original).ok()?;
    if task.id != id || task.log_dir != "/srv/nas/LOGS_BACKUP" {
        return None;
    }
    if !(1..=365).contains(&task.retention) {
        return None;
    }
    let dest_unit = resolve_managed_dest_unit(&task.destination_root)?;

    let (proto_str, proto, expected_cred) = match task.kind {
        SourceKind::Cifs => {
            if task.source_ip.as_deref().unwrap_or("").is_empty()
                || task.share.as_deref().unwrap_or("").is_empty()
            {
                return None;
            }
            (
                "cifs",
                Proto::Cifs,
                Some(format!("/etc/backup-credentials/{id}.cred")),
            )
        }
        SourceKind::Ssh => {
            if task.source_ip.as_deref().unwrap_or("").is_empty()
                || task.path.as_deref().unwrap_or("").is_empty()
                || task.user.as_deref().unwrap_or("").is_empty()
            {
                return None;
            }
            (
                "ssh",
                Proto::Ssh,
                Some(format!("/etc/backup-credentials/{id}.cred")),
            )
        }
        SourceKind::Local => {
            if task.path.as_deref().unwrap_or("").is_empty() {
                return None;
            }
            ("local", Proto::Local, None)
        }
    };

    if task.credentials_file != expected_cred {
        return None;
    }

    let perm_dest_unit = task
        .perm_root
        .as_deref()
        .map(|_| task.perm_dest_unit())
        .unwrap_or_default();

    let spec = BackupSpec {
        id: task.id,
        proto: proto_str.to_string(),
        ip: task.source_ip.unwrap_or_default(),
        share: task.share.unwrap_or_default(),
        path: task.path.unwrap_or_default(),
        user: task.user.unwrap_or_default(),
        password: String::new(),
        cron: "0 23 * * *".to_string(),
        retention: task.retention,
        dest_unit,
        perm_dest_unit,
        port: task.port,
        ssh_key: task.key_file,
        auto_permanent: task.auto_permanent,
        preserve_existing_auth: true,
    };

    Some(spec.render_runner(proto))
}

/// Actualiza un runner de respaldo gestionado regenerándolo o aplicando parches de compatibilidad.
pub fn repair_runner_content(id: &str, original: &str) -> String {
    if let Some(upgraded) = try_upgrade_managed_runner(id, original) {
        return upgraded;
    }
    patch_runner_content(original)
}

/// Actualiza todos los scripts `backup_*.sh` en `bin_dir` validando sintaxis con `bash -n`.
pub fn repair_runners(runner: &Runner, bin_dir: &Path) -> NasResult<RunnerRepairReport> {
    let mut report = RunnerRepairReport::default();
    if !bin_dir.is_dir() {
        return Ok(report);
    }

    let mut entries: Vec<PathBuf> = fs::read_dir(bin_dir)
        .map_err(|e| NasError::io(bin_dir, e))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("backup_") && n.ends_with(".sh"))
        })
        .collect();
    entries.sort();

    for path in entries {
        report.inspected += 1;
        let original = match fs::read_to_string(&path) {
            Ok(txt) => txt,
            Err(e) => {
                report
                    .errors
                    .push(format!("{}: no se pudo leer: {e}", path.display()));
                continue;
            }
        };

        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let id = name
            .strip_prefix("backup_")
            .and_then(|s| s.strip_suffix(".sh"))
            .unwrap_or("");
        let patched = repair_runner_content(id, &original);
        if patched == original {
            report.already_ok += 1;
            continue;
        }

        let tmp = match crate::helpers::samba::create_unique_temp_in_dir(
            bin_dir,
            &format!("{name}.repair"),
            patched.as_bytes(),
            0o755,
        ) {
            Ok(tmp) => tmp,
            Err(e) => {
                report.errors.push(format!(
                    "{}: no se pudo escribir temporal: {e}",
                    path.display()
                ));
                continue;
            }
        };

        let check = runner.run(
            &CommandSpec::new("bash")
                .args(["-n", &tmp.to_string_lossy()])
                .timeout(Duration::from_secs(15)),
        );
        match check {
            Ok(out) if out.is_success() => {}
            Ok(out) => {
                let _ = fs::remove_file(&tmp);
                report.errors.push(format!(
                    "{}: sintaxis inválida tras parchear: {}",
                    path.display(),
                    out.stderr.trim()
                ));
                continue;
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                report.errors.push(format!(
                    "{}: fallo al validar sintaxis: {e}",
                    path.display()
                ));
                continue;
            }
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
        }

        if let Err(e) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            report.errors.push(format!(
                "{}: fallo al reemplazar atómicamente: {e}",
                path.display()
            ));
            continue;
        }

        report.updated.push(path.display().to_string());
    }

    Ok(report)
}
