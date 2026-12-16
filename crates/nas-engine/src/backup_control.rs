//! Control de tareas de respaldo desde el panel (ejecutar, detener y bitácora).
//!
//! Las operaciones se delegan en `nas-backup-manage`, un helper root con lista
//! blanca de acciones, para no conceder al servicio web permisos generales.

use std::time::Duration;

use nas_exec::{CommandSpec, Runner, SudoMode};

/// Identificador válido de tarea (`[A-Za-z0-9_-]{1,32}`).
pub fn valid_id(id: &str) -> bool {
    let id = id.trim();
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

/// Límite de líneas de bitácora devueltas al panel.
pub const MAX_LOG_LINES: usize = 500;

const DEFAULT_HELPER_TIMEOUT: Duration = Duration::from_secs(60);
const FREEZE_HELPER_TIMEOUT: Duration = Duration::from_secs(1800);
const DELETE_PERMANENT_HELPER_TIMEOUT: Duration = Duration::from_secs(1200);

fn restore_helper_timeout() -> Duration {
    let secs = std::env::var("NAS_RESTORE_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|s| s.clamp(300, 86_400))
        .unwrap_or(21_600);
    Duration::from_secs(secs).saturating_add(Duration::from_secs(60))
}

fn helper_with_timeout(
    runner: &Runner,
    args: &[&str],
    timeout: Duration,
) -> Result<String, String> {
    let mut argv: Vec<String> = vec!["helper".to_string(), "backup-manage".to_string()];
    argv.extend(args.iter().map(|arg| (*arg).to_string()));
    let output = runner
        .run(
            &CommandSpec::new("/usr/local/bin/nas")
                .args(argv)
                .sudo(SudoMode::Passwordless)
                .timeout(timeout),
        )
        .map_err(|error| error.to_string())?;
    if output.is_success() {
        Ok(output.stdout)
    } else if output.stderr.is_empty() {
        Err(output.stdout)
    } else {
        Err(output.stderr)
    }
}

fn helper(runner: &Runner, args: &[&str]) -> Result<String, String> {
    helper_with_timeout(runner, args, DEFAULT_HELPER_TIMEOUT)
}

/// Ejecuta la tarea en segundo plano (no bloquea la petición HTTP).
pub fn run(runner: &Runner, id: &str) -> Result<String, String> {
    if !valid_id(id) {
        return Err("identificador de tarea inválido".to_string());
    }
    helper(runner, &["run", id])
}

/// Detiene la ejecución en curso de una tarea.
pub fn stop(runner: &Runner, id: &str) -> Result<String, String> {
    if !valid_id(id) {
        return Err("identificador de tarea inválido".to_string());
    }
    helper(runner, &["stop", id])
}

/// Devuelve las últimas líneas de la bitácora de la tarea.
pub fn logs(runner: &Runner, id: &str, lines: usize) -> Result<String, String> {
    if !valid_id(id) {
        return Err("identificador de tarea inválido".to_string());
    }
    let lines = lines.clamp(1, MAX_LOG_LINES).to_string();
    helper(runner, &["logs", id, &lines])
}

fn build_restore_args<'a>(id: &'a str, snapshot: &'a str, target: Option<&'a str>) -> Vec<&'a str> {
    match target {
        Some(tgt) if !tgt.trim().is_empty() => {
            vec!["restore", id, snapshot, "--target", tgt.trim()]
        }
        _ => vec!["restore", id, snapshot],
    }
}

/// Congela el último snapshot de una tarea como respaldo permanente inmutable (Golden Snapshot).
pub fn freeze(runner: &Runner, id: &str, tag: Option<&str>) -> Result<String, String> {
    if !valid_id(id) {
        return Err("identificador de tarea inválido".to_string());
    }
    match tag {
        Some(t) if !t.trim().is_empty() => {
            helper_with_timeout(runner, &["freeze", id, t.trim()], FREEZE_HELPER_TIMEOUT)
        }
        _ => helper_with_timeout(runner, &["freeze", id], FREEZE_HELPER_TIMEOUT),
    }
}

/// Restaura un snapshot hacia el origen configurado o un destino local alternativo.
pub fn restore(
    runner: &Runner,
    id: &str,
    snapshot: &str,
    target: Option<&str>,
) -> Result<String, String> {
    if !valid_id(id) {
        return Err("identificador de tarea inválido".to_string());
    }
    let args = build_restore_args(id, snapshot, target);
    helper_with_timeout(runner, &args, restore_helper_timeout())
}

/// Elimina un respaldo permanente inmutable a través del helper privilegiado.
pub fn delete_permanent(runner: &Runner, id: &str, name: &str) -> Result<String, String> {
    if !valid_id(id) {
        return Err("identificador de tarea inválido".to_string());
    }
    let name = name.trim();
    if !name.starts_with("FULL_")
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
    {
        return Err("nombre de respaldo permanente inválido".to_string());
    }
    helper_with_timeout(
        runner,
        &["delete-permanent", id, name],
        DELETE_PERMANENT_HELPER_TIMEOUT,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        build_restore_args, delete_permanent, freeze, logs, restore, restore_helper_timeout, run,
        stop, valid_id, DELETE_PERMANENT_HELPER_TIMEOUT, FREEZE_HELPER_TIMEOUT, MAX_LOG_LINES,
    };
    use std::time::Duration;

    #[test]
    fn valida_identificadores() {
        assert!(valid_id("contabilidad"));
        assert!(valid_id("didi_admin-2"));
        assert!(!valid_id(""));
        assert!(!valid_id("../etc"));
        assert!(!valid_id("a b"));
        assert!(!valid_id(&"x".repeat(33)));
    }

    #[test]
    fn rechaza_ids_invalidos_antes_de_ejecutar() {
        let runner = nas_exec::Runner::new();
        assert!(run(&runner, "../x").is_err());
        assert!(stop(&runner, "a/b").is_err());
        assert!(logs(&runner, "", 10).is_err());
        assert!(freeze(&runner, "id con espacios", None).is_err());
        assert!(restore(&runner, "../escape", "snap", None).is_err());
        assert!(delete_permanent(&runner, "id invalido", "FULL_1").is_err());
        assert!(delete_permanent(&runner, "tarea", "not_full").is_err());
    }

    #[test]
    fn limite_de_lineas_es_acotado() {
        assert_eq!(MAX_LOG_LINES, 500);
    }

    #[test]
    fn restore_pasa_target_como_flag_y_timeouts_mayores_a_60s() {
        assert_eq!(
            build_restore_args("tarea1", "FULL_1", Some(" /srv/nas/rest ")),
            vec!["restore", "tarea1", "FULL_1", "--target", "/srv/nas/rest"]
        );
        assert_eq!(
            build_restore_args("tarea1", "FULL_1", None),
            vec!["restore", "tarea1", "FULL_1"]
        );
        assert!(FREEZE_HELPER_TIMEOUT > Duration::from_secs(60));
        assert!(DELETE_PERMANENT_HELPER_TIMEOUT > Duration::from_secs(60));
        assert!(restore_helper_timeout() > Duration::from_secs(300));
    }
}
