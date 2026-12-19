# Arquitectura del Sistema

> **Para quién es:** desarrolladores y administradores que quieren entender cómo encajan las piezas del sistema sobre **Debian 13 Trixie (`x86_64`)** (`v0.1.15`).
> **Relacionados:** [Manual de operación](./manual.md) • [Discos y pools](./almacenamiento.md) • [Seguridad](./seguridad.md) • [Stack y siglas](./tecnologias.md)

---

## 1. Los 4 principios que explican todo el diseño

Cada decisión técnica responde a una condición real del entorno donde corre este NAS:

1. **Funciona 100% sin internet:** todo el panel web (CSS, JS, 52 iconos SVG y visores de Excel/Word/RAR/ZIP) va compilado dentro del binario `nas-web`. En una red corporativa cerrada no falla ni llama a servidores externos.
2. **El panel web nunca corre como `root`:** `nas-web` trabaja bajo una cuenta restringida (`nas-web`) y jamás abre un intérprete de comandos (`sh -c`). Cualquier cambio real del sistema cruza un canal tipado hacia `/usr/local/bin/nas helper <subcomando>`.
3. **Consumo mínimo en reposo:** sin PHP, Python en servidor ni MySQL/Redis. Todo vive en binarios nativos Rust (`nas-web` con bundle `/js/bundle.js` en copia única `.rodata` y `MALLOC_ARENA_MAX=2`) y un único archivo **SQLite** en modo **WAL**.
4. **Cuidar discos económicos desde un Debian vacío:** asumimos un Debian 13 limpio solo con `curl` y `wget`. Las herramientas base se instalan automáticamente, el disco del sistema operativo nunca se toca por error (`is_os_disk()`), los snapshots nunca se recorren con `chmod -R`/`chattr -R`, y el consumo de CPU/RAM/E/S se regula con `ResourceBudget` y **cgroups**.

![Arquitectura General del Sistema](./assets/arquitectura_general.svg)

---

## 2. Cómo está organizado el código (11 *crates*)

El workspace Rust separa con claridad quién habla con el usuario (**interfaces**), quién aplica reglas del sistema (**lógica y seguridad**) y qué **tipos base** comparten todos. Los 8 crates de librería imponen `#![forbid(unsafe_code)]` y `#![deny(missing_docs)]`.

![Mapa del Workspace Rust (11 Crates)](./assets/workspace_crates.svg)

<details>
<summary>Desglose de los 11 crates por capa</summary>

| Capa | Crates | Responsabilidad principal |
| :--- | :--- | :--- |
| **Interfaces** | `nas-web`, `nas-cli` (`nas`), `nas-tui`, `nasctl`, `nas-dev` | Panel HTTP/HTML, CLI unificado con `--json`, asistente de consola, orquestador SSH multi-host y sincronización en laboratorio. |
| **Motor y seguridad** | `nas-engine`, `nas-exec`, `nas-audit`, `nas-ssh`, `nas-inventory` | Reglas de discos/Samba/usuarios/backups/updates, ejecución externa sin shell (`CommandSpec`), bitácora encadenada SHA-256 e inventario remoto. |
| **Base común** | `nas-core` | Roles (`ARCHIVOS`, `BACKUP`, `ARCHIVOS_BACKUP`), rutas (`NasPaths`), contratos JSON (`ApiResponse`), errores (`NasError`) y regulador `ResourceBudget`. |

</details>

---

## 3. Frontera de privilegios y dónde vive cada dato

### 3.1 De la petición web al sistema operativo (`nas helper`)

`nas-web` escucha solo localmente en `127.0.0.1:8080` detrás de **Nginx** con **TLS**. Cuando un botón requiere permisos de administrador en el sistema operativo, la petición atraviesa tres filtros:

![Frontera de Privilegios y Canal nas helper](./assets/frontera_privilegios.svg)

1. **Sesión y CSRF:** la ruta valida la cookie `HttpOnly`, el token `HMAC-SHA256` y el nivel de acceso (`AuthenticatedUser`, `AdminUser` o `SuperAdminUser`).
2. **Aislamiento de reactor:** `nas-web` nunca bloquea los hilos asíncronos de Tokio; las operaciones de sistema pasan por `run_system_blocking` / `run_heavy_blocking` acotadas por semáforos de `ResourceBudget`.
3. **Ejecución acotada:** `nas-exec` invoca `sudo -n /usr/local/bin/nas helper <subcomando>` con entorno limpio (`env_clear()`), timeouts explícitos y secretos enviados únicamente por `stdin`. Hoy existen **13 subcomandos**:
   * Gestión clásica (7): `samba-apply`, `share-dir`, `share-acl`, `accounts`, `backup-manage`, `storage-apply`, `terminal`.
   * Operaciones y sistema (6): `files-delete`, `purge-recycle`, `backup-dedup-migration`, `network-manage`, `security-audit`, `package-manage`.
   * *(Los ejecutables en `/usr/local/sbin/nas-*` se conservan como wrappers ligeros hacia `nas helper` por compatibilidad).*

### 3.2 Mapa de persistencia

Separar sistema operativo, configuración, estado y datos permite reinstalar Debian sin perder archivos ni respaldos:

| Ruta | Qué guarda | Por qué está separado |
| :--- | :--- | :--- |
| **`/var/lib/nas/` y `/var/lib/nas-root/`** | `nas.sqlite` (usuarios web, sesiones, auditoría, límites de intentos), `audit/audit.jsonl` (lectura streaming `O(1)`), caché de tamaños de respaldo, y estado privilegiado exclusivo de `root` en `/var/lib/nas-root/` | Estado ligero fácil de respaldar sin afectar datos de oficina y aislando archivos de control `root`. |
| **`/etc/nas/` y `/etc/samba/`** | Rol (`/etc/nas/role`), superadmin, clave pública `release.pub`, `smb.conf` y credenciales `0600` (`/etc/backup-credentials/`) | Configuración declarativa separada del almacenamiento masivo. |
| **`/opt/nas_debian/`** | Slots **A/B** (`releases/<ver>/` y enlace atómico `current`) | Permite actualizar o revertir versión en segundos con *rollback* automático. |
| **`/srv/nas/`** | Carpetas departamentales, unidades adicionales (`unidades/<id>`) y copias de seguridad (`BACKUPS_*`) | Vive en disco o pool dedicado, aislado de `/` y montado con `nofail`. |

---

## 4. Los 3 roles y el almacenamiento

No implementamos RAID por software `mdadm` ni *hot-spare* automático en segundo plano; cada punto de montaje (`/srv/nas` o `/srv/nas/unidades/<id>`) representa explícitamente un **volumen o pool independiente** (Btrfs `single`/`raid1`, `ext4` o `LVM` con `ext4`/`Btrfs`). Para el detalle completo de pools y recuperación tras apagones, consulta **[Discos y Pools Btrfs](./almacenamiento.md)**.

![Matriz de Roles y Arquitectura de Almacenamiento](./assets/roles_almacenamiento.svg)

---

## 5. Flujos clave en ejecución

### 5.1 Respaldos deduplicados y copias permanentes

![Pipeline de Respaldos, Staging Atómico y Deduplicación](./assets/flujo_backups.svg)

1. **Orígenes sin exponer credenciales:** conecta por **CIFS** (solo lectura, `nobrl` para archivos abiertos en Windows), **SSH** (`sshpass -f` con archivo `0600` o llave Ed25519 y `rsync -s`) o ruta local. Toda clave viaja por `stdin`.
2. **Exclusión y cuidado de disco:** toma cerrojo por tarea (`/var/lock/backup_<id>.lock`) y cola por volumen destino (`nas-pool-*`) para no competir en discos mecánicos; antes y cada 15 s verifica espacio libre mínimo (`2%` entre `2 GiB–32 GiB`, corte `95%–98%`).
3. **Copia atómica en `.inprogress_*`:** sincroniza contra el último snapshot válido (`--link-dest` + `--no-o --no-g` en CIFS) para ahorrar espacio con *hardlinks*. Solo si `rsync` termina limpio (código `0`, o advertencia tolerada `23`/`24` de archivo desaparecido en caliente), mueve el directorio a `snapshot_*` y sella con `chattr +i` / Btrfs `ro`.
4. **Permanentes en disco principal o unidad dedicada (`perm_dest_unit`):** cuando `auto_permanent` está activo, puede congelar la copia mensual/inicial en la misma unidad (por *hardlinks* O(1) tras validar `stat -c %d`) o en otra unidad (`/srv/nas/unidades/<id>/BACKUPS_PERMANENTES`) validando `mountpoint -q` y espacio antes de copiar.

### 5.2 Regulación automática de recursos (`ResourceBudget`)

`nas-core` lee RAM libre, núcleos visibles en **cgroups**, carga del sistema e indicadores **PSI** para:
* Dimensionar hilos bloqueantes en `nas-web` y responder `503` si la cola de logins o subidas se satura (evitando tumbar el servidor por falta de RAM).
* Calcular `vm.dirty_background_bytes` (`8–128 MiB`) y `vm.dirty_bytes` (`32–512 MiB`) proporcionales a la RAM, acotar trabajos en segundo plano (`systemd-run` con `Nice=19`, `IOSchedulingClass=idle`, `MemoryHigh`/`MemoryMax`) y frenar el *hashing* si el disco muestra congestión (incluyendo firmas parciales `PartialSig` de 32 B acotadas al cgroup en `backup_dedup`).

---

## 6. Decisiones de diseño (*ADRs* resumidos)

| Decisión | Por qué se eligió así | Qué implica |
| :--- | :--- | :--- |
| **Binarios Rust + SQLite WAL** | Sin *runtime* PHP/Python ni base de datos externa; arranque rápido y mínimo RAM en reposo. | Todo cambio de lógica o UI requiere recompilar para `x86_64`. |
| **Frontend incrustado en `nas-web`** | Cero dependencia de CDN ni internet en redes cerradas; despliegue en un único binario. | Tras editar HTML/JS/CSS hay que ejecutar `deploy_local.sh` y recargar navegador. |
| **Canal único `nas helper` + `nas-exec`** | Cero llamadas `sh -c` y separación real entre sesión web y privilegios `root`. | Nuevas acciones del SO exigen declararse tanto en la ruta web como en `nas helper`. |
| **Pool por punto de montaje** | Reglas honestas y recuperables en hardware de consumo sin prometer magia sobre controladores baratos. | La redundancia física depende de usar `btrfs_raid1`, respaldos cruzados y UPS. |
