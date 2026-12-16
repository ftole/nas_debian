# Stack Tecnológico y Glosario

> **Para quién es:** cualquier persona del equipo que quiera saber **qué tecnologías usa la plataforma, por qué están ahí y qué significa cada sigla técnica**.

---

## 1. Núcleo Rust (11 *crates*)

Elegimos **Rust** (edición 2021, MSRV `1.80`, `#![forbid(unsafe_code)]`) para eliminar intérpretes pesados en reposo y asegurar tipos antes de tocar discos, cuentas o red:

| Pieza | Qué es | Qué problema resuelve aquí |
| :--- | :--- | :--- |
| **`axum` 0.8 + `tokio`** | Servidor HTTP y *runtime* asíncrono | Sirve el panel web en `127.0.0.1:8080` con latencia baja y aislamiento de tareas bloqueantes. |
| **SQLite (`rusqlite`, modo WAL)** | Base de datos embebida en `/var/lib/nas/nas.sqlite` | Guarda usuarios web, sesiones, auditoría y límites de intentos sin demonios externos (`WAL + synchronous=FULL`). |
| **`hmac` + `sha2`** | Primitivas criptográficas en Rust puro | Contraseñas en **`PBKDF2-HMAC-SHA512`** (`210,000` rondas) y tokens anti-CSRF **`HMAC-SHA256`**. |
| **`ed25519-dalek`** | Verificación de firma digital | Valida actualizaciones contra `/etc/nas/release.pub` (prioritario) o `packaging/release.pub`. |
| **`ratatui` + `crossterm`** | Interfaz interactiva de terminal | Impulsa `nas-tui` (`12` secciones navegables por SSH o consola sin entorno gráfico). |
| **`clap` 4** | Analizador de argumentos | Unifica `nas` y `nasctl` con salida tipada `--json` consistente. |
| **`zip` 2 (ZIP64)** | Compresor en streaming | Descarga carpetas grandes desde la web (hasta `50 GiB` en `ZIP_MAX_BYTES`) sin llenar la RAM. |

---

## 2. Panel Web 100% Offline (*Slate UI*)

Todo el frontend vive embebido dentro de `nas-web` (`14` vistas con `12` entradas principales en barra lateral y `52` iconos `<symbol>` inline en `layout.html`):

* **29 archivos JavaScript propios:** `app.js`, 4 utilidades en `assets/js/lib/` (`api.js`, `modal.js`, `toast.js`, `utils.js`) y 24 módulos en `assets/js/modules/` sin transpiladores ni CDN externos.
* **4 librerías locales (*vendor*) con carga bajo demanda** (en `crates/nas-web/assets/js/vendor/`):
  * `xlsx.full.min.js` (SheetJS): hojas `.xlsx`/`.xls`/`.ods`/`.csv` con sanitizador DOM estricto.
  * `docx-preview.min.js`: vista local de `.docx` dentro de un `<iframe sandbox>` aislado.
  * `jszip.min.js`: descompresión de `.docx`/`.pptx` e inspector local de `.zip`/`.jar`.
  * `unrar.js` + `unrar.wasm`: inspector WebAssembly de `.rar` en el navegador sin usar CPU del NAS.
* **Terminal web real (`tmux`):** sesiones PTY aisladas por usuario mediante `nas helper terminal`.

---

## 3. Almacenamiento, Samba y Sistema Operativo

| Capa | Tecnologías y parámetros clave | Por qué está configurado así |
| :--- | :--- | :--- |
| **Discos y filesystems** | `ext4` (`ARCHIVOS`), `Btrfs` `zstd:3` (`BACKUP`/`ARCHIVOS_BACKUP`), `LVM`, `smartmontools`, `hdparm`, `fstrim.timer` | Detección SSD/HDD automática vía `/sys/block`, sin `autodefrag` ni `discard=async`, *scrub* mensual con `ionice` idle y pre-chequeo S.M.A.R.T. |
| **Red Windows / AD** | Samba 4 (`SMB2_10`–`SMB3_11`, `server signing = mandatory`), `acl_xattr`, `streams_xattr`, `recycle`, `WSDD2`, `realmd` + `sssd` | Evita bloqueos de Excel en +100 puestos (`smb3 directory leases = auto`, `strict sync = yes`), habilita papelera de red `.recycle` y descubre equipos sin SMBv1. |
| **Copias de seguridad** | `rsync -aAXH -s --numeric-ids --link-dest`, `mount.cifs` (`ro,vers=3.1.1,soft,nobrl`), `OpenSSH` + `sshpass -f`, `flock` | `nobrl` permite copiar archivos abiertos en Windows; `-f` evita exponer contraseñas en `SSHPASS`/`ps`; `--link-dest` deduplica datos sin cambios. |
| **Dependencias base** | `sudo`, `curl`, `wget`, `acl`, `iproute2`, `ufw`, `fail2ban`, `auditd`, `aide`, `unattended-upgrades`, `nginx-light`, `sqlite3` | Auto-aprovisionadas desde un Debian 13 limpio tanto por `install.sh` como por `nas deploy ensure-deps` y `nas update`. |
| **Kernel y logs** | `99-nas-tuning.conf`, `99-nas-journald.conf` (`SystemMaxUse=256M`), `60-nas-readahead.rules` | Ajusta `vm.dirty_background_bytes` (`8–128 MiB`) y `vm.dirty_bytes` (`32–512 MiB`) según la RAM real; `vfs_cache_pressure=100`, `rp_filter=2`, IPv6 deshabilitado y suspensión enmascarada. |
| **Auditoría** | `web_audit` (SQLite) + `nas-audit` (cadena SHA-256) + `auditd` | `auditd` vigila `/etc/sudoers*`, `/etc/samba/smb.conf`, `/etc/backup-credentials/`, `/usr/local/bin/nas` y `/usr/local/sbin/nas-terminal`. |

---

## 4. Glosario rápido de siglas

| Sigla | Qué significa | En términos prácticos |
| :--- | :--- | :--- |
| **ACL** | *Access Control List* | Permisos detallados por usuario/grupo más allá de `rwx` básico. |
| **AD / SSSD** | *Active Directory / System Security Services Daemon* | Unión al dominio Windows para usar usuarios corporativos existentes. |
| **AIDE / FIM** | *Advanced Intrusion Detection Environment* | Detecta cambios inesperados en binarios o archivos clave de `/etc`. |
| **Bit Rot** | Degradación silenciosa de bits | Datos que se corrompen en disco sin avisar; Btrfs + *scrub* lo detecta. |
| **CDN** | *Content Delivery Network* | Servidores externos de internet; aquí están prohibidos (100% offline). |
| **CIFS / SMB** | *Common Internet File System / Server Message Block* | Protocolo de carpetas compartidas de Windows. |
| **CSRF** | *Cross-Site Request Forgery* | Ataque web que intenta ejecutar acciones usando tu sesión abierta; bloqueado con tokens HMAC. |
| **Hardlink** | Enlace duro (`--link-dest`) | Dos rutas apuntan al mismo archivo físico en disco ocupando 0 bytes extra. |
| **PLP** | *Power Loss Protection* | Condensadores en SSD empresariales para no perder datos ante apagones. |
| **PSI** | *Pressure Stall Information* | Métrica del kernel Linux que avisa si CPU, RAM o disco están saturados. |
| **PTY** | *Pseudo-Terminal* | Consola interactiva dentro del navegador (`tmux`). |
| **TOFU** | *Trust On First Use* | Acepta la huella SSH del servidor en la primera conexión y alerta si cambia después. |
| **WAL** | *Write-Ahead Logging* | Modo de SQLite seguro ante cortes eléctricos y más rápido con lecturas concurrentes. |
