# Almacenamiento, Discos y Pools Btrfs

> **Para quién es:** administradores que gestionan discos, amplían pools o recuperan volúmenes tras un apagón sobre **Debian 13 (`x86_64`)**.
> **Código fuente:** `crates/nas-engine/src/storage/` (`parsers.rs`, `pools.rs`, `health.rs`), `helpers/storage/` y `deploy/artifacts.rs`.

---

## 1. Reglas de oro en código y operación

1. **Nunca tocar el disco del sistema operativo:** `is_os_disk()` inspecciona `/` y `/boot` (incluyendo particiones, LVM y padres físicos) para impedir cualquier formateo o borrado accidental.
2. **Reconocer pools completos, no particiones sueltas:** si un pool Btrfs usa dos discos, ambos miembros aparecen ocupados (`in_use = true`, `pool_uuid`) para que nadie formatee el segundo disco por error.
3. **Un fallo de disco secundario nunca debe impedir el arranque:** todo montaje en `/etc/fstab` fuera de `/` usa `nofail,x-systemd.device-timeout=15s`, de modo que el servidor arranque y responda por SSH aunque un disco de datos esté desconectado.
4. **Cuidar SSDs y HDDs económicos:** prohibido `autodefrag` en Btrfs (destruye rendimiento y *hardlinks*), `discard=async` continuo y escrituras recursivas (`chmod -R`/`chown -R`/`chattr -R`) sobre árboles de snapshots.
5. **En recuperación o duda, solo lectura primero:** diagnosticar sin escribir (`lsblk`, `btrfs filesystem show`, `mount -o ro`, `smartctl -H`) antes de remontar en `rw`.

---

## 2. Qué revisa la plataforma antes de tocar un disco

| Fuente | Qué obtiene | Qué problema evita |
| :--- | :--- | :--- |
| **`lsblk -J`** | Topología física, `FSTYPE`, `UUID`, `MOUNTPOINT` | Detecta si `/srv/nas` está montado de verdad o si está escribiendo encima del disco raíz (`/`). |
| **`btrfs filesystem show`** | `BtrfsPoolInfo` (`uuid` lógico, `total_devices`, lista de `devices`) | Evita tratar discos miembros de un pool multi-disco como discos vacíos disponibles. |
| **`/proc/mounts`** | Opciones vivas en kernel (`rw` vs `ro`, opciones viejas) | Detecta caídas silenciosas a solo lectura (`ro`) u *overmounts* sin permiso de falla por permisos `2770`. |
| **`/etc/fstab`** | Entradas persistentes al arranque | Localiza entradas huérfanas (p. ej. LVMs viejos borrados) y opciones dañinas como `autodefrag`. |
| **`smartctl -H` / `hdparm`** | Salud física S.M.A.R.T. y estado de caché volátil (`-W`) | Aborta operaciones de escritura si el disco reporta `FAILED` y permite desactivar caché volátil DRAM. |

### Anomalías habituales que el sistema bloquea o corrige

* ***Overmount* en `/srv/nas/unidades/<id>`:** si montas un segundo disco en una ruta que ya tenía uno montado, el primero queda oculto. `add_unit` verifica `/proc/mounts` y bloquea el montaje duplicado.
* **Desmontaje en orden inverso (LIFO):** si existen unidades bajo `/srv/nas/unidades/<id>` y desmontas `/srv/nas`, hay que desmontar primero los montajes hijos más profundos.
* **Grupos LVM compartidos (`vgremove`):** antes de recrear un pool LVM (`lvm_ext4` / `lvm_btrfs`), `create_pool` verifica que todos los PVs del VG pertenezcan a los discos seleccionados para no destruir un volumen compartido de otro disco.
* **Destinos escritos por error en `/`:** `/api/storage/units` expone `data_root_on_os_disk` para advertir cuando `/srv/nas` vive sobre el disco del sistema operativo habiendo unidades adicionales disponibles.

---

## 3. Sistemas de archivos y opciones vigentes

| Perfil | Opciones aplicadas en `/etc/fstab` | Mantenimiento automático |
| :--- | :--- | :--- |
| **`ext4`** (`ARCHIVOS`) | `rw,noatime,commit=5,errors=remount-ro,nofail,x-systemd.device-timeout=15s` + `mkfs.ext4 -F -m 1` | `fstrim.timer` semanal en SSD/NVMe; *readahead* `1024 KB` (SSD) / `4096 KB` (HDD). |
| **`Btrfs`** (`BACKUP` / `ARCHIVOS_BACKUP` / pools) | `rw,noatime,compress=zstd:3,space_cache=v2,nofail,x-systemd.device-timeout=15s` *(añade `ssd` si `rotational=0`)* | Scrub mensual automático (`day 1` `02:00` en `/srv/nas` y `03:00` por unidad en `/etc/cron.d/nas-btrfs-scrub-unit-<id>`) con `nice -n 19 ionice -c 3` + `fstrim.timer`. |
| **`LVM` (`lvm_ext4` / `lvm_btrfs`)** | Mismo perfil según el filesystem elegido dentro del volumen lógico | Permite ampliar almacenamiento o agregar discos desde `/dashboard#storage`. |

---

## 4. Guía rápida: sanear o recuperar un volumen tras un incidente

> [!CAUTION]
> **Ante fallos de montaje o sospecha de corrupción Btrfs:** nunca lances `btrfs check --repair` ni formatees por impulso. Inspecciona primero en **solo lectura** (`ro`).

1. **Inspección segura (sin escribir un byte):**
   ```bash
   lsblk -o NAME,SIZE,FSTYPE,UUID,MOUNTPOINT
   sudo btrfs filesystem show
   sudo smartctl -H /dev/<disco>
   sudo dmesg -T | grep -iE 'I/O error|btrfs|ata|nvme' | tail -n 30
   ```
2. **Probar montaje en solo lectura (si un volumen Btrfs no monta tras corte eléctrico):**
   ```bash
   sudo mount -o ro /dev/<particion> /mnt/rescate
   # Si falla por árbol de raíces antiguo, probar en solo lectura:
   sudo mount -o ro,rescue=usebackuproot /dev/<particion> /mnt/rescate
   ```
3. **Limpiar `/etc/fstab` de entradas huérfanas o opciones obsoletas:**
   * Desde la UI: **Almacenamiento → Auditar y sanear `/etc/fstab`**, o por CLI con `nas helper storage-apply sanitize-fstab`.
   * Siempre guarda respaldo automático en `/etc/fstab.bak.<epoch>`, aplica escritura atómica, valida con `systemctl daemon-reload` y limpia entradas viejas cuyo origen ya no existe.
4. **Verificar salud final en producción:**
   ```bash
   findmnt /srv/nas
   sudo btrfs filesystem df /srv/nas
   sudo btrfs device stats /srv/nas
   sudo nas diag
   ```
