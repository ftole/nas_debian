//! Ejecución de las acciones de `nas helper`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use nas_core::{ApiResponse, NasError, NasResult};
use nas_engine::helpers::{
    accounts, backup, network as net_helper, packages as pkg_helper, samba, security_audit, share,
    storage, terminal,
};
use nas_exec::Runner;

use super::{
    AccountsAction, BackupManageAction, HelperAction, NetworkManageAction, PackageManageAction,
    SecurityAuditAction, StorageApplyAction, TerminalAction,
};

const MAX_HELPER_STDIN_BYTES: usize = 1024 * 1024;
const MAX_HELPER_PASSWORD_BYTES: usize = 8192;

fn read_stdin_bounded(max_bytes: usize) -> NasResult<String> {
    use std::io::Read;
    let mut buffer = Vec::new();
    std::io::stdin()
        .lock()
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buffer)
        .map_err(|e| NasError::io("stdin", e))?;
    if buffer.len() > max_bytes {
        return Err(NasError::Invalid(format!(
            "la entrada por stdin supera el límite máximo permitido ({max_bytes} bytes)"
        )));
    }
    String::from_utf8(buffer)
        .map_err(|_| NasError::Invalid("entrada por stdin no es UTF-8 válido".into()))
}

fn read_stdin_line() -> NasResult<String> {
    let raw = read_stdin_bounded(MAX_HELPER_STDIN_BYTES)?;
    Ok(raw.trim_end_matches(['\r', '\n']).to_string())
}

fn trim_stdin_line(raw: &str) -> String {
    raw.strip_suffix("\r\n")
        .or_else(|| raw.strip_suffix('\n'))
        .unwrap_or(raw)
        .to_string()
}

fn read_stdin_single_line() -> NasResult<String> {
    let raw = read_stdin_bounded(MAX_HELPER_PASSWORD_BYTES)?;
    Ok(trim_stdin_line(&raw))
}

#[cfg(unix)]
fn helper_needs_escape(action: &HelperAction) -> bool {
    match action {
        HelperAction::StorageApply { .. } => true,
        HelperAction::Accounts { action } => !matches!(action, AccountsAction::Status),
        HelperAction::BackupManage { action } => {
            matches!(
                action,
                BackupManageAction::Test { proto, .. } if proto == "cifs"
            ) || matches!(action, BackupManageAction::TestCifs { .. })
        }
        HelperAction::NetworkManage { .. } => true,
        HelperAction::SecurityAudit { action } => !matches!(action, SecurityAuditAction::Status),
        HelperAction::PackageManage { action } => !matches!(action, PackageManageAction::Status),
        _ => false,
    }
}

#[cfg(unix)]
fn is_root() -> bool {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Uid:") {
                let mut parts = rest.split_whitespace();
                let _real = parts.next();
                if let Some(euid) = parts.next() {
                    return euid == "0";
                }
            }
        }
    }
    false
}

#[cfg(unix)]
fn validate_action_before_escape(action: &HelperAction) -> NasResult<()> {
    match action {
        HelperAction::Accounts {
            action:
                AccountsAction::CreateUser {
                    username, password, ..
                },
        } if password != "-" => {
            if !accounts::is_valid_user(username.trim()) {
                return Err(NasError::Invalid(
                    "usuario inválido o reservado del sistema".into(),
                ));
            }
            accounts::validate_password(password)?;
            Err(NasError::Denied(
                "por seguridad, envíe la contraseña por stdin usando '-'".into(),
            ))
        }
        HelperAction::Accounts {
            action:
                AccountsAction::UpdateUser {
                    username, password, ..
                },
        } if password != "-" && password != "--keep-password" && !password.is_empty() => {
            if !accounts::is_valid_user(username.trim()) {
                return Err(NasError::Invalid(
                    "usuario inválido o reservado del sistema".into(),
                ));
            }
            accounts::validate_password(password)?;
            Err(NasError::Denied(
                "por seguridad, envíe la contraseña por stdin usando '-' o '--keep-password'"
                    .into(),
            ))
        }
        HelperAction::BackupManage {
            action:
                BackupManageAction::TestCifs {
                    password: Some(p), ..
                }
                | BackupManageAction::TestSsh {
                    password: Some(p), ..
                },
        } if p != "-" => Err(NasError::Denied(
            "por seguridad, envíe la contraseña por stdin usando '-'".into(),
        )),
        _ => Ok(()),
    }
}

/// Ejecuta una acción de helper.
pub fn run_helper(action: HelperAction, json: bool) -> NasResult<ExitCode> {
    #[cfg(unix)]
    {
        validate_action_before_escape(&action)?;
        if helper_needs_escape(&action)
            && std::env::var("NAS_ESCAPED").as_deref() != Ok("1")
            && is_root()
            && Path::new("/run/systemd/system").exists()
            && Path::new("/run/systemd/private").exists()
        {
            let exe =
                std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/usr/local/bin/nas"));
            let mut cmd = std::process::Command::new("/usr/bin/systemd-run");
            cmd.arg("--quiet")
                .arg("--pipe")
                .arg("--wait")
                .arg("--collect")
                .arg("--setenv=NAS_ESCAPED=1")
                .arg(exe);
            cmd.args(std::env::args().skip(1));
            if let Ok(mut child) = cmd.spawn() {
                let status = child.wait().map_err(|e| NasError::io("systemd-run", e))?;
                return match status.code() {
                    Some(0) => Ok(ExitCode::SUCCESS),
                    Some(code) => Ok(ExitCode::from(u8::try_from(code).unwrap_or(1).max(1))),
                    None => Err(NasError::Denied(
                        "el proceso escapado en systemd-run fue terminado por señal".into(),
                    )),
                };
            }
        }
    }

    let runner = Runner::new();

    let output_msg = match action {
        HelperAction::SambaApply { staged_file } => {
            samba::apply_staged_samba(&runner, &staged_file)?
        }
        HelperAction::ShareDir {
            name,
            unit,
            pos_name,
            pos_unit,
        } => {
            let final_name = name.or(pos_name).ok_or_else(|| {
                NasError::Invalid("falta nombre de recurso (--name o posicional)".into())
            })?;
            let final_unit = unit.or(pos_unit);
            share::create_share_dir(&runner, &final_name, final_unit.as_deref())?
        }
        HelperAction::ShareAcl {
            path,
            principal,
            level,
            pos_path,
            pos_principal,
            pos_level,
        } => {
            let final_path = path.or(pos_path).ok_or_else(|| {
                NasError::Invalid("falta ruta de recurso (--path o posicional)".into())
            })?;
            let final_principal = principal.or(pos_principal).ok_or_else(|| {
                NasError::Invalid("falta principal (--principal o posicional)".into())
            })?;
            let final_level = level
                .or(pos_level)
                .ok_or_else(|| NasError::Invalid("falta nivel (--level o posicional)".into()))?;
            share::apply_share_acl(&runner, &final_path, &final_principal, &final_level)?
        }
        HelperAction::Accounts { action } => match action {
            AccountsAction::CreateUser {
                username,
                full_name,
                password,
                admin,
                web,
                samba,
                groups,
            } => {
                let pass = if password == "-" {
                    read_stdin_single_line()?
                } else {
                    if !accounts::is_valid_user(username.trim()) {
                        return Err(NasError::Invalid(
                            "usuario inválido o reservado del sistema".into(),
                        ));
                    }
                    accounts::validate_password(&password)?;
                    return Err(NasError::Denied(
                        "por seguridad, envíe la contraseña por stdin usando '-'".into(),
                    ));
                };
                let group_vec: Vec<String> = groups
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                accounts::create_user(
                    &runner,
                    &accounts::CreateUserArgs {
                        username,
                        full_name,
                        password: pass,
                        admin: admin == "1",
                        web: web == "1",
                        samba: samba == "1",
                        groups: group_vec,
                    },
                )?
            }
            AccountsAction::UpdateUser {
                username,
                full_name,
                password,
                admin,
                web,
                samba,
                groups,
            } => {
                let pass = if password == "-" {
                    let s = read_stdin_single_line()?;
                    if s.is_empty() {
                        None
                    } else {
                        Some(s)
                    }
                } else if password == "--keep-password" || password.is_empty() {
                    None
                } else {
                    if !accounts::is_valid_user(username.trim()) {
                        return Err(NasError::Invalid(
                            "usuario inválido o reservado del sistema".into(),
                        ));
                    }
                    accounts::validate_password(&password)?;
                    return Err(NasError::Denied(
                        "por seguridad, envíe la contraseña por stdin usando '-' o '--keep-password'".into(),
                    ));
                };
                let group_vec: Vec<String> = groups
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                accounts::update_user(
                    &runner,
                    &accounts::UpdateUserArgs {
                        username,
                        full_name,
                        password: pass,
                        admin: admin == "1",
                        web: web == "1",
                        samba: samba == "1",
                        groups: group_vec,
                    },
                )?
            }
            AccountsAction::ToggleUser { username, enable } => {
                let is_enable = enable != "0";
                accounts::toggle_user(&runner, &username, is_enable)?
            }
            AccountsAction::DeleteUser { username } => accounts::delete_user(&runner, &username)?,
            AccountsAction::CreateGroup { group } => accounts::create_group(&runner, &group)?,
            AccountsAction::RenameGroup { old, new } => {
                accounts::rename_group(&runner, &old, &new)?
            }
            AccountsAction::DeleteGroup { group } => accounts::delete_group(&runner, &group)?,
            AccountsAction::AddGroupMember { username, group } => {
                accounts::add_group_member(&runner, &username, &group)?
            }
            AccountsAction::RemoveGroupMember { username, group } => {
                accounts::remove_group_member(&runner, &username, &group)?
            }
            AccountsAction::Status => accounts::accounts_status(&runner)?,
        },
        HelperAction::BackupManage { action } => match action {
            BackupManageAction::Install { id } => backup::install_backup_task(&runner, &id)?,
            BackupManageAction::InstallSpec {
                skip_initial_freeze,
            } => {
                let raw = read_stdin_line()?;
                let spec: nas_engine::backup_spec::BackupSpec = serde_json::from_str(&raw)
                    .map_err(|e| NasError::Invalid(format!("especificación JSON inválida: {e}")))?;
                backup::install_backup_spec_with_options(&runner, &spec, skip_initial_freeze)?
            }
            BackupManageAction::WriteCron {
                id,
                file,
                content,
                pos_file,
            } => {
                let (f, c) = if let Some(p) = pos_file {
                    if p.to_string_lossy() == "-" {
                        let text = read_stdin_line()?;
                        (None, Some(text))
                    } else {
                        (Some(p), None)
                    }
                } else {
                    (file, content)
                };
                backup::write_cron(&id, f.as_deref(), c.as_deref())?
            }
            BackupManageAction::DeleteCron { id } => backup::delete_cron(&id)?,
            BackupManageAction::WriteCred {
                id,
                file,
                content,
                pos_file,
            } => {
                let (f, c) = if let Some(p) = pos_file {
                    if p.to_string_lossy() == "-" {
                        let text = read_stdin_line()?;
                        (None, Some(text))
                    } else {
                        (Some(p), None)
                    }
                } else if let Some(c_val) = content {
                    if c_val == "-" {
                        let text = read_stdin_line()?;
                        (file, Some(text))
                    } else {
                        return Err(NasError::Denied(
                            "por seguridad, envíe el contenido por stdin usando '-' en lugar de --content".into(),
                        ));
                    }
                } else if file.is_some() {
                    (file, None)
                } else {
                    let text = read_stdin_line()?;
                    (None, Some(text))
                };
                backup::write_cred(&id, f.as_deref(), c.as_deref())?
            }
            BackupManageAction::DeleteCred { id } => backup::delete_cred(&id)?,
            BackupManageAction::RunManual { id } => backup::run_backup_task(&runner, &id)?,
            BackupManageAction::Stop { id } => backup::stop_backup_task(&runner, &id)?,
            BackupManageAction::Logs { id, lines } => backup::backup_logs(&id, Some(lines))?,
            BackupManageAction::Delete { id } => backup::delete_backup_task(&id)?,
            BackupManageAction::TestCifs {
                host,
                share,
                user,
                password,
            } => {
                let pass = match password.as_deref() {
                    Some("-") | None => read_stdin_line()?,
                    Some(_) => {
                        return Err(NasError::Denied(
                            "por seguridad, envíe la contraseña por stdin usando '-'".into(),
                        ));
                    }
                };
                backup::test_cifs_conn(&runner, &host, &share, &user, &pass)?
            }
            BackupManageAction::TestSsh {
                host,
                port,
                user,
                password,
            } => {
                let pass = match password.as_deref() {
                    Some("-") | None => read_stdin_line()?,
                    Some(_) => {
                        return Err(NasError::Denied(
                            "por seguridad, envíe la contraseña por stdin usando '-'".into(),
                        ));
                    }
                };
                backup::test_ssh_conn(&runner, &host, port, &user, &pass)?
            }
            BackupManageAction::Test {
                proto,
                host,
                target,
                port,
                user,
            } => {
                let pass = read_stdin_line()?;
                match proto.as_str() {
                    "cifs" => backup::test_cifs_conn(&runner, &host, &target, &user, &pass)?,
                    "ssh" => backup::test_ssh_conn(&runner, &host, port, &user, &pass)?,
                    "local" => {
                        let p = Path::new(&target);
                        if !p.is_dir() || target.contains("..") {
                            return Err(NasError::Invalid(format!(
                                "ruta local inexistente o inválida: {target}"
                            )));
                        }
                        format!("ruta local verificada: {target}")
                    }
                    other => {
                        return Err(NasError::Invalid(format!(
                            "protocolo no soportado: {other}"
                        )))
                    }
                }
            }
            BackupManageAction::Freeze { id, tag } => {
                let info = backup::freeze_backup_task(&runner, &id, tag.as_deref())?;
                serde_json::to_string(&info)
                    .unwrap_or_else(|_| "Respaldo permanente creado".to_string())
            }
            BackupManageAction::ListPermanent { id } => {
                let list = backup::list_permanent_backups(id.as_deref())?;
                serde_json::to_string(&list).unwrap_or_else(|_| "[]".to_string())
            }
            BackupManageAction::Restore {
                id,
                snapshot,
                target,
            } => backup::restore_backup(&runner, &id, &snapshot, target.as_deref())?,
            BackupManageAction::DeletePermanent { id, name } => {
                backup::delete_permanent_backup(&runner, &id, &name)?
            }
            BackupManageAction::MigratePermanent {
                id,
                source_unit,
                target_unit,
            } => {
                let paths = nas_core::NasPaths::from_env();
                backup::launch_permanent_migration(
                    &runner,
                    &paths,
                    &id,
                    &source_unit,
                    &target_unit,
                )?
            }
            BackupManageAction::MigratePermanentWorker {
                id,
                source_unit,
                target_unit,
            } => {
                let paths = nas_core::NasPaths::from_env();
                let st = backup::execute_permanent_migration(
                    &runner,
                    &paths,
                    &id,
                    &source_unit,
                    &target_unit,
                )?;
                st.message
            }
        },
        HelperAction::StorageApply { action } => match action {
            StorageApplyAction::WipeDisk { confirm, device } => {
                storage::wipe_disk(&runner, &confirm, &device)?
            }
            StorageApplyAction::FormatSingle {
                confirm,
                device,
                fstype,
                unmount,
            } => storage::format_single(&runner, &confirm, &device, Some(&fstype), unmount == "1")?,
            StorageApplyAction::SetupLvm {
                confirm,
                disk,
                vg,
                lv,
                size,
                fstype,
                unmount,
            } => storage::setup_lvm(
                &runner,
                &confirm,
                &disk,
                &vg,
                &lv,
                Some(&size),
                Some(&fstype),
                unmount == "1",
            )?,
            StorageApplyAction::ExtendPool { confirm, device } => {
                storage::extend_pool(&runner, &confirm, &device)?
            }
            StorageApplyAction::ExtendPoolTarget {
                confirm,
                target,
                device,
                metadata_raid1,
            } => storage::extend_pool_target(
                &runner,
                &confirm,
                &target,
                &device,
                metadata_raid1 == "1",
            )?,
            StorageApplyAction::CreatePool {
                confirm,
                target,
                mode,
                devices,
                unmount,
            } => {
                let devs: Vec<String> = devices
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                storage::create_pool(&runner, &confirm, &target, &mode, &devs, unmount == "1")?
            }
            StorageApplyAction::SanitizeFstab { confirm } => {
                storage::sanitize_fstab(&runner, &confirm)?
            }
            StorageApplyAction::CreateSubvolume { confirm, name } => {
                storage::create_subvolume(&runner, &confirm, &name)?
            }
            StorageApplyAction::DeleteSubvolume { confirm, name } => {
                storage::delete_subvolume(&runner, &confirm, &name)?
            }
            StorageApplyAction::MountUnit {
                confirm,
                device,
                unit,
                fstype,
            } => storage::mount_unit(&runner, &confirm, &device, &unit, Some(&fstype))?,
            StorageApplyAction::UmountUnit { confirm, unit } => {
                storage::umount_unit(&runner, &confirm, &unit)?
            }
            StorageApplyAction::RemovePoolDevice {
                confirm,
                target,
                device,
            } => storage::remove_pool_device(&runner, &confirm, &target, &device)?,
            StorageApplyAction::ScrubUnitStatus { unit } => {
                storage::scrub_unit_status(&runner, &unit)?
            }
            StorageApplyAction::ScrubUnitStart { unit } => {
                storage::scrub_unit_start(&runner, &unit)?
            }
            StorageApplyAction::TrimUnit { unit } => storage::trim_unit(&runner, &unit)?,
            StorageApplyAction::SetWriteCache {
                confirm,
                device,
                mode,
            } => {
                let enabled = match mode.trim().to_ascii_lowercase().as_str() {
                    "on" | "1" | "true" => true,
                    "off" | "0" | "false" => false,
                    _ => {
                        return Err(NasError::Invalid(
                            "modo write-cache inválido (usa 'on' o 'off')".into(),
                        ))
                    }
                };
                storage::set_write_cache(&runner, &confirm, &device, enabled)?
            }
            StorageApplyAction::SmartHealth { device } => {
                if !nas_engine::storage::is_valid_device(&device) {
                    return Err(NasError::Invalid("dispositivo inválido para SMART".into()));
                }
                let health = nas_engine::storage::check_block_health_direct(&runner, &device);
                serde_json::to_string(&health).map_err(|e| NasError::Invalid(e.to_string()))?
            }
            StorageApplyAction::WriteCacheStatus { device } => {
                if !nas_engine::storage::is_valid_device(&device) {
                    return Err(NasError::Invalid(
                        "dispositivo inválido para write-cache".into(),
                    ));
                }
                let probe = nas_engine::storage::inspect_write_cache_direct(&runner, &device);
                serde_json::to_string(&probe).map_err(|e| NasError::Invalid(e.to_string()))?
            }
            StorageApplyAction::UpsConfigure {
                confirm,
                min_battery_pct,
            } => nas_engine::ups::configure_usb(&runner, &confirm, min_battery_pct)?,
            StorageApplyAction::UpsDisable { confirm } => {
                nas_engine::ups::disable(&runner, &confirm)?
            }
        },
        HelperAction::Terminal { user, action } => match action {
            TerminalAction::Start { cols, rows } => {
                terminal::start_terminal(&runner, &user, Some(cols), Some(rows))?
            }
            TerminalAction::Keys { input, enter } => {
                terminal::send_terminal_keys(&runner, &user, &input, enter)?;
                String::new()
            }
            TerminalAction::Raw { input } => {
                terminal::send_terminal_keys(&runner, &user, &input, false)?;
                String::new()
            }
            TerminalAction::RawEnter { input } => {
                terminal::send_terminal_keys(&runner, &user, &input, true)?;
                String::new()
            }
            TerminalAction::Key { key_name } => {
                terminal::send_terminal_special_key(&runner, &user, &key_name)?;
                String::new()
            }
            TerminalAction::Capture => terminal::capture_terminal(&runner, &user)?,
            TerminalAction::Resize { cols, rows } => {
                terminal::resize_terminal(&runner, &user, cols, rows)?;
                String::new()
            }
            TerminalAction::Kill => {
                terminal::kill_terminal(&runner, &user)?;
                String::new()
            }
            TerminalAction::Exists => {
                let exists = terminal::terminal_exists(&runner, &user)?;
                if !exists {
                    return Ok(ExitCode::FAILURE);
                }
                String::new()
            }
        },
        HelperAction::PurgeRecycle { days } => share::purge_recycle(&runner, days)?,
        HelperAction::BackupDedupMigration => run_backup_dedup_migration_helper(&runner)?,
        HelperAction::FilesDelete => run_files_delete_helper(&runner)?,
        HelperAction::NetworkManage { action } => {
            let paths = nas_core::NasPaths::from_env();
            match action {
                NetworkManageAction::SetDns { servers } => {
                    net_helper::set_dns_servers(&paths, &servers)?
                }
                NetworkManageAction::SetWorkgroup { workgroup } => {
                    net_helper::set_workgroup(&runner, &paths, &workgroup)?
                }
                NetworkManageAction::ControlDiscovery { service, action } => {
                    net_helper::control_discovery_service(&runner, &service, &action)?
                }
                NetworkManageAction::ApplyInterface {
                    iface,
                    mode,
                    address,
                    gateway,
                    mtu,
                } => {
                    let pending = net_helper::apply_interface_config(
                        &runner,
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
                NetworkManageAction::ConfirmPending => {
                    net_helper::confirm_pending_network(&runner, &paths)?
                }
                NetworkManageAction::RollbackPending => {
                    net_helper::rollback_pending_network(&runner, &paths)?
                }
                NetworkManageAction::FirewallList => {
                    let st = net_helper::list_firewall_rules(&runner);
                    serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
                }
                NetworkManageAction::AllowPort {
                    port,
                    proto,
                    comment,
                } => net_helper::open_firewall_port(&runner, port, &proto, &comment)?,
                NetworkManageAction::RemovePort { port, proto } => {
                    net_helper::remove_firewall_port(&runner, port, &proto)?
                }
            }
        }
        HelperAction::SecurityAudit { action } => {
            let paths = nas_core::NasPaths::from_env();
            match action {
                SecurityAuditAction::Run { mode } => {
                    let st = security_audit::launch_security_audit(&runner, &paths, &mode)?;
                    serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
                }
                SecurityAuditAction::Worker { mode } => {
                    let st = security_audit::execute_security_audit_worker(&runner, &paths, &mode)?;
                    serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
                }
                SecurityAuditAction::Status => {
                    let st = security_audit::read_security_audit_state(&runner, &paths);
                    serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
                }
            }
        }
        HelperAction::PackageManage { action } => {
            let paths = nas_core::NasPaths::from_env();
            match action {
                PackageManageAction::Status => {
                    let st = pkg_helper::collect_packages_overview(&runner, &paths);
                    serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
                }
                PackageManageAction::Check => {
                    let st = pkg_helper::launch_package_action(&runner, &paths, "check", None)?;
                    serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
                }
                PackageManageAction::UpgradeOne { package } => {
                    let st = pkg_helper::launch_package_action(
                        &runner,
                        &paths,
                        "upgrade_one",
                        Some(&package),
                    )?;
                    serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
                }
                PackageManageAction::UpgradeAll => {
                    let st =
                        pkg_helper::launch_package_action(&runner, &paths, "upgrade_all", None)?;
                    serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
                }
                PackageManageAction::Worker { mode, package } => {
                    let st = pkg_helper::execute_package_worker(
                        &runner,
                        &paths,
                        &mode,
                        package.as_deref(),
                    )?;
                    serde_json::to_string(&st).map_err(|e| NasError::Invalid(e.to_string()))?
                }
            }
        }
    };

    if json {
        let resp = ApiResponse::ok(output_msg.clone(), "Operación de helper completada");
        println!("{}", serde_json::to_string_pretty(&resp)?);
    } else if !output_msg.is_empty() {
        println!("{output_msg}");
    }

    Ok(ExitCode::SUCCESS)
}

fn run_backup_dedup_migration_helper(runner: &Runner) -> NasResult<String> {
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

fn run_files_delete_helper(runner: &Runner) -> NasResult<String> {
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

#[cfg(all(test, unix))]
mod tests {
    use super::{helper_needs_escape, trim_stdin_line, AccountsAction, HelperAction};

    #[test]
    fn cuentas_mutantes_escapan_y_status_no() {
        assert!(helper_needs_escape(&HelperAction::Accounts {
            action: AccountsAction::CreateUser {
                username: "operador1".into(),
                full_name: "Operador".into(),
                password: "-".into(),
                admin: "0".into(),
                web: "1".into(),
                samba: "0".into(),
                groups: String::new(),
            },
        }));
        assert!(helper_needs_escape(&HelperAction::Accounts {
            action: AccountsAction::ToggleUser {
                username: "operador1".into(),
                enable: "0".into(),
            },
        }));
        assert!(helper_needs_escape(&HelperAction::Accounts {
            action: AccountsAction::CreateGroup {
                group: "grp_ventas".into(),
            },
        }));
        assert!(!helper_needs_escape(&HelperAction::Accounts {
            action: AccountsAction::Status,
        }));
    }

    #[test]
    fn recorta_saltos_de_linea_en_stdin() {
        assert_eq!(trim_stdin_line("ClaveSegura1!\r\n"), "ClaveSegura1!");
        assert_eq!(trim_stdin_line("ClaveSegura1!\n"), "ClaveSegura1!");
        assert_eq!(
            trim_stdin_line("Clave123\nroot:hack\n"),
            "Clave123\nroot:hack"
        );
        assert_eq!(trim_stdin_line("Clave123\n\n"), "Clave123\n");
    }
}
