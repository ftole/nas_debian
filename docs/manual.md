# Manual Operativo y Diagnóstico

> **Para quién es:** administradores, operadores de respaldo y soporte técnico diario sobre **Debian 13 Trixie (`x86_64`)** (`v0.1.14`).
> **Relacionados:** [Discos y pools](./almacenamiento.md) • [Seguridad](./seguridad.md) • [Arquitectura](./arquitectura.md)

---

## 1. Según tu perfil, qué necesitas saber

* **Administrador del sistema:** instalas la plataforma (`install.sh`), aprovisionas el disco/rol (`nas deploy apply`), gestionas discos, usuarios y dominio AD, y aplicas endurecimiento opcional (`--harden-ssh`, `--init-aide`).
* **Operador de respaldos:** configuras tareas CIFS/SSH/Locales, supervisas que los volúmenes no pasen del **85%** (`>95%` o `<2 GiB` aborta la copia) y verificas *Golden Snapshots* (`auto_permanent`).
* **Usuario Windows de oficina:** accedes desde el Explorador (`\\SRV-NAS` o `\\<IP>`), recuperas archivos borrados en la carpeta oculta `.recycle` (retención 15 días) y puedes previsualizar Excel, Word, PowerPoint, PDF, ZIP y RAR desde el portal HTTPS sin instalar programas.

---

## 2. Instalación y puesta en marcha

### Paso 1: Instalar binarios, servicio web y Nginx TLS

```bash
curl -fsSL https://raw.githubusercontent.com/ftole/nas_debian/main/install.sh | sudo bash
```

O compilar desde fuentes en un repositorio local:

```bash
sudo bash install.sh --build-from-source
```

Esto instala `nas`, `nas-web`, `nas-tui`, `nasctl`, `nas-dev` (y symlink `nas-cli`), los wrappers `/usr/local/sbin/nas-*`, el usuario sin privilegios `nas-web`, certificado TLS autofirmado, `/etc/sudoers.d/nas-web-rust` validado y controles seguros base (`--safe-only`).

### Paso 2: Aprovisionar disco, rol y Samba

```bash
# Servidor departamental ARCHIVOS (formatea /dev/sdb; exige --format-token SI-FORMATEAR y --yes)
sudo nas deploy apply \
  --disk /dev/sdb \
  --role ARCHIVOS \
  --workgroup TEAM-JOFRATO \
  --netbios SRV-NAS \
  --admin admin \
  --format-token SI-FORMATEAR \
  --yes

# Central BACKUP en SSD reutilizando partición existente (--keep-data no formatea)
sudo nas deploy apply \
  --disk /dev/sdb \
  --role BACKUP \
  --ssd \
  --keep-data \
  --workgroup TEAM-JOFRATO \
  --netbios SRV-BKP \
  --admin admin \
  --yes
```

> [!NOTE]
> **Actualización desde versiones `<= 0.1.10`:** tras ejecutar `sudo nas update apply --yes`, corre `sudo bash /opt/nas_debian/current/packaging/install.sh` una sola vez para refrescar `sudoers` y la unidad systemd. En `v0.1.11+` ya puedes actualizar y revertir desde el panel web.

---

## 3. Interfaces de administración

### 3.1 Comandos `nas` (`--json` disponible en todo el CLI)

| Comando | Para qué sirve |
| :--- | :--- |
| `nas status` / `nas network` / `nas services` | Estado de CPU/RAM/IP, interfaces/Samba y demonios (`smbd`, `nmbd`, `wsdd2`, `nginx`, `nas-web`). |
| `nas diag` | Diagnóstico completo del servidor con código de salida apto para scripts. |
| `nas storage list` | Lista discos físicos y marca `protected: true` en el disco del sistema operativo. |
| `nas helper storage-apply <acción>` | Acciones privilegiadas: `create-pool` (`btrfs_single`, `btrfs_raid1`, `ext4`, `lvm_ext4`, `lvm_btrfs`), `extend-pool-target`, `remove-pool-device`, `umount-unit`, `wipe-disk`, `sanitize-fstab`, `scrub-unit-*`, `trim-unit`, `set-write-cache`, `smart-health`, `write-cache-status`, `ups-*`. |
| `nas users list` | Lista usuarios/grupos locales y de Samba. |
| `nas backup <list\|plan\|run\|freeze\|restore\|repair-runners\|deduplicate>` | Control de tareas, copias permanentes (`--permanent`), restauración local (`--target <ruta>`) y deduplicación. |
| `nas audit verify` | Valida la cadena criptográfica SHA-256 de `nas-audit`. |
| `nas security <status \| harden>` | Inspecciona o aplica endurecimiento (`--safe-only`, `--harden-ssh`, `--init-aide`, `--dry-run`). |
| `nas deploy <plan \| apply \| resources \| ensure-deps>` | Despliegue, cuotas `cgroup`/`sysctl` y auto-instalación de dependencias base. |
| `nas update <status \| check \| list \| verify \| sign \| pubkey \| plan \| apply \| rollback>` | Verificación `Ed25519`, actualización atómica A/B (`--yes`) y reversión (`sudo nas update rollback [--version <X.Y.Z>] --yes`). |
| `nas uninstall [--yes --purge --scope os]` | Retira servicios/configuración conservando intacto `/srv/nas`. |

### 3.2 Asistente terminal (`nas-tui`)

Ejecuta `sudo nas-tui` sobre cualquier consola o SSH (`Tab`/`Shift+Tab`/flechas para cambiar entre sus **12 secciones**; `F5`/`r` refresca; `q`/`Esc` sale).

### 3.3 Panel Web (`https://<IP-del-servidor>`)

La barra lateral organiza **12 accesos directos** hacia **14 vistas** (`Redes compartidas` se oculta automáticamente en nodos con rol `BACKUP`):

* **Archivos (`#files`):** explorador Drag & Drop, descarga ZIP por flujo (hasta `50 GiB`, staging fuera de `/tmp` y `/var`), visores offline (`.xlsx`, `.docx` aislado en `<iframe sandbox>`, `.pptx`, PDF, `.zip`, `.rar`), papelera `.trash`, y **eliminación/papelera privilegiada (`root`/`sudo`)** para limpiar subárboles dentro de `BACKUPS_*` manteniendo protegidos sus contenedores raíz, `LOGS_BACKUP`, `.nas_staging`, `.tmp_zip`, `.trash`, `unidades` y `unidades/<id>` (donde también se oculta `#btn-new-file`).
* **Respaldos (`#backups`):** alta/edición CIFS, SSH (`sshpass -f` o clave Ed25519) o Local, prueba de conexión con *rate-limit*, promoción ante advertencias toleradas `rsync` `0`/`23`/`24`, y selector de unidad independiente (`perm_dest_unit`) para copias permanentes inicial y mensual.
* **Almacenamiento (`#storage`):** gestión de discos, creación/ampliación de pools Btrfs o LVM, chequeo S.M.A.R.T., caché `-W0/-W1`, UPS USB (`nut`) y saneamiento `/etc/fstab`.
* **Notificaciones en vivo (campanita `#btn-notifications`):** sondeo automático (`/api/notifications`, caché `30s` invalidada al instante tras mutaciones, lectura y descarte persistentes en SQLite por huella con botones individuales `✓` y `×` y `Limpiar` global), alertas popup, tono offline vía *Web Audio API* (silenciable) y notificaciones de escritorio del navegador (`Notification` API tras autorización explícita).
* **Resto de módulos:** Dashboard, Bitácoras (`#logs`, con `admin`/`system` restringidos a administradores), Carpetas compartidas (`#shares`), Terminal web `tmux` (`#terminal`, solo superadmin), Usuarios y grupos (`#users`), Servicios (`#services`), Diagnóstico (`#diagnostics`), Red (`#networking`), Dominio AD (`#domain`), Aplicaciones (`#applications`) y Actualizaciones/Auditoría (`#updates`, `/audit`).

---

## 4. Mantenimiento y chequeo rápido en consola

| Frecuencia | Qué ocurre | Dónde / Comando |
| :--- | :--- | :--- |
| **Diaria (auto)** | Purga archivos en `.recycle` con >15 días | `/etc/cron.daily/nas-recycle-purge` |
| **Semanal (auto)** | TRIM en SSD/NVMe | `systemctl status fstrim.timer` |
| **Mensual (auto)** | Scrub Btrfs (día 1, `02:00` principal / `03:00` unidades) | `/etc/cron.d/nas-btrfs-scrub*` |
| **Semanal (manual)** | Respaldar estado del panel | `/var/lib/nas/nas.sqlite`, `/etc/nas/`, `/etc/samba/smb.conf`, `/etc/cron.d/backup_*` |
| **Mensual (manual)** | Verificar bitácora y buscar parches | `sudo nas audit verify && sudo nas update check` |

```bash
# Chequeo rápido de salud, discos y límites cgroup de nas-web
sudo nas status && sudo nas diag
lsblk -o NAME,SIZE,FSTYPE,MOUNTPOINT && findmnt /srv/nas
sudo nas audit verify
systemctl cat nas-web | grep -E "MemoryHigh|MemoryMax|CPUQuota|TasksMax"
```

---

## 5. Endurecimiento de Debian 13

Los controles seguros (`UFW` con auto-detección LAN y anti-lockout sobre `$SSH_CONNECTION`, `fail2ban` en `sshd`, `unattended-upgrades`, `auditd`, exclusiones `AIDE` y bloqueo de suspensión ACPI) ya se aplican automáticamente con `--safe-only` en `install.sh`, `nas deploy apply` y `nas update apply`.

Los únicos dos pasos bajo demanda quedan a decisión del administrador:

```bash
# 1. Revisar el estado real de seguridad del servidor
sudo nas security status

# 2. Simular o aplicar cierre de SSH por llave pública + base inicial AIDE
sudo nas security harden --dry-run
sudo nas security harden --apply --harden-ssh --init-aide
```

<details>
<summary>Referencia manual equivalente (UFW, SSH, fail2ban, ACPI y AIDE)</summary>

```bash
# Cortafuegos restrictivo usando tu subred LAN <red> (ej. <red>)
sudo sed -i 's/^IPV6=.*/IPV6=no/' /etc/default/ufw
sudo ufw default deny incoming
sudo ufw default allow outgoing
sudo ufw allow from <red> to any port 22,443,445,139 proto tcp
sudo ufw --force enable

# Endurecimiento SSH (solo tras verificar tu clave pública en ~/.ssh/authorized_keys)
sudo tee /etc/ssh/sshd_config.d/99-nas-hardening.conf >/dev/null <<'EOF'
PermitRootLogin no
PasswordAuthentication no
PubkeyAuthentication yes
X11Forwarding no
EOF
sudo sshd -t && sudo systemctl reload ssh

# Fail2ban, actualizaciones automáticas, máscara ACPI e inicialización AIDE
sudo systemctl enable --now fail2ban
sudo dpkg-reconfigure -plow unattended-upgrades
sudo systemctl mask sleep.target suspend.target hibernate.target hybrid-sleep.target
sudo aideinit && sudo mv /var/lib/aide/aide.db.new /var/lib/aide/aide.db
```

</details>

---

## 6. Solución de problemas frecuentes

| Problema | Causa probable | Qué hacer |
| :--- | :--- | :--- |
| **Lentitud o archivos bloqueados en Excel/Office** | Falta de atributos VFS o leases en Samba. | Verifica `testparm -s`: debe incluir `vfs objects = acl_xattr streams_xattr recycle`, `smb3 directory leases = auto`, `strict sync = yes`. |
| **No aparece en Explorador de Red Windows** | `wsdd2` caído o perfil de red Público en Windows. | Revisa `sudo systemctl status wsdd2 smbd nmbd` y prueba `\\<IP>` o `\\SRV-NAS`. |
| **Error `EAGAIN` al respaldar archivos abiertos Windows** | Bloqueos de rango de bytes SMB. | Revisa que el runner conserve `nobrl` (`ro,vers=3.1.1,noserverino,cache=none,soft,nobrl`). |
| **Quedó un `.inprogress_*` tras corte eléctrico** | Respaldo interrumpido o disco >95% lleno. | Libera espacio (`df -h /srv/nas`) y revisa `/srv/nas/LOGS_BACKUP/<id>.log`; la siguiente corrida limpia el temporal automáticamente. |
| **Cambios locales web no aparecen en Firefox** | Assets embebidos en el binario + caché HTTP (`max-age=300`). | Ejecuta `./scripts/deploy_local.sh` y recarga con **`Ctrl + Shift + R`**. |
| **Snapshots consumen espacio duplicado** | Permisos CIFS antiguos rompiendo `--link-dest`. | Ejecuta `sudo nas backup repair-runners` y `sudo nas backup deduplicate --dry-run`. |

<details>
<summary>Matriz preventiva FMEA (modos de falla y recuperación paso a paso)</summary>

| Área | Si falla... | Cómo evita pérdidas | Cómo recuperar |
| :--- | :--- | :--- | :--- |
| **Respaldo `rsync`** | Apagón a mitad de copia | Staging oculto `.inprogress_*` + trampa de limpieza; solo promueve con `rsync` `0`/`23`/`24`. | Relanzar la tarea; el snapshot anterior sigue intacto. |
| **Capacidad Btrfs** | Disco al 100% | Umbral híbrido (`2%` entre `2–32 GiB`, corte `95–98%`) vigilado cada 15 s. | Ajustar retención, borrar copias temporales y revisar `btrfs filesystem df /srv/nas`. |
| **Hardware / Corte eléctrico** | Disco cae en `ro` | `nofail,x-systemd.device-timeout=15s`, *scrub* mensual, `smartctl -H` y **UPS obligatorio**. | Probar `mount -o ro` o `ro,rescue=usebackuproot` (nunca `--repair` ni formatear primero). |
| **Update A/B** | Nuevo binario no responde | Verificación `SHA-256` + `Ed25519` antes de extraer + *healthcheck* tras reiniciar. | Automático con `--previous`, o manual vía `sudo nas update rollback --yes`. |
| **Operación de discos** | Selección errónea del disco SO | Bloqueo `is_os_disk()` + confirmación textual `SI-FORMATEAR` / `SI-DESTRUIR-DATOS`. | Si fallara disco SO, reinstalar Debian y montar disco de datos con `--keep-data`. |

</details>
