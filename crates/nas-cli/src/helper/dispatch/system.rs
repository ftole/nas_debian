//! Despachadores de sistema para red, auditoría de seguridad, paquetes, migración y borrado privilegiado.

use std::path::Path;

use nas_core::{NasError, NasResult};
use nas_engine::helpers::{network as net_helper, packages as pkg_helper, security_audit, share};
use nas_exec::Runner;

use super::{
    is_root, read_stdin_bounded, NetworkManageAction, PackageManageAction, SecurityAuditAction,
    MAX_HELPER_PASSWORD_BYTES,
};

pub(super) fn run_network_manage(
    runner: &Runner,
    action: NetworkManageAction,
) -> NasResult<String> {
    let paths = nas_core::NasPaths::from_env();
    Ok(match action {
        NetworkManageAction::SetDns { servers } => net_helper::set_dns_servers(&paths, &servers)?,
        NetworkManageAction::SetWorkgroup { workgroup } => {
            net_helper::set_workgroup(runner, &paths, &workgroup)?
        }
        NetworkManageAction::ControlDiscovery { service, action } => {
            net_helper::control_discovery_service(runner, &service, &action)?
        }
        NetworkManageAction::ApplyInterface {
            iface,
            mode,
            address,
            gateway,
            mtu,
        } => {
            let pending = net_helper::apply_interface_config(
                runner,
                &paths,
                net_helper::ApplyInterfaceRequest {
                    iface: &iface,
                    mode: &mode,
                    address: address.as_deref(),
                    gateway: gateway.as_deref(),
                    mtu,
                },
            )?;
            serde_json::to_string(&pending).map_err(|e| NasError::Invalid(e.to_string()))?
        }
        NetworkManageAction::ConfirmPending => net_helper::confirm_pending_network(runner, &paths)?,
        NetworkManageAction::RollbackPending => {
            net_helper::rollback_pending_network(runner, &paths)?
        }
        NetworkManageAction::FirewallList => {
            let st = net_helper::list_firewall_rules(runner);
            serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
        }
        NetworkManageAction::AllowPort {
            port,
            proto,
            comment,
        } => net_helper::open_firewall_port(runner, port, &proto, &comment)?,
        NetworkManageAction::RemovePort { port, proto } => {
            net_helper::remove_firewall_port(runner, port, &proto)?
        }
    })
}

pub(super) fn run_security_audit(
    runner: &Runner,
    action: SecurityAuditAction,
) -> NasResult<String> {
    let paths = nas_core::NasPaths::from_env();
    Ok(match action {
        SecurityAuditAction::Run { mode } => {
            let st = security_audit::launch_security_audit(runner, &paths, &mode)?;
            serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
        }
        SecurityAuditAction::Worker { mode } => {
            let st = security_audit::execute_security_audit_worker(runner, &paths, &mode)?;
            serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
        }
        SecurityAuditAction::Status => {
            let st = security_audit::read_security_audit_state(runner, &paths);
            serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
        }
    })
}

pub(super) fn run_package_manage(
    runner: &Runner,
    action: PackageManageAction,
) -> NasResult<String> {
    let paths = nas_core::NasPaths::from_env();
    Ok(match action {
        PackageManageAction::Status => {
            let st = pkg_helper::collect_packages_overview(runner, &paths);
            serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
        }
        PackageManageAction::Check => {
            let st = pkg_helper::launch_package_action(runner, &paths, "check", None)?;
            serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
        }
        PackageManageAction::UpgradeOne { package } => {
            let st =
                pkg_helper::launch_package_action(runner, &paths, "upgrade_one", Some(&package))?;
            serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
        }
        PackageManageAction::UpgradeAll => {
            let st = pkg_helper::launch_package_action(runner, &paths, "upgrade_all", None)?;
            serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
        }
        PackageManageAction::Worker { mode, package } => {
            let st = pkg_helper::execute_package_worker(runner, &paths, &mode, package.as_deref())?;
            serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
        }
    })
}

pub(super) fn run_backup_dedup_migration_helper(runner: &Runner) -> NasResult<String> {
    #[cfg(unix)]
    if !is_root() {
        return Err(NasError::Denied(
            "se requieren privilegios de superusuario para ejecutar la migración de respaldos"
                .into(),
        ));
    }

    let runners = nas_engine::backup_dedup::repair_runners(runner, Path::new("/usr/local/bin"))?;
    let marker = Path::new("/var/lib/nas").join(nas_engine::backup_dedup::DEDUP_MIGRATION_MARKER);
    if marker.is_file() {
        return Ok(format!(
            "Runners actualizados ({}); migración de deduplicación ya completada",
            runners.updated.len()
        ));
    }

    let has_backup_dirs = Path::new("/srv/nas/BACKUPS_HISTORICOS").is_dir()
        || Path::new("/srv/nas/BACKUPS_PERMANENTES").is_dir()
        || Path::new("/srv/nas/unidades").is_dir();
    if !has_backup_dirs {
        return Ok(format!(
            "Runners actualizados ({}); sin directorios de respaldo para deduplicar",
            runners.updated.len()
        ));
    }

    if Path::new("/run/systemd/system").exists() && Path::new("/run/systemd/private").exists() {
        let args = nas_engine::backup_dedup::migration_systemd_run_args("/usr/local/bin/nas");
        let cmd = args[0].clone();
        let out = runner.run(
            &nas_exec::CommandSpec::new(&cmd)
                .args(&args[1..])
                .timeout(std::time::Duration::from_secs(30)),
        );
        return match out {
            Ok(res) if res.is_success() => Ok(format!(
                "Runners actualizados ({}); unidad nas-backup-dedup-migration iniciada en segundo plano",
                runners.updated.len()
            )),
            Ok(res)
                if res.stderr.contains("already exists")
                    || res.stdout.contains("already exists") =>
            {
                Ok(format!(
                    "Runners actualizados ({}); migración ya en ejecución",
                    runners.updated.len()
                ))
            }
            Ok(res) => Err(NasError::Denied(format!(
                "no se pudo lanzar nas-backup-dedup-migration vía systemd-run: {}",
                if res.stderr.trim().is_empty() {
                    res.stdout.trim()
                } else {
                    res.stderr.trim()
                }
            ))),
            Err(err) => Err(NasError::Denied(format!(
                "error al invocar systemd-run para nas-backup-dedup-migration: {err}"
            ))),
        };
    }

    let report = nas_engine::backup_dedup::run_dedup_migration_if_needed(
        runner,
        &nas_engine::backup_dedup::MigrationOptions::default(),
    )?;
    let hardlinks = report.dedup.as_ref().map_or(0, |d| d.total_hardlinks);
    Ok(format!(
        "Runners actualizados ({}); deduplicación ejecutada ({hardlinks} hardlinks)",
        runners.updated.len()
    ))
}

pub(super) fn run_files_delete_helper(runner: &Runner) -> NasResult<String> {
    let raw = read_stdin_bounded(MAX_HELPER_PASSWORD_BYTES)?;
    let req: share::PrivilegedDeleteRequest = serde_json::from_str(raw.trim())
        .map_err(|e| NasError::Invalid(format!("JSON de borrado privilegiado inválido: {e}")))?;
    let paths = nas_core::NasPaths::from_env();
    let res = share::privileged_delete_file(runner, &paths.data_root, &req);

    let actor = if req.web_user.trim().is_empty() {
        "helper"
    } else {
        req.web_user.trim()
    };
    let status = if res.is_ok() { "SUCCESS" } else { "FAILED" };
    let (audit_action, audit_target) = match req.action {
        share::PrivilegedFileAction::Trash => ("file_trash_privileged", req.path.as_str()),
        share::PrivilegedFileAction::Delete => ("file_delete_privileged", req.path.as_str()),
        share::PrivilegedFileAction::PurgeTrash => {
            ("trash_purge_privileged", req.trash_id.as_str())
        }
        share::PrivilegedFileAction::RestoreTrash => {
            ("trash_restore_privileged", req.trash_id.as_str())
        }
        share::PrivilegedFileAction::EmptyTrash => ("trash_empty_privileged", "*"),
    };
    let detail = format!(
        "os_user={} ip={}",
        req.auth_user.trim(),
        req.origin_ip.trim()
    );
    let log = nas_audit::AuditLog::new(paths.audit_log());
    let _ = log.append(nas_audit::AuditEntry::new(
        actor,
        "files",
        audit_action,
        audit_target,
        status,
        &detail,
    ));

    res
}
