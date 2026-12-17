//! Restauración de snapshots y respaldos permanentes hacia el origen o un destino local.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nas_core::{NasError, NasResult};
use nas_exec::{CommandSpec, Runner};

use crate::backup_control::valid_id;
use crate::lock::TaskLock;

use super::permanent::{read_task_info, TaskScriptInfo};

const DEFAULT_RESTORE_TIMEOUT_SECS: u64 = 21_600;

fn restore_timeout() -> Duration {
    let secs = std::env::var("NAS_RESTORE_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|s| s.clamp(300, 86_400))
        .unwrap_or(DEFAULT_RESTORE_TIMEOUT_SECS);
    Duration::from_secs(secs)
}

/// Valida `SRC_PATH` antes de restaurar sobre el origen remoto (SSH) o local,
/// evitando que una configuración vacía o malformada sobrescriba `/`.
fn validate_restore_source_path(raw: Option<&str>) -> NasResult<&str> {
    let path = raw
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| {
            NasError::Invalid("falta SRC_PATH válido en la configuración de la tarea".into())
        })?;
    if path == "/"
        || !path.starts_with('/')
        || path.contains("..")
        || path.contains('\0')
        || path.chars().any(char::is_control)
    {
        return Err(NasError::Invalid(format!(
            "SRC_PATH inválido o inseguro para restaurar: '{path}'"
        )));
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(NasError::Invalid(
            "SRC_PATH no puede apuntar a la raíz '/'".into(),
        ));
    }
    Ok(trimmed)
}

fn is_protected_restore_subpath(rel: &Path) -> bool {
    let comps: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    let is_protected_name = |s: &str| {
        matches!(
            s,
            "BACKUPS_HISTORICOS"
                | "BACKUPS_PERMANENTES"
                | "LOGS_BACKUP"
                | ".trash"
                | ".nas_staging"
        )
    };
    if comps.first().is_some_and(|s| is_protected_name(s)) {
        return true;
    }
    if comps.first().map(String::as_str) == Some("unidades")
        && (comps.len() < 3 || comps.get(2).is_some_and(|s| is_protected_name(s)))
    {
        return true;
    }
    false
}

/// Valida un destino de restauración sin seguir symlinks fuera de `/srv/nas`.
fn resolve_safe_restore_target(target: &str) -> NasResult<PathBuf> {
    let value = target.trim();
    if value.is_empty()
        || value.contains('\0')
        || value.contains("..")
        || value.chars().any(char::is_control)
    {
        return Err(NasError::Denied("destino de restauración inválido".into()));
    }
    let Some(rest) = value.strip_prefix("/srv/nas/") else {
        return Err(NasError::Denied(
            "el destino de restauración debe estar dentro de /srv/nas/".into(),
        ));
    };
    let allowed_root = Path::new("/srv/nas");

    let rest_trimmed = rest.trim_matches('/');
    if rest_trimmed.is_empty() {
        return Err(NasError::Denied(
            "el destino de restauración debe especificar un subdirectorio".into(),
        ));
    }
    if allowed_root == Path::new("/srv/nas")
        && is_protected_restore_subpath(Path::new(rest_trimmed))
    {
        return Err(NasError::Denied(
            "no se puede restaurar sobre directorios protegidos del sistema".into(),
        ));
    }

    let canon_root = std::fs::canonicalize(allowed_root)
        .map_err(|e| NasError::Denied(format!("raíz de destino inaccesible: {e}")))?;

    let candidate = allowed_root.join(rest_trimmed);
    let mut existing = candidate.clone();
    let mut remaining: Vec<OsString> = Vec::new();
    while std::fs::symlink_metadata(&existing).is_err() {
        let Some(name) = existing.file_name().map(|n| n.to_os_string()) else {
            break;
        };
        remaining.push(name);
        let Some(parent) = existing.parent() else {
            break;
        };
        existing = parent.to_path_buf();
    }

    // Verificar que ningún componente existente desde allowed_root hasta `existing` sea un symlink.
    if let Ok(rel_existing) = existing.strip_prefix(allowed_root) {
        let mut walk = allowed_root.to_path_buf();
        for comp in rel_existing.components() {
            if let std::path::Component::Normal(part) = comp {
                walk.push(part);
                if let Ok(meta) = std::fs::symlink_metadata(&walk) {
                    if meta.file_type().is_symlink() {
                        return Err(NasError::Denied(
                            "el destino de restauración contiene un enlace simbólico no permitido"
                                .into(),
                        ));
                    }
                }
            }
        }
    }

    let canon_existing = std::fs::canonicalize(&existing)
        .map_err(|e| NasError::Denied(format!("destino de restauración inaccesible: {e}")))?;
    if !canon_existing.starts_with(&canon_root) {
        return Err(NasError::Denied(
            "el destino de restauración escapa de /srv/nas".into(),
        ));
    }

    let mut resolved = canon_existing;
    for name in remaining.iter().rev() {
        resolved.push(name);
    }
    if !resolved.starts_with(&canon_root) || resolved == canon_root {
        return Err(NasError::Denied(
            "el destino de restauración escapa de /srv/nas".into(),
        ));
    }

    std::fs::create_dir_all(&resolved).map_err(|e| NasError::Denied(e.to_string()))?;
    let final_canon =
        std::fs::canonicalize(&resolved).map_err(|e| NasError::Denied(e.to_string()))?;
    if !final_canon.starts_with(&canon_root) || final_canon == canon_root {
        return Err(NasError::Denied(
            "el destino de restauración escapa de /srv/nas".into(),
        ));
    }
    if allowed_root == Path::new("/srv/nas") {
        if let Ok(rel) = final_canon.strip_prefix(&canon_root) {
            if is_protected_restore_subpath(rel) {
                return Err(NasError::Denied(
                    "no se puede restaurar sobre directorios protegidos del sistema".into(),
                ));
            }
        }
    }
    Ok(final_canon)
}

fn resolve_snapshot_dir(
    id: &str,
    snap_str: &str,
    task_info: &TaskScriptInfo,
) -> NasResult<PathBuf> {
    if snap_str.is_empty() || snap_str.contains('\0') || snap_str.contains("..") {
        return Err(NasError::Invalid("ruta de snapshot inválida".into()));
    }

    let perm_explicit = PathBuf::from(&task_info.perm_root).join(id);
    let perm_derived = PathBuf::from(
        task_info
            .dest_root
            .replace("BACKUPS_HISTORICOS", "BACKUPS_PERMANENTES"),
    )
    .join(id);
    let hist_repo = PathBuf::from(&task_info.dest_root).join(id);

    let mut repo_candidates = vec![
        perm_explicit,
        perm_derived,
        hist_repo,
        PathBuf::from("/srv/nas/BACKUPS_PERMANENTES").join(id),
    ];
    if let Ok(units) = std::fs::read_dir("/srv/nas/unidades") {
        for unit in units.flatten() {
            repo_candidates.push(unit.path().join("BACKUPS_PERMANENTES").join(id));
        }
    }

    let mut allowed_repos: Vec<PathBuf> = repo_candidates
        .into_iter()
        .filter(|p| {
            std::fs::symlink_metadata(p)
                .map(|m| !m.file_type().is_symlink() && m.is_dir())
                .unwrap_or(false)
        })
        .filter_map(|p| std::fs::canonicalize(&p).ok())
        .collect();
    allowed_repos.sort();
    allowed_repos.dedup();

    if snap_str.starts_with('/') {
        let candidate = Path::new(snap_str);
        let meta = std::fs::symlink_metadata(candidate)
            .map_err(|_| NasError::NotFound(format!("snapshot '{snap_str}' no encontrado")))?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(NasError::Denied(
                "el origen de restauración debe ser un directorio real dentro de BACKUPS_*".into(),
            ));
        }
        let canon = std::fs::canonicalize(candidate)
            .map_err(|_| NasError::NotFound(format!("snapshot '{snap_str}' no encontrado")))?;
        let in_repo = allowed_repos
            .iter()
            .any(|repo| canon != *repo && canon.starts_with(repo));
        if !in_repo {
            return Err(NasError::Denied(
                "el origen de restauración debe residir dentro de BACKUPS_HISTORICOS o BACKUPS_PERMANENTES de la tarea"
                    .into(),
            ));
        }
        return Ok(canon);
    }

    if snap_str.contains('/') || snap_str.contains('\\') || snap_str.chars().any(char::is_control) {
        return Err(NasError::Invalid("nombre de snapshot inválido".into()));
    }

    for repo in &allowed_repos {
        let candidate = repo.join(snap_str);
        if let Ok(meta) = std::fs::symlink_metadata(&candidate) {
            if !meta.file_type().is_symlink() && meta.is_dir() {
                if let Ok(canon) = std::fs::canonicalize(&candidate) {
                    if canon != *repo && canon.starts_with(repo) {
                        return Ok(canon);
                    }
                }
            }
        }
    }

    Err(NasError::NotFound(format!(
        "snapshot o respaldo permanente '{snap_str}' no encontrado"
    )))
}

fn resolve_ssh_key_for_task(id: &str, task_info: &TaskScriptInfo) -> Option<PathBuf> {
    let cred_base = std::fs::canonicalize("/etc/backup-credentials").ok()?;
    let mut candidates = Vec::new();
    if let Some(k) = task_info
        .key_file
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        candidates.push(PathBuf::from(k.trim()));
    }
    candidates.push(PathBuf::from(format!(
        "/etc/backup-credentials/{id}.id_ed25519"
    )));
    for cand in candidates {
        if let Ok(meta) = std::fs::symlink_metadata(&cand) {
            if !meta.file_type().is_symlink() && meta.is_file() {
                if let Ok(canon) = std::fs::canonicalize(&cand) {
                    if canon.starts_with(&cred_base) {
                        return Some(canon);
                    }
                }
            }
        }
    }
    None
}

/// Restaura un snapshot en el origen configurado o en un destino local permitido.
pub fn restore_backup(
    runner: &Runner,
    id: &str,
    snapshot: &str,
    target: Option<&str>,
) -> NasResult<String> {
    if !valid_id(id) {
        return Err(NasError::Invalid(format!(
            "identificador de tarea inválido: '{id}'"
        )));
    }

    let snap_str = snapshot.trim();
    if snap_str.is_empty() || snap_str.contains("..") {
        return Err(NasError::Invalid("ruta de snapshot inválida".into()));
    }

    let custom_target = target.map(str::trim).filter(|t| !t.is_empty());
    let resolved_custom_target = if let Some(tgt) = custom_target {
        Some(resolve_safe_restore_target(tgt)?)
    } else {
        None
    };

    let task_info = read_task_info(id);
    let snap_path = resolve_snapshot_dir(id, snap_str, &task_info)?;

    let lock_path = format!("/var/lock/backup_{id}.lock");
    let _task_lock = match TaskLock::acquire(&lock_path) {
        Ok(lock) => Some(lock),
        Err(NasError::Denied(msg)) => return Err(NasError::Denied(msg)),
        Err(_) => None,
    };

    let timeout = restore_timeout();

    // Si se especifica un destino local alternativo
    if let Some(canonical) = resolved_custom_target {
        let rsync_res = runner.run(
            &CommandSpec::new("rsync")
                .args([
                    "-aAXH",
                    "--numeric-ids",
                    "--safe-links",
                    "--timeout=300",
                    &format!("{}/", snap_path.display()),
                    &canonical.to_string_lossy(),
                ])
                .timeout(timeout),
        )?;
        if !rsync_res.is_success() {
            return Err(NasError::Invalid(format!(
                "fallo al restaurar en destino: {}",
                rsync_res.stderr
            )));
        }
        return Ok(format!(
            "Restauración completada en destino local: {}",
            canonical.display()
        ));
    }

    // Restauración hacia el origen original de red
    match task_info.source_type.as_str() {
        "cifs" => {
            let Some(ip) = task_info.src_ip.as_deref() else {
                return Err(NasError::Invalid(
                    "falta SRC_IP en la configuración de la tarea".into(),
                ));
            };
            let Some(share) = task_info.src_share.as_deref() else {
                return Err(NasError::Invalid(
                    "falta SRC_SHARE en la configuración de la tarea".into(),
                ));
            };
            let Some(cred_raw) = task_info.cred_file.as_deref() else {
                return Err(NasError::Invalid(
                    "falta CRED_FILE en la configuración de la tarea".into(),
                ));
            };
            let cred_meta = std::fs::symlink_metadata(cred_raw).map_err(|_| {
                NasError::Denied(format!("archivo de credenciales no accesible: {cred_raw}"))
            })?;
            if cred_meta.file_type().is_symlink() || !cred_meta.is_file() {
                return Err(NasError::Denied(
                    "CRED_FILE no puede ser un enlace simbólico ni tipo no regular".into(),
                ));
            }
            let cred_base = std::fs::canonicalize("/etc/backup-credentials")
                .unwrap_or_else(|_| PathBuf::from("/etc/backup-credentials"));
            let cred_canon = std::fs::canonicalize(cred_raw).map_err(|_| {
                NasError::Denied(format!("archivo de credenciales no accesible: {cred_raw}"))
            })?;
            if !cred_canon.starts_with(&cred_base) {
                return Err(NasError::Denied(
                    "CRED_FILE fuera de /etc/backup-credentials".into(),
                ));
            }
            let cred = cred_canon.to_string_lossy().to_string();

            let mount_dir = format!("/mnt/restore_targets/{id}");
            std::fs::create_dir_all(&mount_dir).map_err(|e| NasError::Denied(e.to_string()))?;

            let mount_opt =
                format!("credentials={cred},rw,soft,iocharset=utf8,vers=3.1.1,noserverino");
            let mount_res = runner.run(
                &CommandSpec::new("mount")
                    .args([
                        "-t",
                        "cifs",
                        &format!("//{ip}/{share}"),
                        &mount_dir,
                        "-o",
                        &mount_opt,
                    ])
                    .timeout(Duration::from_secs(30)),
            )?;
            if !mount_res.is_success() {
                return Err(NasError::Invalid(format!(
                    "no se pudo montar el recurso CIFS en modo escritura: {}",
                    mount_res.stderr
                )));
            }

            let rsync_res = runner.run(
                &CommandSpec::new("rsync")
                    .args([
                        "-aAXH",
                        "--numeric-ids",
                        "--safe-links",
                        "--timeout=300",
                        &format!("{}/", snap_path.display()),
                        &format!("{mount_dir}/"),
                    ])
                    .timeout(timeout),
            );

            let umount_ok = runner
                .run(
                    &CommandSpec::new("umount")
                        .args([&mount_dir])
                        .timeout(Duration::from_secs(15)),
                )
                .is_ok_and(|o| o.is_success());
            if !umount_ok {
                let f_ok = runner
                    .run(
                        &CommandSpec::new("umount")
                            .args(["-f", &mount_dir])
                            .timeout(Duration::from_secs(10)),
                    )
                    .is_ok_and(|o| o.is_success());
                if !f_ok {
                    let _ = runner.run(
                        &CommandSpec::new("umount")
                            .args(["-l", &mount_dir])
                            .timeout(Duration::from_secs(10)),
                    );
                }
            }

            match rsync_res {
                Ok(res) if res.is_success() || res.code == 24 || res.code == 23 => Ok(format!(
                    "Restauración completada exitosamente hacia el recurso CIFS //{ip}/{share}"
                )),
                Ok(res) => Err(NasError::Invalid(format!(
                    "fallo durante la sincronización rsync: {}",
                    res.stderr
                ))),
                Err(e) => Err(e),
            }
        }
        "ssh" => {
            let Some(ip) = task_info.src_ip.as_deref() else {
                return Err(NasError::Invalid("falta SRC_IP en la tarea".into()));
            };
            let Some(user) = task_info.src_user.as_deref() else {
                return Err(NasError::Invalid("falta SRC_USER en la tarea".into()));
            };
            let path = validate_restore_source_path(task_info.src_path.as_deref())?;

            let res = if let Some(key_path) = resolve_ssh_key_for_task(id, &task_info) {
                let ssh_cmd = nas_ssh::rsync_ssh_command(task_info.src_port, Some(&key_path));
                runner.run(
                    &CommandSpec::new("rsync")
                        .args([
                            "-aAXH",
                            "-s",
                            "--numeric-ids",
                            "--safe-links",
                            "--timeout=300",
                            "-e",
                            &ssh_cmd,
                            &format!("{}/", snap_path.display()),
                            &format!("{user}@{ip}:{path}/"),
                        ])
                        .timeout(timeout),
                )?
            } else {
                let cred = task_info.cred_file.as_deref().unwrap_or_default().trim();
                let mut cred_canon_opt: Option<PathBuf> = None;
                if !cred.is_empty() {
                    let meta = std::fs::symlink_metadata(cred).map_err(|e| {
                        NasError::Denied(format!("archivo de credenciales SSH inaccesible: {e}"))
                    })?;
                    if meta.file_type().is_symlink() {
                        return Err(NasError::Denied(
                            "por seguridad, el archivo de credenciales SSH no puede ser symlink"
                                .into(),
                        ));
                    }
                    let cred_base = std::fs::canonicalize("/etc/backup-credentials")
                        .unwrap_or_else(|_| PathBuf::from("/etc/backup-credentials"));
                    let cred_canon = std::fs::canonicalize(cred).map_err(|e| {
                        NasError::Denied(format!("no se pudo resolver credencial SSH: {e}"))
                    })?;
                    if !cred_canon.starts_with(&cred_base) || !cred_canon.is_file() {
                        return Err(NasError::Denied(
                            "credencial SSH fuera de /etc/backup-credentials".into(),
                        ));
                    }
                    cred_canon_opt = Some(cred_canon);
                }
                let ssh_cmd = nas_ssh::rsync_ssh_command(task_info.src_port, None);
                let src_arg = format!("{}/", snap_path.display());
                let dst_arg = format!("{user}@{ip}:{path}/");
                let spec = if let Some(ref cred_canon) = cred_canon_opt {
                    let cred_str = cred_canon.to_string_lossy().to_string();
                    CommandSpec::new("sshpass")
                        .args([
                            "-f",
                            &cred_str,
                            "rsync",
                            "-aAXH",
                            "-s",
                            "--numeric-ids",
                            "--safe-links",
                            "--timeout=300",
                            "-e",
                            &ssh_cmd,
                            &src_arg,
                            &dst_arg,
                        ])
                        .timeout(timeout)
                } else {
                    CommandSpec::new("rsync")
                        .args([
                            "-aAXH",
                            "-s",
                            "--numeric-ids",
                            "--safe-links",
                            "--timeout=300",
                            "-e",
                            &ssh_cmd,
                            &src_arg,
                            &dst_arg,
                        ])
                        .timeout(timeout)
                };
                runner.run(&spec)?
            };

            if res.is_success() || res.code == 24 || res.code == 23 {
                Ok(format!("Restauración completada hacia {user}@{ip}:{path}"))
            } else {
                Err(NasError::Invalid(format!(
                    "fallo al restaurar por SSH: {}",
                    res.stderr
                )))
            }
        }
        "local" => {
            let path = validate_local_restore_target(task_info.src_path.as_deref())?;
            let res = runner.run(
                &CommandSpec::new("rsync")
                    .args([
                        "-aAXH",
                        "--numeric-ids",
                        "--safe-links",
                        "--timeout=300",
                        &format!("{}/", snap_path.display()),
                        &format!("{path}/"),
                    ])
                    .timeout(timeout),
            )?;
            if res.is_success() || res.code == 24 || res.code == 23 {
                Ok(format!("Restauración local completada en {path}"))
            } else {
                Err(NasError::Invalid(format!(
                    "fallo al restaurar localmente: {}",
                    res.stderr
                )))
            }
        }
        other => Err(NasError::Invalid(format!(
            "tipo de origen de tarea no soportado para restauración: '{other}'"
        ))),
    }
}

fn validate_local_restore_target(raw_path: Option<&str>) -> NasResult<String> {
    let raw = raw_path.unwrap_or("").trim();
    if raw.contains("//") || raw.split('/').any(|seg| seg == ".") {
        return Err(NasError::Denied(
            "ruta de restauración con separadores duplicados o segmentos '.' no permitida".into(),
        ));
    }
    let path = validate_restore_source_path(raw_path)?;
    let target = Path::new(&path);
    if target.components().any(|c| {
        matches!(
            c,
            std::path::Component::CurDir | std::path::Component::ParentDir
        )
    }) {
        return Err(NasError::Denied(
            "ruta de restauración con segmentos relativos no permitida".into(),
        ));
    }
    if path == "/srv/nas" {
        return Err(NasError::Denied(
            "no se puede restaurar sobre el directorio raíz /srv/nas".into(),
        ));
    }
    if let Some(rest) = path.strip_prefix("/srv/nas/") {
        if is_protected_restore_subpath(Path::new(rest)) {
            return Err(NasError::Denied(
                "no se puede restaurar sobre directorios protegidos del sistema".into(),
            ));
        }
    }

    let mut deepest_existing = None;
    for ancestor in target.ancestors() {
        if ancestor == Path::new("/") || ancestor.as_os_str().is_empty() {
            continue;
        }
        match std::fs::symlink_metadata(ancestor) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(NasError::Denied(format!(
                        "no se puede restaurar sobre un enlace simbólico: {}",
                        ancestor.display()
                    )));
                }
                if deepest_existing.is_none() {
                    deepest_existing = Some(ancestor);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(NasError::Io {
                    path: ancestor.to_path_buf(),
                    source: err,
                })
            }
        }
    }

    let resolved = if let Some(existing) = deepest_existing {
        let canon = std::fs::canonicalize(existing).map_err(|source| NasError::Io {
            path: existing.to_path_buf(),
            source,
        })?;
        match target.strip_prefix(existing) {
            Ok(tail) if !tail.as_os_str().is_empty() => canon.join(tail),
            _ => canon,
        }
    } else {
        target.to_path_buf()
    };

    if resolved == Path::new("/srv/nas") {
        return Err(NasError::Denied(
            "no se puede restaurar sobre el directorio raíz /srv/nas".into(),
        ));
    }
    if let Ok(rest) = resolved.strip_prefix("/srv/nas") {
        if !rest.as_os_str().is_empty() && is_protected_restore_subpath(rest) {
            return Err(NasError::Denied(
                "no se puede restaurar sobre directorios protegidos del sistema".into(),
            ));
        }
    }
    Ok(path.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_backup_rechaza_rutas_peligrosas() {
        let runner = Runner::new();
        assert!(restore_backup(&runner, "invalido;tarea", "snap", None).is_err());
        assert!(restore_backup(&runner, "tarea1", "../escape", None).is_err());
        assert!(restore_backup(&runner, "tarea1", "/etc/shadow", None).is_err());
        assert!(restore_backup(&runner, "tarea1", "/srv/nas/SISTEMAS", None).is_err());
        assert!(restore_backup(
            &runner,
            "tarea1",
            "/srv/nas/BACKUPS_PERMANENTES/tarea1/FULL_1",
            Some("/etc")
        )
        .is_err());
        assert!(resolve_safe_restore_target("/tmp").is_err());
        assert!(resolve_safe_restore_target("/tmp/restore_target_prohibido").is_err());
        assert!(resolve_safe_restore_target("/srv/nas/BACKUPS_HISTORICOS/otro").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn restore_rechaza_origen_fuera_de_backups_y_symlinks_en_destino() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("nas-restore-sec-{}-{nanos}", std::process::id()));
        let repo = root.join("BACKUPS_HISTORICOS/demo");
        let snap = repo.join("snapshot_1");
        let outside = root.join("SISTEMAS");
        std::fs::create_dir_all(&snap).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let info = TaskScriptInfo {
            dest_root: root
                .join("BACKUPS_HISTORICOS")
                .to_string_lossy()
                .to_string(),
            perm_root: root
                .join("BACKUPS_PERMANENTES")
                .to_string_lossy()
                .to_string(),
            ..Default::default()
        };
        assert!(resolve_snapshot_dir("demo", "snapshot_1", &info).is_ok());
        assert!(resolve_snapshot_dir("demo", &outside.to_string_lossy(), &info).is_err());

        // Symlink en /tmp debe ser rechazado antes de crear subdirectorios.
        let link_name = format!("nas-restore-sym-{}-{nanos}", std::process::id());
        let link_path = std::env::temp_dir().join(&link_name);
        std::os::unix::fs::symlink(&outside, &link_path).unwrap();
        let target_attempt = format!("{}/sub", link_path.display());
        if target_attempt.starts_with("/tmp/") {
            assert!(resolve_safe_restore_target(&target_attempt).is_err());
        }
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&link_path);
    }

    #[test]
    fn validate_restore_source_path_rechaza_vacio_raiz_y_recorrido() {
        assert!(validate_restore_source_path(None).is_err());
        assert!(validate_restore_source_path(Some("")).is_err());
        assert!(validate_restore_source_path(Some("/")).is_err());
        assert!(validate_restore_source_path(Some("///")).is_err());
        assert!(validate_restore_source_path(Some("relativo/sin/barra")).is_err());
        assert!(validate_restore_source_path(Some("/var/www/../etc")).is_err());
        assert_eq!(
            validate_restore_source_path(Some("/var/www/app/")).expect("válido"),
            "/var/www/app"
        );
    }

    #[cfg(unix)]
    #[test]
    fn validate_local_restore_target_rechaza_raiz_protegidos_y_symlinks() {
        assert!(validate_local_restore_target(Some("/srv/nas")).is_err());
        assert!(validate_local_restore_target(Some("/srv/nas/")).is_err());
        assert!(validate_local_restore_target(Some("/srv/nas/BACKUPS_HISTORICOS/x")).is_err());
        assert!(validate_local_restore_target(Some("/srv/nas/unidades")).is_err());
        assert!(validate_local_restore_target(Some("/srv/nas/unidades/u1")).is_err());
        assert!(validate_local_restore_target(Some(
            "/srv//nas/unidades/u1/BACKUPS_HISTORICOS/sub"
        ))
        .is_err());
        assert!(validate_local_restore_target(Some("/srv/nas/./SISTEMAS")).is_err());
        assert_eq!(
            validate_local_restore_target(Some("/srv/nas/mi_carpeta_nueva_inexistente"))
                .expect("subdirectorio legítimo no existente bajo /srv/nas"),
            "/srv/nas/mi_carpeta_nueva_inexistente"
        );

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base =
            std::env::temp_dir().join(format!("nas-local-restore-{}-{nanos}", std::process::id()));
        let real_dir = base.join("real");
        let link_dir = base.join("link");
        std::fs::create_dir_all(&real_dir).unwrap();
        std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();
        let new_sub = real_dir.join("sub_nuevo");
        assert!(validate_local_restore_target(Some(&new_sub.to_string_lossy())).is_ok());
        let target_via_link = link_dir.join("sub");
        assert!(validate_local_restore_target(Some(&target_via_link.to_string_lossy())).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
