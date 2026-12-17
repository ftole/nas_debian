use nas_core::NasError;

use crate::routes::common::run_nas_helper;

use super::ShareBody;

pub fn share_path(name: &str, unit: &str) -> String {
    if unit.is_empty() || unit == "principal" {
        format!("/srv/nas/{name}")
    } else {
        format!("/srv/nas/unidades/{unit}/{name}")
    }
}

pub fn normalize_group(group: &str) -> String {
    let trimmed = group.trim();
    if trimmed.starts_with('@') {
        trimmed.to_string()
    } else {
        format!("@{trimmed}")
    }
}

pub fn share_spec(body: &ShareBody, path: &str) -> nas_engine::samba::ShareSpec {
    let groups: Vec<String> = body.groups.iter().map(|g| normalize_group(g)).collect();
    let write = if body.write_group.trim().is_empty() {
        None
    } else {
        Some(normalize_group(&body.write_group))
    };

    let read_only = body.scheme == 3;
    let guest_ok = body.scheme == 4;
    let write_list = if body.scheme == 2 {
        write.into_iter().collect()
    } else if body.scheme == 1 {
        groups.clone()
    } else {
        Vec::new()
    };

    nas_engine::samba::ShareSpec {
        name: body.name.trim().to_string(),
        path: path.to_string(),
        read_only,
        browseable: !body.hidden,
        guest_ok,
        valid_users: if guest_ok { Vec::new() } else { groups },
        write_list: if read_only || guest_ok {
            Vec::new()
        } else {
            write_list
        },
        comment: body.comment.clone(),
    }
}

pub fn validate_share_spec(spec: &nas_engine::samba::ShareSpec) -> Result<(), NasError> {
    nas_engine::samba::validate_name(&spec.name)?;
    nas_engine::samba::validate_path(&spec.path)?;
    nas_engine::samba::validate_comment(&spec.comment)?;
    for entry in spec.valid_users.iter().chain(spec.write_list.iter()) {
        nas_engine::samba::validate_principal(entry)?;
    }
    Ok(())
}

fn staging_entropy_hex() -> String {
    use std::io::Read;
    let mut buf = [0u8; 8];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        if f.read_exact(&mut buf).is_ok() {
            return buf.iter().map(|b| format!("{b:02x}")).collect();
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:08x}{:08x}", std::process::id(), nanos as u64)
}

fn write_exclusive_smb_stage(
    dir: &std::path::Path,
    conf: &str,
) -> Result<std::path::PathBuf, String> {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;

    std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    let meta = std::fs::symlink_metadata(dir).map_err(|error| error.to_string())?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("directorio de staging SMB inválido".to_string());
    }

    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S%3f");
    for _ in 0..8 {
        let rand_hex = staging_entropy_hex();
        let staged = dir.join(format!("smbconf_{stamp}_{rand_hex}"));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        opts.mode(0o600);
        match opts.open(&staged) {
            Ok(mut file) => {
                if let Err(err) = file
                    .write_all(conf.as_bytes())
                    .and_then(|()| file.sync_all())
                {
                    let _ = std::fs::remove_file(&staged);
                    return Err(err.to_string());
                }
                return Ok(staged);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.to_string()),
        }
    }
    Err("no se pudo crear archivo temporal exclusivo para smb.conf".to_string())
}

pub fn stage_and_apply(conf: &str) -> Result<(), String> {
    let dir = std::path::Path::new("/var/lib/nas/staging");
    let staged = write_exclusive_smb_stage(dir, conf)?;

    let staged_str = staged.to_string_lossy().to_string();
    match run_nas_helper("samba-apply", &[&staged_str], None, 60) {
        Ok(_) => Ok(()),
        Err(err) => {
            let _ = std::fs::remove_file(&staged);
            Err(err)
        }
    }
}

pub fn apply_acl(path: &str, principal: &str, level: &str) -> Result<(), String> {
    run_nas_helper(
        "share-acl",
        &[path, principal.trim_start_matches('@'), level],
        None,
        120,
    )
    .map(|_| ())
}

pub fn create_share_dir(name: &str, unit: &str) -> Result<(), String> {
    run_nas_helper(
        "share-dir",
        &[name, if unit.is_empty() { "principal" } else { unit }],
        None,
        30,
    )
    .map(|_| ())
}

pub fn apply_spec_acls(spec: &nas_engine::samba::ShareSpec) {
    for group in &spec.valid_users {
        let level = if spec.write_list.contains(group) {
            "write"
        } else {
            "read"
        };
        if apply_acl(&spec.path, group, level).is_err() {
            eprintln!("aviso: no se pudo aplicar ACL de {group} en {}", spec.path);
        }
    }
    for group in spec
        .write_list
        .iter()
        .filter(|entry| !spec.valid_users.contains(entry))
    {
        if apply_acl(&spec.path, group, "write").is_err() {
            eprintln!("aviso: no se pudo aplicar ACL de {group} en {}", spec.path);
        }
    }
}

/// Revoca las ACLs POSIX de los principais retirados de un recurso.
pub fn revoke_removed_acls(
    previous: &nas_engine::parsers::smb::Share,
    spec: &nas_engine::samba::ShareSpec,
) {
    let keep: std::collections::HashSet<&str> = spec
        .valid_users
        .iter()
        .chain(spec.write_list.iter())
        .map(|entry| entry.trim_start_matches('@'))
        .chain(std::iter::once("grp_samba"))
        .collect();

    let mut removed: Vec<String> = Vec::new();
    for entry in previous
        .valid_users
        .iter()
        .chain(previous.write_list.iter())
    {
        let name = entry.trim_start_matches('@').to_string();
        if !name.is_empty() && !keep.contains(name.as_str()) && !removed.contains(&name) {
            removed.push(name);
        }
    }

    for name in removed {
        let ok = apply_acl(&spec.path, &name, "none");
        if ok.is_err() {
            eprintln!(
                "aviso: no se pudo revocar la ACL de {name} en {}",
                spec.path
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::write_exclusive_smb_stage;

    #[test]
    fn write_exclusive_smb_stage_crea_archivo_0600_sin_symlinks() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let guard = crate::TestDirGuard(
            std::env::temp_dir().join(format!("nas-smb-stage-{}-{nanos}", std::process::id())),
        );
        let staged =
            write_exclusive_smb_stage(&guard.0, "[global]\nworkgroup = WORKGROUP\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&staged).unwrap(),
            "[global]\nworkgroup = WORKGROUP\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&staged).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}
