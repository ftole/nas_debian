//! Configuración del servicio `wsdd2` para descubrimiento en redes Windows.

use std::path::Path;
use std::time::Duration;

use nas_core::{NasError, NasResult};
use nas_exec::{CommandSpec, Runner, SudoMode};

/// Detecta la ruta real del binario `wsdd2` en Debian (`/usr/sbin/wsdd2` o `/usr/bin/wsdd2`).
pub fn detect_wsdd2_bin() -> &'static str {
    for candidate in ["/usr/sbin/wsdd2", "/usr/bin/wsdd2"] {
        if Path::new(candidate).is_file() {
            return candidate;
        }
    }
    "/usr/sbin/wsdd2"
}

fn ipv6_disabled_in_kernel() -> bool {
    std::fs::read_to_string("/proc/sys/net/ipv6/conf/all/disable_ipv6")
        .map(|raw| raw.trim() == "1")
        .unwrap_or(false)
}

fn validate_wsdd2_token<'a>(field: &str, value: &'a str) -> NasResult<&'a str> {
    let clean = value.trim();
    if clean.is_empty() || clean.len() > 64 {
        return Err(NasError::Invalid(format!(
            "{field} inválido para wsdd2: debe tener entre 1 y 64 caracteres"
        )));
    }
    if !clean
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(NasError::Invalid(format!(
            "{field} inválido para wsdd2: solo se permiten caracteres alfanuméricos, '-', '_' y '.'"
        )));
    }
    Ok(clean)
}

/// Genera el contenido del override de `wsdd2` especificando binario y modo IPv4.
pub fn wsdd2_override_content_with_opts(
    bin_path: &str,
    netbios: &str,
    workgroup: &str,
    ipv4_only: bool,
) -> String {
    let proto_flag = if ipv4_only { "-4 " } else { "" };
    format!(
        "[Service]\nExecStart=\nExecStart={bin_path} {proto_flag}-N {netbios} -G {workgroup} -H {netbios}\n",
    )
}

/// Genera el contenido del override de `wsdd2`.
pub fn wsdd2_override_content(netbios: &str, workgroup: &str) -> String {
    wsdd2_override_content_with_opts(
        detect_wsdd2_bin(),
        netbios,
        workgroup,
        ipv6_disabled_in_kernel(),
    )
}

/// Configura el override de `wsdd2` en el sistema.
pub fn configure_wsdd2(runner: &Runner, netbios: &str, workgroup: &str) -> NasResult<String> {
    let netbios = validate_wsdd2_token("nombre NetBIOS", netbios)?;
    let workgroup = validate_wsdd2_token("grupo de trabajo", workgroup)?;
    let ipv4_only = ipv6_disabled_in_kernel();
    let proto_flag = if ipv4_only { "-4 " } else { "" };

    let default_content =
        format!("WSDD2_OPTS=\"{proto_flag}-N {netbios} -G {workgroup} -H {netbios}\"\n");
    let override_content =
        wsdd2_override_content_with_opts(detect_wsdd2_bin(), netbios, workgroup, ipv4_only);

    runner
        .run(
            &CommandSpec::new("mkdir")
                .args(["-p", "/etc/systemd/system/wsdd2.service.d"])
                .sudo(SudoMode::Passwordless)
                .timeout(Duration::from_secs(20)),
        )?
        .ensure_success()?;

    for (path, content) in [
        ("/etc/default/wsdd2", default_content.as_str()),
        (
            "/etc/systemd/system/wsdd2.service.d/override.conf",
            override_content.as_str(),
        ),
    ] {
        let staged = crate::deploy::write_unique_temp_file("nas-wsdd2", content)?;
        let res = runner.run(
            &CommandSpec::new("install")
                .args([
                    "-m",
                    "0644",
                    "-o",
                    "root",
                    "-g",
                    "root",
                    &staged.to_string_lossy(),
                    path,
                ])
                .sudo(SudoMode::Passwordless)
                .timeout(Duration::from_secs(30)),
        );
        let _ = std::fs::remove_file(&staged);
        match res {
            Ok(out) if !out.is_success() => {
                return Err(NasError::Denied(format!(
                    "no se pudo escribir {path}: {}",
                    out.stderr
                )));
            }
            Err(e) => {
                return Err(NasError::Denied(format!("no se pudo escribir {path}: {e}")));
            }
            _ => {}
        }
    }

    let _ = runner.run(
        &CommandSpec::new("systemctl")
            .args(["daemon-reload"])
            .sudo(SudoMode::Passwordless)
            .timeout(Duration::from_secs(30)),
    );

    let wsdd2_enabled = runner
        .run(
            &CommandSpec::new("systemctl")
                .args(["is-enabled", "wsdd2"])
                .timeout(Duration::from_secs(10)),
        )
        .map(|out| out.is_success())
        .unwrap_or(false);
    if wsdd2_enabled {
        let _ = runner.run(
            &CommandSpec::new("systemctl")
                .args(["reset-failed", "wsdd2"])
                .sudo(SudoMode::Passwordless)
                .timeout(Duration::from_secs(15)),
        );
        let _ = runner.run(
            &CommandSpec::new("systemctl")
                .args(["restart", "wsdd2"])
                .sudo(SudoMode::Passwordless)
                .timeout(Duration::from_secs(20)),
        );
    }

    Ok("wsdd2 configurado".to_string())
}
