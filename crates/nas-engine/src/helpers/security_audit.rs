//! Auditoría integral de seguridad bajo demanda (`quick`, `lynis`, `aide`, `aide_init`)
//! con aislamiento `systemd-run` (baja prioridad CPU/E/S y cgroups acotados) y cero demonios residentes.

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use nas_core::{NasError, NasPaths, NasResult};
use nas_exec::{CommandSpec, Runner};
use serde::{Deserialize, Serialize};

use crate::deploy::deps;
use crate::helpers::samba::atomic_install_bytes;
use crate::lock::TaskLock;
use crate::security;

const AUDIT_STATE_FILE: &str = "security_audit_state.json";
const AUDIT_LOCK_PATH: &str = "/var/lock/nas-security-audit.lock";
const LYNIS_REPORT_FILE: &str = "lynis-report.dat";
const LYNIS_LOG_FILE: &str = "lynis.log";
const MAX_FINDINGS: usize = 30;

/// Disponibilidad actual de herramientas de seguridad en el host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityToolAvailability {
    /// Indica si `lynis` está instalado.
    pub lynis_installed: bool,
    /// Indica si `aide` está instalado.
    pub aide_installed: bool,
    /// Indica si `/var/lib/aide/aide.db` existe.
    pub aide_db_initialized: bool,
    /// Indica si `auditd` está activo.
    pub auditd_active: bool,
    /// Indica si `ethtool` está instalado.
    pub ethtool_installed: bool,
}

/// Comprobación individual de la auditoría rápida nativa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickAuditCheck {
    /// Identificador corto del control.
    pub id: String,
    /// Título legible.
    pub title: String,
    /// Resultado (`ok`, `warn`, `fail`).
    pub status: String,
    /// Detalle o recomendación para el administrador.
    pub detail: String,
    /// Explicación clara en español de por qué tiene este estado.
    #[serde(default)]
    pub explanation: String,
    /// Acción recomendada paso a paso si requiere revisión.
    #[serde(default)]
    pub remediation: String,
}

/// Resultado de la auditoría rápida nativa de la plataforma.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickAuditReport {
    /// Puntuación calculada (0..=100).
    pub score: u8,
    /// Timestamp UNIX del análisis.
    pub checked_at: i64,
    /// Controles individuales evaluados.
    pub checks: Vec<QuickAuditCheck>,
}

/// Hallazgo individual reportado por Lynis (`warning` o `suggestion`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LynisFinding {
    /// Identificador de prueba Lynis (ej. `AUTH-9286`).
    pub test_id: String,
    /// Descripción del hallazgo en español.
    pub message: String,
    /// Detalle o remediación sugerida en español si existe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Explicación ampliada en español de por qué se reportó y qué hacer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
}

/// Resumen estructurado de la auditoría Lynis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LynisAuditReport {
    /// Índice de endurecimiento (0..=100).
    #[serde(default)]
    pub hardening_index: Option<u8>,
    /// Versión de Lynis ejecutada.
    #[serde(default)]
    pub lynis_version: Option<String>,
    /// Cantidad de pruebas ejecutadas.
    #[serde(default)]
    pub tests_executed: Option<u32>,
    /// Número total de advertencias detectadas.
    pub warnings_count: usize,
    /// Número total de sugerencias detectadas.
    pub suggestions_count: usize,
    /// Lista acotada de advertencias principales.
    pub warnings: Vec<LynisFinding>,
    /// Lista acotada de sugerencias principales.
    pub suggestions: Vec<LynisFinding>,
    /// Timestamp UNIX de finalización.
    pub checked_at: i64,
    /// Resumen legible para el usuario.
    pub summary: String,
}

/// Resumen estructurado de la verificación de integridad AIDE.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AideAuditReport {
    /// Estado (`clean`, `changes`, `uninitialized`, `error`).
    pub status: String,
    /// Entradas totales revisadas si AIDE las reportó.
    #[serde(default)]
    pub total_entries: Option<u64>,
    /// Entradas agregadas.
    pub added: u64,
    /// Entradas eliminadas.
    pub removed: u64,
    /// Entradas modificadas.
    pub changed: u64,
    /// Muestra acotada de rutas alteradas.
    pub sample_entries: Vec<String>,
    /// Timestamp UNIX de ejecución.
    pub checked_at: i64,
    /// Resumen legible para el usuario.
    pub summary: String,
}

/// Estado persistido de auditorías de seguridad en `<state_dir>/security_audit_state.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityAuditState {
    /// Indica si hay una auditoría ejecutándose en segundo plano.
    #[serde(default)]
    pub running: bool,
    /// Modo activo en curso (`lynis`, `aide`, `aide_init`).
    #[serde(default)]
    pub active_mode: Option<String>,
    /// Inicio UNIX del escaneo actual o último.
    #[serde(default)]
    pub started_at: Option<i64>,
    /// Fin UNIX del último escaneo completado.
    #[serde(default)]
    pub finished_at: Option<i64>,
    /// Último modo completado.
    #[serde(default)]
    pub last_mode: Option<String>,
    /// Último error operativo, si ocurrió.
    #[serde(default)]
    pub last_error: Option<String>,
    /// Estado actual de binarios y servicios de seguridad.
    #[serde(default)]
    pub tools: SecurityToolAvailability,
    /// Último resultado de auditoría rápida nativa.
    #[serde(default)]
    pub quick: Option<QuickAuditReport>,
    /// Último resultado de auditoría Lynis.
    #[serde(default)]
    pub lynis: Option<LynisAuditReport>,
    /// Último resultado de verificación de integridad AIDE.
    #[serde(default)]
    pub aide: Option<AideAuditReport>,
}

fn find_binary(candidates: &[&str]) -> Option<String> {
    candidates
        .iter()
        .find(|p| Path::new(p).is_file())
        .map(|s| (*s).to_string())
}

/// Consulta las herramientas de auditoría presentes en el host.
pub fn collect_tool_availability(runner: &Runner) -> SecurityToolAvailability {
    let auditd_active = runner
        .run(
            &CommandSpec::new("systemctl")
                .args(["is-active", "auditd"])
                .timeout(Duration::from_secs(5)),
        )
        .map(|out| out.stdout.trim() == "active")
        .unwrap_or(false);

    SecurityToolAvailability {
        lynis_installed: find_binary(&["/usr/sbin/lynis", "/usr/bin/lynis"]).is_some(),
        aide_installed: find_binary(&["/usr/bin/aide", "/usr/sbin/aide"]).is_some(),
        aide_db_initialized: Path::new("/var/lib/aide/aide.db").is_file()
            || Path::new("/var/lib/aide/aide.db.gz").is_file(),
        auditd_active,
        ethtool_installed: crate::network::telemetry::ethtool_available(),
    }
}

fn state_path(state_dir: &Path) -> PathBufWrapper {
    let priv_dir = crate::helpers::network::privileged_state_dir(state_dir);
    PathBufWrapper(priv_dir.join(AUDIT_STATE_FILE))
}

struct PathBufWrapper(std::path::PathBuf);

fn normalize_legacy_quick(report: &mut QuickAuditReport) {
    for check in &mut report.checks {
        if check.explanation.is_empty() {
            let (exp, rem) = match check.id.as_str() {
                "firewall" => (
                    "El cortafuegos filtra conexiones entrantes y permite únicamente puertos autorizados.",
                    "Revisa reglas activas desde Redes -> Cortafuegos.",
                ),
                "ssh" => (
                    "Controla si SSH restringe acceso únicamente a llaves criptográficas o aún permite contraseña.",
                    "Activa el modo estricto solo cuando hayas verificado acceso con tu llave pública.",
                ),
                "fail2ban" => (
                    "Fail2ban vigila fallos de autenticación y bloquea temporalmente direcciones IP sospechosas.",
                    "Verifica que el servicio fail2ban esté activo.",
                ),
                "auditd" => (
                    "El kernel registra cambios críticos en sudoers, Samba y credenciales.",
                    "Ejecuta 'sudo nas security harden --apply --safe-only' si faltan reglas.",
                ),
                "systemd" => (
                    "Aislamiento de privilegios y sistema de archivos de solo lectura para nas-web.service.",
                    "Revisa la unidad desde Servicios y Salud si marca advertencia.",
                ),
                "audit_chain" => (
                    "Bitácora administrativa encadenada con HMAC para detectar manipulaciones.",
                    "Puedes verificar la cadena desde Registros -> Verificar Integridad.",
                ),
                "sudoers_perm" => (
                    "Comprueba que /etc/sudoers.d/nas-web-rust conserve permisos 0440 y coincida con la versión instalada.",
                    "Sincroniza ejecutando 'sudo nas security harden --apply --safe-only'.",
                ),
                "backup_creds" => (
                    "Protege credenciales de respaldos remotos para lectura exclusiva de root.",
                    "Asegura permisos 0700 en /etc/backup-credentials.",
                ),
                _ => (
                    "Control de seguridad nativo de la plataforma NAS.",
                    "Pulsa «Reevaluar» para obtener la evaluación detallada más reciente.",
                ),
            };
            check.explanation = exp.to_string();
            if check.remediation.is_empty() {
                check.remediation = rem.to_string();
            }
        }
    }
}

fn normalize_legacy_lynis(report: &mut LynisAuditReport) {
    for finding in report
        .warnings
        .iter_mut()
        .chain(report.suggestions.iter_mut())
    {
        if finding.explanation.is_none() {
            let (message, detail, explanation) = translate_lynis_finding(
                &finding.test_id,
                &finding.message,
                finding.detail.as_deref(),
            );
            finding.message = message;
            if detail.is_some() {
                finding.detail = detail;
            }
            finding.explanation = explanation;
        }
    }
}

fn load_state(state_dir: &Path) -> SecurityAuditState {
    let primary = state_path(state_dir).0;
    let legacy = state_dir.join(AUDIT_STATE_FILE);
    let chosen = if primary.is_file() {
        primary
    } else if legacy.is_file() {
        legacy
    } else {
        primary
    };
    if crate::helpers::network::reject_symlink_with_ancestors(&chosen).is_err() {
        return SecurityAuditState::default();
    }
    let mut state: SecurityAuditState = std::fs::read_to_string(chosen)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    if let Some(quick) = state.quick.as_mut() {
        normalize_legacy_quick(quick);
    }
    if let Some(lynis) = state.lynis.as_mut() {
        normalize_legacy_lynis(lynis);
    }
    state
}

fn save_state(state_dir: &Path, state: &SecurityAuditState) -> NasResult<()> {
    let priv_dir = crate::helpers::network::ensure_privileged_dir(state_dir)?;
    let target = priv_dir.join(AUDIT_STATE_FILE);
    crate::helpers::network::reject_symlink_with_ancestors(&target)?;
    let bytes = serde_json::to_vec_pretty(state).map_err(|e| NasError::Invalid(e.to_string()))?;
    atomic_install_bytes(&target, &bytes, 0o644)
}

fn unit_is_running(runner: &Runner) -> bool {
    runner
        .run(
            &CommandSpec::new("systemctl")
                .args(["is-active", "nas-sec-audit.service"])
                .timeout(Duration::from_secs(5)),
        )
        .map(|o| matches!(o.stdout.trim(), "active" | "activating"))
        .unwrap_or(false)
}

/// Lee el estado actual de auditorías reconciliando en memoria unidades huérfanas y herramientas reales.
pub fn read_security_audit_state(runner: &Runner, paths: &NasPaths) -> SecurityAuditState {
    let mut state = load_state(&paths.state_dir);
    state.tools = collect_tool_availability(runner);
    if state.running && Path::new("/run/systemd/system").exists() && !unit_is_running(runner) {
        let age = chrono::Utc::now().timestamp() - state.started_at.unwrap_or(0);
        if age > 5 {
            state.running = false;
            state.active_mode = None;
        }
    }
    state
}

fn check_file_perm_ok(path: &Path, max_mode: u32) -> (bool, String) {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return (false, format!("{} es enlace simbólico", path.display()));
            }
            let mode = Permissions::from_mode(meta.permissions().mode()).mode() & 0o777;
            if (mode & !max_mode) == 0 {
                (true, format!("Permisos {:03o} correctos", mode))
            } else {
                (
                    false,
                    format!("Permisos {:03o} más amplios que {:03o}", mode, max_mode),
                )
            }
        }
        Err(_) => (false, "Archivo no presente".to_string()),
    }
}

/// Ejecuta una auditoría rápida nativa sin dependencias externas y persiste el resultado.
pub fn run_quick_audit(runner: &Runner, paths: &NasPaths) -> NasResult<SecurityAuditState> {
    let st = security::status(runner);
    let mut checks = Vec::new();
    let mut push_check = |id: &str,
                          title: &str,
                          status: &str,
                          detail: String,
                          explanation: &str,
                          remediation: &str| {
        checks.push(QuickAuditCheck {
            id: id.to_string(),
            title: title.to_string(),
            status: status.to_string(),
            detail,
            explanation: explanation.to_string(),
            remediation: remediation.to_string(),
        });
    };

    push_check(
        "firewall",
        "Cortafuegos de red (UFW / nftables)",
        if st.firewall_active { "ok" } else { "fail" },
        if st.firewall_active {
            format!("Activo ({})", st.firewall_backend)
        } else {
            "Cortafuegos inactivo en el sistema".to_string()
        },
        if st.firewall_active {
            "El cortafuegos filtra conexiones entrantes y permite únicamente los puertos autorizados."
        } else {
            "El cortafuegos aparece apagado, por lo que todos los puertos en escucha quedan accesibles en la red."
        },
        if st.firewall_active {
            "Sin acción necesaria; puedes revisar o abrir puertos con comentario desde Redes."
        } else {
            "Ejecuta 'sudo nas security harden --apply' o revisa el servicio UFW sin borrar las reglas SSH anti-bloqueo."
        },
    );
    push_check(
        "ssh",
        "Acceso SSH restringido por llave pública",
        if st.ssh_hardened { "ok" } else { "warn" },
        if st.ssh_hardened {
            "Restricción por llave pública activa".to_string()
        } else {
            "Permite contraseña en SSH (configuración estándar)".to_string()
        },
        if st.ssh_hardened {
            "El servidor SSH exige llave criptográfica para iniciar sesión y bloquea intentos por contraseña."
        } else {
            "Marca «Revisar» porque SSH todavía acepta inicio de sesión con contraseña. Es intencional si administras el servidor con contraseña y aún no cargaste llaves SSH."
        },
        if st.ssh_hardened {
            "Conserva una copia segura de tu llave privada SSH."
        } else {
            "Solo cuando ya tengas tu llave pública en ~/.ssh/authorized_keys y hayas probado entrar con ella, puedes activar el modo estricto con 'sudo nas security harden --apply'."
        },
    );
    push_check(
        "fail2ban",
        "Prevención de intrusiones (Fail2ban)",
        if st.fail2ban_active { "ok" } else { "warn" },
        if st.fail2ban_active {
            "Servicio activo vigilando intentos fallidos".to_string()
        } else {
            "Servicio detenido o sin iniciar".to_string()
        },
        if st.fail2ban_active {
            "Fail2ban bloquea temporalmente direcciones IP que realicen múltiples intentos fallidos de acceso."
        } else {
            "Sin Fail2ban activo, los intentos repetidos de acceso erróneo por SSH no se bloquean automáticamente."
        },
        if st.fail2ban_active {
            "Sin acción requerida."
        } else {
            "Habilita Fail2ban ejecutando 'sudo systemctl enable --now fail2ban'."
        },
    );
    push_check(
        "auditd",
        "Auditoría del kernel (auditd)",
        if st.auditd_active && st.audit_rules_present {
            "ok"
        } else if st.auditd_active {
            "warn"
        } else {
            "fail"
        },
        if st.auditd_active && st.audit_rules_present {
            "auditd activo con reglas nas.rules".to_string()
        } else if st.auditd_active {
            "auditd activo pero faltan reglas de vigilancia del NAS".to_string()
        } else {
            "Servicio auditd inactivo o no instalado".to_string()
        },
        if st.auditd_active && st.audit_rules_present {
            "El kernel registra cualquier alteración sobre sudoers, Samba o credenciales de respaldo."
        } else {
            "Sin las reglas de auditd activas, no queda registro en el núcleo si se modifican archivos críticos de seguridad."
        },
        if st.auditd_active && st.audit_rules_present {
            "Sin acción requerida."
        } else {
            "Ejecuta 'sudo nas security harden --apply --safe-only' para sincronizar /etc/audit/rules.d/nas.rules."
        },
    );
    push_check(
        "systemd",
        "Aislamiento de servicio web (nas-web.service)",
        if st.systemd_hardened { "ok" } else { "warn" },
        if st.systemd_hardened {
            "ProtectSystem activo y sin privilegios elevados innecesarios".to_string()
        } else {
            "La unidad systemd requiere sincronización".to_string()
        },
        if st.systemd_hardened {
            "El servicio web corre aislado sin privilegios de root y con acceso de solo lectura al sistema base."
        } else {
            "La definición de /etc/systemd/system/nas-web.service difiere de la plantilla endurecida actual."
        },
        if st.systemd_hardened {
            "Sin acción requerida."
        } else {
            "Ejecuta 'sudo nas security harden --apply --safe-only' para actualizar nas-web.service."
        },
    );

    let audit_path = paths.audit_log();
    let (audit_ok, audit_detail) = if audit_path.is_file() {
        let count = std::fs::read_to_string(&audit_path)
            .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
            .unwrap_or(0);
        (
            true,
            format!("Bitácora HMAC presente ({count} entradas registradas)"),
        )
    } else {
        (false, "Bitácora de auditoría aún no generada".to_string())
    };
    push_check(
        "audit_chain",
        "Bitácora de auditoría encadenada",
        if audit_ok { "ok" } else { "warn" },
        audit_detail,
        if audit_ok {
            "Las acciones administrativas se registran con firma encadenada para detectar alteraciones."
        } else {
            "Todavía no hay registros en la bitácora de auditoría del servidor."
        },
        if audit_ok {
            "Puedes verificar la cadena completa desde Registros -> Verificar Integridad."
        } else {
            "Realiza una operación administrativa o verifica permisos en /var/lib/nas."
        },
    );

    let (sudo_ok, sudo_detail) =
        check_file_perm_ok(Path::new("/etc/sudoers.d/nas-web-rust"), 0o440);
    push_check(
        "sudoers_perm",
        "Permisos de sudoers del panel",
        if st.sudoers_synced && sudo_ok {
            "ok"
        } else {
            "warn"
        },
        if st.sudoers_synced {
            sudo_detail
        } else {
            format!("Sincronización pendiente · {sudo_detail}")
        },
        if st.sudoers_synced && sudo_ok {
            "La regla sudoers del panel coincide con la versión actual y tiene permisos restringidos (0440)."
        } else {
            "Marca «Revisar» cuando /etc/sudoers.d/nas-web-rust no está sincronizado con los helpers más recientes o sus permisos difieren de 0440."
        },
        if st.sudoers_synced && sudo_ok {
            "Sin acción requerida."
        } else {
            "Ejecuta 'sudo nas security harden --apply --safe-only' para actualizar sudoers validado con visudo -cf."
        },
    );

    let cred_dir = Path::new("/etc/backup-credentials");
    if cred_dir.exists() {
        let (cred_ok, cred_detail) = check_file_perm_ok(cred_dir, 0o700);
        push_check(
            "backup_creds",
            "Aislamiento de credenciales de respaldo",
            if cred_ok { "ok" } else { "fail" },
            cred_detail,
            if cred_ok {
                "Las credenciales de respaldo remoto solo son legibles por root."
            } else {
                "El directorio /etc/backup-credentials tiene permisos demasiado amplios y podría exponer contraseñas."
            },
            if cred_ok {
                "Sin acción requerida."
            } else {
                "Ejecuta 'sudo chmod 700 /etc/backup-credentials'."
            },
        );
    }

    let total = checks.len().max(1);
    let earned: usize = checks
        .iter()
        .map(|c| match c.status.as_str() {
            "ok" => 100,
            "warn" => 55,
            _ => 0,
        })
        .sum();
    let score = (earned / total).min(100) as u8;
    let now = chrono::Utc::now().timestamp();

    let mut state = load_state(&paths.state_dir);
    state.tools = collect_tool_availability(runner);
    state.last_mode = Some("quick".to_string());
    state.finished_at = Some(now);
    state.last_error = None;
    state.quick = Some(QuickAuditReport {
        score,
        checked_at: now,
        checks,
    });
    save_state(&paths.state_dir, &state)?;
    Ok(state)
}

/// Parsea `/var/lib/nas/lynis-report.dat` en un resumen estructurado.
pub fn parse_lynis_report_dat(raw: &str, checked_at: i64) -> LynisAuditReport {
    let mut hardening_index: Option<u8> = None;
    let mut lynis_version: Option<String> = None;
    let mut tests_executed: Option<u32> = None;
    let mut warnings_all = Vec::new();
    let mut suggestions_all = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "hardening_index" => {
                hardening_index = val.parse::<u16>().ok().map(|n| n.min(100) as u8);
            }
            "lynis_version" => {
                if !val.is_empty() {
                    lynis_version = Some(val.to_string());
                }
            }
            "tests_executed" | "lynis_tests_done" => {
                tests_executed = val.parse::<u32>().ok();
            }
            "warning[]" => {
                warnings_all.push(parse_lynis_finding(val));
            }
            "suggestion[]" => {
                suggestions_all.push(parse_lynis_finding(val));
            }
            _ => {}
        }
    }

    let warnings_count = warnings_all.len();
    let suggestions_count = suggestions_all.len();
    let warnings: Vec<LynisFinding> = warnings_all.into_iter().take(MAX_FINDINGS).collect();
    let suggestions: Vec<LynisFinding> = suggestions_all.into_iter().take(MAX_FINDINGS).collect();

    let summary = match hardening_index {
        Some(idx) => format!(
            "Índice de seguridad {idx}/100 · {warnings_count} advertencia(s) · {suggestions_count} mejora(s) recomendada(s)"
        ),
        None => format!(
            "Análisis Lynis finalizado · {warnings_count} advertencia(s) · {suggestions_count} mejora(s) recomendada(s)"
        ),
    };

    LynisAuditReport {
        hardening_index,
        lynis_version,
        tests_executed,
        warnings_count,
        suggestions_count,
        warnings,
        suggestions,
        checked_at,
        summary,
    }
}

fn translate_lynis_category(test_id: &str) -> &'static str {
    let prefix = test_id.split('-').next().unwrap_or("");
    match prefix {
        "AUTH" => "Autenticación y contraseñas",
        "SSH" => "Acceso remoto SSH",
        "KRNL" => "Seguridad del núcleo Linux (kernel)",
        "NETW" => "Configuración de red",
        "FILE" => "Permisos y archivos del sistema",
        "PKGS" => "Paquetes y actualizaciones del sistema",
        "FIRE" => "Cortafuegos",
        "LOGG" => "Registros y bitácoras",
        "ACCT" => "Auditoría y control de cuentas",
        "BANN" => "Avisos de acceso",
        "STRG" => "Almacenamiento y montajes",
        "MALW" => "Protección contra código malicioso",
        "USB" => "Dispositivos USB",
        "HRDN" => "Endurecimiento general",
        "BOOT" => "Arranque del sistema",
        "TIME" => "Sincronización de hora",
        _ => "Configuración del sistema",
    }
}

fn translate_lynis_terms_es(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    let replacements = [
        ("Consider hardening SSH configuration", "Considera reforzar la configuración de acceso remoto SSH"),
        ("Configure password aging limits", "Configura límites de caducidad o complejidad de contraseñas"),
        ("Check PAM configuration", "Revisa la configuración de autenticación PAM"),
        ("Determine runlevels", "Verifica los servicios habilitados al arranque"),
        ("Install a legal banner", "Agrega un aviso de uso autorizado al iniciar sesión (/etc/issue y /etc/issue.net)"),
        ("Add a legal banner", "Agrega un aviso de uso autorizado al iniciar sesión"),
        ("To decrease the impact of a full /tmp filesystem", "Para evitar que archivos temporales llenen el sistema"),
        ("Consider hardening system services", "Considera aislar y reforzar los servicios del sistema"),
        ("One or more sysctl values differ from the scan profile", "Algunos parámetros del núcleo (sysctl) difieren de la plantilla recomendada"),
        ("Harden compilers like restricting access to root user only", "Restringe el acceso a compiladores únicamente al usuario root si no se compila en producción"),
        ("Found some information disclosure in SMTP banner", "El aviso de correo local expone versión del software"),
        ("Configure minimum password age", "Configura edad mínima de contraseña en /etc/login.defs"),
        ("Configure maximum password age", "Configura edad máxima de contraseña en /etc/login.defs"),
        ("Default umask in /etc/login.defs could be more strict", "La máscara de permisos por defecto (umask) puede hacerse más restrictiva"),
        ("Disable protocols that are not needed", "Desactiva protocolos de red que no utilices"),
        ("Check firewall rules", "Revisa las reglas del cortafuegos"),
        ("Enable logging to an external logging host", "Opcionalmente envía registros a un servidor central de bitácoras"),
        ("Install debsums utility", "Instala la utilidad de verificación de paquetes (debsums)"),
        ("Install apt-show-versions", "Herramienta opcional para listar versiones de paquetes disponibles"),
        ("Checking /etc permissions", "Revisión de permisos en la carpeta /etc"),
        ("Vulnerable packages found", "Se detectaron paquetes con actualizaciones de seguridad pendientes"),
        ("No password set for single user mode", "Sin contraseña adicional para modo monousuario"),
        ("USB devices", "Dispositivos USB"),
        ("kernel", "núcleo Linux"),
        ("password", "contraseña"),
        ("permissions", "permisos"),
        ("firewall", "cortafuegos"),
        ("warning", "advertencia"),
        ("suggestion", "sugerencia"),
    ];
    for (en, es) in replacements {
        if s.contains(en) {
            s = s.replace(en, es);
        } else {
            let lower = s.to_ascii_lowercase();
            let en_lower = en.to_ascii_lowercase();
            if let Some(pos) = lower.find(&en_lower) {
                let end = pos + en.len();
                if s.is_char_boundary(pos) && s.is_char_boundary(end) {
                    s.replace_range(pos..end, es);
                }
            }
        }
    }
    s
}

fn translate_lynis_finding(
    test_id: &str,
    raw_msg: &str,
    raw_detail: Option<&str>,
) -> (String, Option<String>, Option<String>) {
    let exact: Option<(&str, &str, &str)> = match test_id {
        "SSH-7408" => Some((
            "Reforzar parámetros del servidor SSH",
            "Lynis recomienda revisar límites en /etc/ssh/sshd_config (como MaxAuthTries, LoginGraceTime o X11Forwarding).",
            "Revisa tu acceso SSH antes de cambiar parámetros para no perder la conexión remota.",
        )),
        "AUTH-9286" => Some((
            "Configurar caducidad y política de contraseñas",
            "Las cuentas locales del sistema no tienen definida una vigencia mínima o máxima obligatoria en /etc/login.defs.",
            "Puedes definir PASS_MAX_DAYS y PASS_MIN_DAYS en /etc/login.defs según la política de tu empresa.",
        )),
        "AUTH-9262" => Some((
            "Reforzar complejidad de contraseñas en PAM",
            "Se recomienda validar la fuerza de contraseñas mediante módulos PAM como pam_pwquality.",
            "En cuentas de servicio o locales conviene mantener contraseñas largas y complejas.",
        )),
        "AUTH-9328" => Some((
            "Hacer más estricta la máscara de permisos (umask)",
            "La máscara por defecto permite lectura básica a otros usuarios en archivos recién creados.",
            "En el NAS los recursos compartidos usan ACLs explícitas 2770; este aviso es informativo para archivos locales.",
        )),
        "KRNL-6000" => Some((
            "Revisar parámetros de seguridad del núcleo (sysctl)",
            "Lynis compara /proc/sys contra su perfil genérico. Este servidor ya aplica su propio perfil optimizado en 99-nas-tuning.conf.",
            "Comprueba en Seguridad -> Parámetros sysctl en vivo que rp_filter, tcp_syncookies y ptrace_scope estén en verde.",
        )),
        "FILE-6310" | "FILE-7524" => Some((
            "Revisar permisos de archivos y particiones del sistema",
            "Lynis sugiere revisar permisos o puntos de montaje aislados (como /tmp o /var).",
            "En Debian 13 /tmp ya reside separado en tmpfs y /srv/nas tiene montaje independiente.",
        )),
        "PKGS-7392" | "PKGS-7370" => Some((
            "Comprobar paquetes con actualizaciones pendientes",
            "Existen paquetes del sistema operativo que podrían actualizarse mediante apt.",
            "El servidor tiene unattended-upgrades configurado; puedes verificar parches desde Sistema o con apt upgrade.",
        )),
        "BANN-7126" | "BANN-7130" => Some((
            "Configurar aviso legal de acceso (/etc/issue)",
            "Indica mostrar un mensaje de uso autorizado antes del inicio de sesión en consola o SSH.",
            "Es una recomendación informativa opcional de cumplimiento.",
        )),
        "HRDN-7222" => Some((
            "Restringir acceso a compiladores en producción",
            "Si el servidor compila actualizaciones localmente (Rust/gcc), necesita mantener el compilador accesible.",
            "Es normal cuando despliegas actualizaciones desde código fuente en este equipo.",
        )),
        "NETW-3200" => Some((
            "Revisar protocolos de red innecesarios",
            "Lynis verifica qué módulos de red están cargados y recomienda desactivar los que no se usen.",
            "Mantén activos únicamente IPv4 y Samba; IPv6 ya está gestionado por la plataforma.",
        )),
        _ => None,
    };

    if let Some((msg_es, exp_es, rem_es)) = exact {
        let detail_es = match raw_detail.filter(|d| !d.trim().is_empty()) {
            Some(d) => format!("{rem_es} · Detalle: {d}"),
            None => rem_es.to_string(),
        };
        return (
            msg_es.to_string(),
            Some(detail_es),
            Some(exp_es.to_string()),
        );
    }

    let category = translate_lynis_category(test_id);
    let translated_msg = translate_lynis_terms_es(raw_msg);
    let detail_es = raw_detail.map(translate_lynis_terms_es);
    let explanation = Some(format!(
        "Categoría: {category}. Este punto proviene del análisis interno de Lynis ({test_id}); revísalo si aplica a tu entorno o consérvalo como referencia si forma parte de la operación normal del NAS."
    ));

    (translated_msg, detail_es, explanation)
}

fn parse_lynis_finding(raw: &str) -> LynisFinding {
    let parts: Vec<&str> = raw.split('|').collect();
    let test_id = parts
        .first()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("LYNIS")
        .to_string();
    let raw_msg = parts
        .get(1)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(raw.trim());
    let raw_detail = parts
        .get(2)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != "-");
    let (message, detail, explanation) = translate_lynis_finding(&test_id, raw_msg, raw_detail);
    LynisFinding {
        test_id,
        message,
        detail,
        explanation,
    }
}

/// Parsea la salida textual de `aide --check` en un resumen estructurado.
pub fn parse_aide_check_output(stdout: &str, exit_code: i32, checked_at: i64) -> AideAuditReport {
    let mut total_entries = None;
    let mut added = 0u64;
    let mut removed = 0u64;
    let mut changed = 0u64;
    let mut samples = Vec::new();

    for line in stdout.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Total number of entries:") {
            total_entries = rest.trim().parse::<u64>().ok();
        } else if let Some(rest) = t.strip_prefix("Added entries:") {
            added = rest.trim().parse::<u64>().unwrap_or(added);
        } else if let Some(rest) = t.strip_prefix("Removed entries:") {
            removed = rest.trim().parse::<u64>().unwrap_or(removed);
        } else if let Some(rest) = t.strip_prefix("Changed entries:") {
            changed = rest.trim().parse::<u64>().unwrap_or(changed);
        } else if (t.starts_with("added:")
            || t.starts_with("removed:")
            || t.starts_with("changed:")
            || t.starts_with("f ")
            || t.starts_with("d "))
            && samples.len() < 20
        {
            samples.push(t.to_string());
        }
    }

    let diff_count = added + removed + changed;
    let status = if diff_count > 0 || matches!(exit_code, 1..=7) {
        "changes"
    } else if exit_code == 0 {
        "clean"
    } else {
        "error"
    };

    let summary = match status {
        "clean" => match total_entries {
            Some(total) => format!("Integridad verificada sin alteraciones ({total} entradas)."),
            None => "Integridad verificada sin alteraciones.".to_string(),
        },
        "changes" => format!(
            "AIDE detectó cambios: {added} añadidos, {removed} eliminados, {changed} modificados."
        ),
        _ => {
            "No se pudo completar la verificación AIDE (revisa inicialización de base).".to_string()
        }
    };

    AideAuditReport {
        status: status.to_string(),
        total_entries,
        added,
        removed,
        changed,
        sample_entries: samples,
        checked_at,
        summary,
    }
}

/// Lanza una auditoría en segundo plano (`lynis`, `aide`, `aide_init`) o ejecuta `quick` al instante.
pub fn launch_security_audit(
    runner: &Runner,
    paths: &NasPaths,
    raw_mode: &str,
) -> NasResult<SecurityAuditState> {
    let mode = raw_mode.trim().to_ascii_lowercase();
    if mode == "quick" {
        return run_quick_audit(runner, paths);
    }
    if !matches!(mode.as_str(), "lynis" | "aide" | "aide_init") {
        return Err(NasError::Invalid(format!(
            "modo de auditoría inválido: '{mode}' (usa 'quick', 'lynis', 'aide' o 'aide_init')"
        )));
    }

    let current = read_security_audit_state(runner, paths);
    if current.running {
        return Err(NasError::Invalid(
            "ya hay una auditoría de seguridad en ejecución en segundo plano".into(),
        ));
    }

    let mut state = current;
    state.running = true;
    state.active_mode = Some(mode.clone());
    state.started_at = Some(chrono::Utc::now().timestamp());
    state.last_error = None;
    save_state(&paths.state_dir, &state)?;

    if Path::new("/run/systemd/system").exists() {
        let _ = runner.run(
            &CommandSpec::new("systemctl")
                .args(["reset-failed", "nas-sec-audit.service"])
                .timeout(Duration::from_secs(5)),
        );
        let out = runner.run(
            &CommandSpec::new("/usr/bin/systemd-run")
                .args([
                    "--unit",
                    "nas-sec-audit",
                    "--collect",
                    "--property=Nice=19",
                    "--property=IOSchedulingClass=idle",
                    "--property=IOWeight=10",
                    "--property=MemoryHigh=256M",
                    "--property=MemoryMax=512M",
                    "--property=TasksMax=64",
                    "--setenv=NAS_ESCAPED=1",
                    "/usr/local/bin/nas",
                    "helper",
                    "security-audit",
                    "worker",
                    &mode,
                ])
                .timeout(Duration::from_secs(20)),
        )?;
        if !out.is_success() {
            state.running = false;
            state.active_mode = None;
            state.last_error = Some("no se pudo lanzar la auditoría en systemd-run".to_string());
            let _ = save_state(&paths.state_dir, &state);
            return Err(NasError::Denied(format!(
                "no se pudo lanzar auditoría '{mode}': {}",
                if out.stderr.trim().is_empty() {
                    out.stdout.trim()
                } else {
                    out.stderr.trim()
                }
            )));
        }
        return Ok(state);
    }

    execute_security_audit_worker(runner, paths, &mode)
}

/// Worker ejecutado en segundo plano para completar `lynis`, `aide` o `aide_init`.
pub fn execute_security_audit_worker(
    runner: &Runner,
    paths: &NasPaths,
    raw_mode: &str,
) -> NasResult<SecurityAuditState> {
    let _lock = TaskLock::acquire(AUDIT_LOCK_PATH)?;
    let mode = raw_mode.trim().to_ascii_lowercase();
    let res = match mode.as_str() {
        "lynis" => run_lynis_worker(runner, paths),
        "aide" => run_aide_check_worker(runner, paths),
        "aide_init" => run_aide_init_worker(runner, paths),
        _ => Err(NasError::Invalid(format!(
            "modo de worker de auditoría no soportado: '{mode}'"
        ))),
    };

    let mut state = load_state(&paths.state_dir);
    state.running = false;
    state.active_mode = None;
    state.finished_at = Some(chrono::Utc::now().timestamp());
    state.last_mode = Some(mode);
    state.tools = collect_tool_availability(runner);
    if let Err(err) = &res {
        state.last_error = Some(err.to_string());
    } else {
        state.last_error = None;
    }
    save_state(&paths.state_dir, &state)?;
    res?;
    Ok(state)
}

fn run_lynis_worker(runner: &Runner, paths: &NasPaths) -> NasResult<()> {
    let mut bin = find_binary(&["/usr/sbin/lynis", "/usr/bin/lynis"]);
    if bin.is_none() {
        deps::ensure_packages(runner, &["lynis"], false)?;
        bin = find_binary(&["/usr/sbin/lynis", "/usr/bin/lynis"]);
    }
    let Some(lynis_bin) = bin else {
        return Err(NasError::NotFound(
            "el paquete 'lynis' no está disponible tras el aprovisionamiento".into(),
        ));
    };

    let priv_dir = crate::helpers::network::ensure_privileged_dir(&paths.state_dir)?;
    let report_path = priv_dir.join(LYNIS_REPORT_FILE);
    let log_path = priv_dir.join(LYNIS_LOG_FILE);
    crate::helpers::network::reject_symlink_with_ancestors(&report_path)?;
    crate::helpers::network::reject_symlink_with_ancestors(&log_path)?;
    let report_str = report_path.to_string_lossy().to_string();
    let log_str = log_path.to_string_lossy().to_string();

    let out = runner.run(
        &CommandSpec::new(&lynis_bin)
            .args([
                "audit",
                "system",
                "--quick",
                "--no-colors",
                "--cronjob",
                "--report-file",
                &report_str,
                "--log-file",
                &log_str,
            ])
            .timeout(Duration::from_secs(600)),
    )?;

    if !report_path.is_file() && !out.is_success() {
        return Err(NasError::Denied(format!(
            "lynis no generó reporte: {}",
            if out.stderr.trim().is_empty() {
                out.stdout.trim()
            } else {
                out.stderr.trim()
            }
        )));
    }

    crate::helpers::network::reject_symlink_with_ancestors(&report_path)?;
    let raw_report =
        std::fs::read_to_string(&report_path).map_err(|e| NasError::io(&report_path, e))?;
    let now = chrono::Utc::now().timestamp();
    let parsed = parse_lynis_report_dat(&raw_report, now);

    let mut state = load_state(&paths.state_dir);
    state.lynis = Some(parsed);
    save_state(&paths.state_dir, &state)
}

fn run_aide_init_worker(runner: &Runner, paths: &NasPaths) -> NasResult<()> {
    let mut bin = find_binary(&["/usr/bin/aide", "/usr/sbin/aide"]);
    if bin.is_none() {
        deps::ensure_packages(runner, &["aide", "aide-common"], false)?;
        bin = find_binary(&["/usr/bin/aide", "/usr/sbin/aide"]);
    }
    let Some(aide_bin) = bin else {
        return Err(NasError::NotFound("binario 'aide' no disponible".into()));
    };

    let init_out = if Path::new("/usr/sbin/aideinit").is_file() {
        runner.run(
            &CommandSpec::new("/usr/sbin/aideinit")
                .args(["-y", "-f"])
                .timeout(Duration::from_secs(900)),
        )?
    } else {
        runner.run(
            &CommandSpec::new(&aide_bin)
                .args(["--config=/etc/aide/aide.conf", "--init"])
                .timeout(Duration::from_secs(900)),
        )?
    };
    if !init_out.is_success() {
        return Err(NasError::Denied(format!(
            "falló inicialización de base AIDE: {}",
            if init_out.stderr.trim().is_empty() {
                init_out.stdout.trim()
            } else {
                init_out.stderr.trim()
            }
        )));
    }

    for (new_db, dst_db) in [
        ("/var/lib/aide/aide.db.new", "/var/lib/aide/aide.db"),
        ("/var/lib/aide/aide.db.new.gz", "/var/lib/aide/aide.db.gz"),
    ] {
        let src = Path::new(new_db);
        let dst = Path::new(dst_db);
        if src.is_file() {
            crate::helpers::network::reject_symlink_with_ancestors(src)?;
            crate::helpers::network::reject_symlink_with_ancestors(dst)?;
            if std::fs::rename(src, dst).is_err() {
                let bytes = std::fs::read(src).map_err(|e| NasError::io(src, e))?;
                atomic_install_bytes(dst, &bytes, 0o600)?;
            } else {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(dst, std::fs::Permissions::from_mode(0o600))
                        .map_err(|e| NasError::io(dst, e))?;
                }
            }
        }
    }

    let now = chrono::Utc::now().timestamp();
    let mut state = load_state(&paths.state_dir);
    state.aide = Some(AideAuditReport {
        status: "clean".to_string(),
        total_entries: None,
        added: 0,
        removed: 0,
        changed: 0,
        sample_entries: Vec::new(),
        checked_at: now,
        summary: "Base criptográfica AIDE inicializada correctamente.".to_string(),
    });
    save_state(&paths.state_dir, &state)
}

fn run_aide_check_worker(runner: &Runner, paths: &NasPaths) -> NasResult<()> {
    let Some(aide_bin) = find_binary(&["/usr/bin/aide", "/usr/sbin/aide"]) else {
        return Err(NasError::NotFound("binario 'aide' no instalado".into()));
    };
    let has_db = Path::new("/var/lib/aide/aide.db").is_file()
        || Path::new("/var/lib/aide/aide.db.gz").is_file();
    if !has_db {
        return Err(NasError::Invalid(
            "la base de datos AIDE aún no está inicializada; ejecuta primero 'Inicializar BD AIDE'"
                .into(),
        ));
    }

    let out = runner.run(
        &CommandSpec::new(&aide_bin)
            .args(["--config=/etc/aide/aide.conf", "--check"])
            .timeout(Duration::from_secs(900)),
    )?;
    let now = chrono::Utc::now().timestamp();
    let parsed = parse_aide_check_output(&out.stdout, out.code, now);

    let mut state = load_state(&paths.state_dir);
    state.aide = Some(parsed);
    save_state(&paths.state_dir, &state)
}

#[cfg(test)]
mod tests {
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
}
