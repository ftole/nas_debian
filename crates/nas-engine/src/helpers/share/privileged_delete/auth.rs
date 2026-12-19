//! Validación de credenciales reales del sistema operativo (`root` / `sudo`) vía PAM o `/etc/shadow`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nas_core::{NasError, NasResult};
use nas_exec::{CommandSpec, Runner, SecretInput};

/// Valida un nombre de usuario POSIX (`^[a-z_][a-z0-9_-]{0,31}$`).
pub fn is_valid_os_username(user: &str) -> bool {
    let bytes = user.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 {
        return false;
    }
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first == b'_') {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Extrae `(hash, expire_days)` de `/etc/shadow` para `username`.
pub(super) fn parse_shadow_entry(
    shadow_text: &str,
    username: &str,
) -> Option<(String, Option<i64>)> {
    for line in shadow_text.lines() {
        let mut fields = line.split(':');
        let Some(name) = fields.next() else {
            continue;
        };
        if name != username {
            continue;
        }
        let hash = fields.next()?.trim().to_string();
        let _lastchg = fields.next();
        let _min = fields.next();
        let _max = fields.next();
        let _warn = fields.next();
        let _inactive = fields.next();
        let expire = fields
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| s.parse::<i64>().ok());
        return Some((hash, expire));
    }
    None
}

pub(super) fn verify_shadow_password(
    runner: &Runner,
    shadow_hash: &str,
    expire_days: Option<i64>,
    password: &str,
) -> NasResult<()> {
    if shadow_hash.is_empty() || shadow_hash.starts_with('!') || shadow_hash.starts_with('*') {
        return Err(NasError::Denied(
            "la cuenta del sistema está bloqueada o sin contraseña".into(),
        ));
    }
    if let Some(exp) = expire_days {
        let now_days = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| (d.as_secs() / 86_400) as i64)
            .unwrap_or(0);
        if exp <= now_days {
            return Err(NasError::Denied("la cuenta del sistema ha expirado".into()));
        }
    }

    let perl_script = concat!(
        "chomp(my $h = <STDIN>); chomp(my $p = <STDIN>); ",
        "exit(1) unless defined($h) && defined($p) && length($h) > 2; ",
        "my $c = crypt($p, $h); ",
        "exit(1) unless defined($c) && length($c) == length($h); ",
        "my $d = 0; ",
        "for (my $i = 0; $i < length($h); $i++) { $d |= ord(substr($c,$i,1)) ^ ord(substr($h,$i,1)); } ",
        "exit($d == 0 ? 0 : 1);"
    );
    let safe_runner = runner
        .clone()
        .with_secret(password)
        .with_secret(shadow_hash);
    let out = safe_runner.run(
        &CommandSpec::new("/usr/bin/perl")
            .args(["-e", perl_script])
            .stdin_secret(SecretInput::new(format!("{shadow_hash}\n{password}")))
            .timeout(Duration::from_secs(10)),
    )?;
    if !out.is_success() {
        return Err(NasError::Denied(
            "credenciales del sistema operativo inválidas".into(),
        ));
    }
    Ok(())
}

/// Comprueba si la salida de `sudo -l -U <user>` otorga ejecución `ALL` como `root`/`ALL`.
pub fn sudo_list_grants_root_all(stdout: &str) -> bool {
    let mut in_commands = false;
    for raw in stdout.lines() {
        let line = raw.trim();
        if line.contains("may run the following commands")
            || line.contains("puede ejecutar los siguientes comandos")
        {
            in_commands = true;
            continue;
        }
        if !in_commands || line.is_empty() {
            continue;
        }
        if let Some(open) = line.find('(') {
            if let Some(close_rel) = line[open + 1..].find(')') {
                let target = &line[open + 1..open + 1 + close_rel];
                let after = line[open + 1 + close_rel + 1..].trim();
                let runas_user = target.split(':').next().unwrap_or("").trim();
                let target_ok = runas_user
                    .split(',')
                    .any(|u| matches!(u.trim(), "ALL" | "root"));
                let mut cmd_clean = after;
                loop {
                    let trimmed = cmd_clean.trim_start();
                    if let Some(rest) = trimmed
                        .strip_prefix("NOPASSWD:")
                        .or_else(|| trimmed.strip_prefix("PASSWD:"))
                        .or_else(|| trimmed.strip_prefix("SETENV:"))
                        .or_else(|| trimmed.strip_prefix("NOSETENV:"))
                        .or_else(|| trimmed.strip_prefix("EXEC:"))
                        .or_else(|| trimmed.strip_prefix("NOEXEC:"))
                    {
                        cmd_clean = rest;
                    } else {
                        cmd_clean = trimmed;
                        break;
                    }
                }
                if target_ok && cmd_clean.trim() == "ALL" {
                    return true;
                }
            }
        }
    }
    false
}

pub(super) fn verify_sudo_privilege(runner: &Runner, username: &str) -> NasResult<()> {
    let out = runner.run(
        &CommandSpec::new("/usr/bin/sudo")
            .args(["-l", "-U", username])
            .timeout(Duration::from_secs(10)),
    )?;
    if !out.is_success() || !sudo_list_grants_root_all(&out.stdout) {
        return Err(NasError::Denied(format!(
            "el usuario '{username}' no tiene privilegios completos de sudo"
        )));
    }
    Ok(())
}

/// Verifica contraseña y privilegios (`root` o usuario con `sudo` completo).
pub fn verify_privileged_os_credentials(
    runner: &Runner,
    user: &str,
    password: &str,
) -> NasResult<()> {
    let user = user.trim();
    if !is_valid_os_username(user) {
        return Err(NasError::Denied("usuario del sistema inválido".into()));
    }
    if password.is_empty()
        || password.contains('\0')
        || password.contains('\n')
        || password.contains('\r')
    {
        return Err(NasError::Denied("contraseña inválida".into()));
    }

    let shadow_entry = std::fs::read_to_string("/etc/shadow")
        .ok()
        .and_then(|txt| parse_shadow_entry(&txt, user));

    if let Some((hash, expire)) = shadow_entry {
        verify_shadow_password(runner, &hash, expire, password)?;
    } else if user == "root" {
        return Err(NasError::Denied(
            "credenciales del sistema operativo inválidas".into(),
        ));
    } else {
        // Cuentas externas (AD/SSSD) que no residen en /etc/shadow:
        // validar vía PAM (libpam.so.0) sin usar sudo, evitando bypass por NOPASSWD: ALL.
        let safe_runner = runner.clone().with_secret(password);
        let spec = pam_auth_command(user, password);
        let out = safe_runner.run(&spec)?;
        if !out.is_success() {
            return Err(NasError::Denied(
                "credenciales del sistema operativo inválidas".into(),
            ));
        }
    }

    if user != "root" {
        verify_sudo_privilege(runner, user)?;
    }
    Ok(())
}

pub(super) const PAM_AUTH_SCRIPT: &str = r#"import ctypes, os, sys
user = sys.argv[1]
pw = sys.stdin.read()
if not pw:
    sys.exit(1)
libc = ctypes.CDLL(None)
libpam = ctypes.CDLL("libpam.so.0")
class PamMessage(ctypes.Structure):
    _fields_ = [("msg_style", ctypes.c_int), ("msg", ctypes.c_char_p)]
class PamResponse(ctypes.Structure):
    _fields_ = [("resp", ctypes.c_void_p), ("resp_retcode", ctypes.c_int)]
CONV_FUNC = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_int, ctypes.POINTER(ctypes.POINTER(PamMessage)), ctypes.POINTER(ctypes.POINTER(PamResponse)), ctypes.c_void_p)
class PamConv(ctypes.Structure):
    _fields_ = [("conv", CONV_FUNC), ("appdata_ptr", ctypes.c_void_p)]
libc.calloc.argtypes = [ctypes.c_size_t, ctypes.c_size_t]
libc.calloc.restype = ctypes.c_void_p
libc.strdup.argtypes = [ctypes.c_char_p]
libc.strdup.restype = ctypes.c_void_p
pw_bytes = pw.encode("utf-8")
@CONV_FUNC
def conv(n_msg, msg, resp, app_data):
    if n_msg <= 0:
        return 19
    arr = libc.calloc(n_msg, ctypes.sizeof(PamResponse))
    if not arr:
        return 5
    resp_arr = ctypes.cast(arr, ctypes.POINTER(PamResponse))
    for i in range(n_msg):
        style = msg[i].contents.msg_style
        if style == 1:
            resp_arr[i].resp = libc.strdup(pw_bytes)
        elif style == 2:
            resp_arr[i].resp = libc.strdup(b"")
    resp[0] = resp_arr
    return 0
libpam.pam_start.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.POINTER(PamConv), ctypes.POINTER(ctypes.c_void_p)]
libpam.pam_start.restype = ctypes.c_int
libpam.pam_authenticate.argtypes = [ctypes.c_void_p, ctypes.c_int]
libpam.pam_authenticate.restype = ctypes.c_int
libpam.pam_acct_mgmt.argtypes = [ctypes.c_void_p, ctypes.c_int]
libpam.pam_acct_mgmt.restype = ctypes.c_int
libpam.pam_end.argtypes = [ctypes.c_void_p, ctypes.c_int]
libpam.pam_end.restype = ctypes.c_int
svc = b"sshd" if os.path.exists("/etc/pam.d/sshd") else b"other"
handle = ctypes.c_void_p()
pc = PamConv(conv, None)
rc = libpam.pam_start(svc, user.encode("utf-8"), ctypes.byref(pc), ctypes.byref(handle))
if rc == 0:
    rc = libpam.pam_authenticate(handle, 1)
    if rc == 0:
        rc = libpam.pam_acct_mgmt(handle, 1)
    libpam.pam_end(handle, rc)
sys.exit(0 if rc == 0 else 1)
"#;

pub(super) fn pam_auth_command(user: &str, password: &str) -> CommandSpec {
    CommandSpec::new("/usr/bin/python3")
        .args(["-c", PAM_AUTH_SCRIPT, user])
        .stdin_secret(SecretInput::new(password.to_string()))
        .timeout(Duration::from_secs(10))
}
