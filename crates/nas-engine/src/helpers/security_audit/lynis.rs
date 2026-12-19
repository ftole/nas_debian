//! Parser y traducción al español de hallazgos de Lynis (`lynis-report.dat`).

use super::{LynisAuditReport, LynisFinding, MAX_FINDINGS};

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

pub(super) fn translate_lynis_finding(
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
