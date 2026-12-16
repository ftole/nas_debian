# Seguridad y Endurecimiento

> **Para quién es:** auditores y administradores que quieren verificar exactamente **qué protege el sistema por defecto**, **qué requiere acción manual** y **cómo viajan credenciales y privilegios** (`v0.1.14`).

![Modelo de Seguridad en Profundidad](./assets/modelo_seguridad.svg)

---

## 1. Controles automáticos integrados

### 1.1 Acceso web, roles y anti-fuerza bruta

Implementado en `crates/nas-web/src/auth.rs`, `db.rs`, `extractors.rs` y `routes/auth.rs`:

* **Contraseñas seguras (`PBKDF2-HMAC-SHA512`):** `210,000` iteraciones con *salt* de 16 bytes (normalizado RFC 2104 sin `.expect()`). Si el usuario no existe, ejecuta un *dummy hash* para evitar enumeración por tiempos; hashes SHA-256 heredados se migran al primer login exitoso.
* **Bloqueo ante fuerza bruta (`SQLite WAL`):** bloquea con `429 Too Many Requests` (`Retry-After`) tras 5 intentos fallidos en 60 s en login, y aplica límites específicos en borrado privilegiado (`PRIV_DEL_MAX_KEYS = 1024`), pruebas de backup (`backup_test`) y operaciones AD (`domain_join`/`domain_leave`), además de responder `503` controlado si se satura `auth_ops`.
* **Sesiones y CSRF:** cookies `HttpOnly; SameSite=Strict; Secure` (`TTL` 8 h por defecto) y validación `HMAC-SHA256` en todas las rutas mutantes.
* **Extractores de rol estrictos:**
  * `AuthenticatedUser`: usuario activo con sesión.
  * `AdminUser`: administración del panel (incluye `GET /api/logs` fuentes `admin`/`system`).
  * `SuperAdminUser`: terminal PTY y operaciones críticas; se resuelve desde SQLite, grupo `grp_superadmin` y `/etc/nas/superadmin`. Un `AdminUser` **no** puede asignar `grp_superadmin` ni grupos maestros mediante la API de usuarios.

### 1.2 Visores offline y protección contra XSS / Path Traversal

* **Cabeceras de seguridad:** TLS 1.2/1.3 (certificado en `/etc/ssl/certs/nas-web.crt` y clave privada en `/etc/ssl/private/nas-web.key`), HSTS, `X-Frame-Options: SAMEORIGIN`, `nosniff`, `Referrer-Policy` y CSP estricta sin recursos externos.
* **Aislamiento de archivos de usuario:** `/api/files/raw` sirve con `Content-Security-Policy: default-src 'none'; sandbox`; las hojas `.xlsx` pasan por sanitizador DOM estricto y `.docx` se renderiza dentro de un `<iframe sandbox>` aislado; el frontend evita `eval`/`new Function` y migró atributos `onclick` interpolados a `data-*`.
* **Rutas confinadas y protegidas:** `FileRoot` valida symlinks y rutas canónicas dentro de `/srv/nas`, protegiendo `BACKUPS_HISTORICOS`, `BACKUPS_PERMANENTES`, `LOGS_BACKUP`, `.trash`, `.nas_staging`, `.tmp_zip`, `unidades` y `unidades/<id>` (incluyendo bloqueo en `delete_trash`/`restore_trash` para elementos marcados `privileged` en `.trash/.meta`). El staging ZIP nunca cae a `/tmp` ni `/var`.

### 1.3 Frontera de privilegios y manejo de secretos

![Flujo de Autenticación y Frontera de Privilegios](./assets/flujo_autenticacion_y_privilegios.svg)

* **Usuario de servicio acotado:** `nas-web` corre sin *shell* bajo `systemd` con `ProtectSystem=yes`, `ProtectKernelTunables=yes`, `ProtectKernelModules=yes`, `ProtectControlGroups=yes`, `PrivateTmp=yes`, `RestrictNamespaces=yes`, `MemoryDenyWriteExecute=yes`, `SystemCallFilter=@system-service` y `AmbientCapabilities=` vacío. Pertenece a `grp_samba` y `systemd-journal`. Usa `NoNewPrivileges=no` estrictamente acotado para poder invocar `sudo -n`.
* **Cero *shell* y cero secretos en `argv`/entorno:** `nas-exec` ejecuta `CommandSpec` sin `sh -c`, con `env_clear()` y redacción automática de secretos. Las contraseñas viajan por `stdin` o archivo `0600` (`sshpass -f` en backups y `test_ssh_conn`; nunca `SSHPASS` ni parámetros CLI).
* **Canal `nas helper` y escritura atómica:** `/etc/sudoers.d/nas-web-rust` (`0440`, prevalidado con `visudo -cf`) restringe `sudo -n` a `/usr/local/bin/nas helper <acción>` (10 subcomandos), `/usr/local/bin/nas --json security status`, `systemd-run` de actualización, servicios y `realm leave`. Las escrituras críticas (`/etc/samba/smb.conf`, `/etc/sudoers.d/*`, `/etc/fstab`, `/etc/cron.d/*`, `/etc/udev/rules.d/*`) usan temporales `O_EXCL` en el mismo filesystem, validación de sintaxis y `rename` atómico.
* **Auditoría triple:** `web_audit` en SQLite (cubriendo `SUCCESS`/`FAILED`/`DENIED` en mutaciones de archivos, usuarios, grupos, almacenamiento, backups y terminal), `nas-audit` encadenado SHA-256 (`nas audit verify`), y `auditd` (`packaging/nas.rules`) vigilando `/etc/sudoers*`, `/etc/samba/smb.conf`, `/etc/backup-credentials/`, `/usr/local/bin/nas` y `/usr/local/sbin/nas-terminal`.
* **Actualizaciones firmadas:** verifican `SHA-256` y firma `Ed25519` contra `/etc/nas/release.pub` (prioritario) o `packaging/release.pub` antes de tocar el sistema.

---

## 2. Endurecimiento en Debian 13 (automático vs bajo demanda)

`install.sh`, `nas deploy apply` y `nas update apply` corren automáticamente `nas security harden --apply --safe-only`:

| Control | Cómo queda tras instalar | Acción del administrador (si aplica) |
| :--- | :--- | :--- |
| **Cortafuegos `UFW`** | **Automático:** política `deny incoming`, abre SSH/HTTPS/SMB/`wsdd2` solo para la LAN detectada y preserva `$SSH_CONNECTION`. | Ninguna (respeta reglas previas salvo `--force-fw`). |
| **`fail2ban`** | **Automático:** jaula `[sshd]` con `backend = systemd` y `banaction = nftables`. | Ninguna. |
| **Parches OS y ACPI** | **Automático:** `unattended-upgrades` activo y `sleep`/`suspend`/`hibernate`/`hybrid-sleep` enmascarados. | Ninguna. |
| **SSH sin contraseña** | **Opcional bajo demanda** (para no dejarte fuera por accidente). | Verificar llaves y lanzar `sudo nas security harden --apply --harden-ssh`. |
| **Integridad `AIDE`** | **Exclusiones automáticas** (`/srv/nas`, `/var/lib/nas` excluidos). | Inicializar base con `sudo nas security harden --apply --init-aide` (o `aideinit`). |
| **Certificado TLS** | **Autofirmado** (`3650` días) en `/etc/ssl/certs/nas-web.crt` y `/etc/ssl/private/nas-web.key`. | Sustituir por certificado de CA interna/ACME en producción. |
| **Protección eléctrica** | Soporte `nut` integrado en panel bajo demanda. | Conectar **UPS/No-Break** (y SSD con PLP en `/`) en producción. |
