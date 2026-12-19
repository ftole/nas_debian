# Deuda Técnica Activa (`v0.1.15`)

> **Para quién es:** equipo de desarrollo que planifica las próximas mejoras de mantenibilidad y cobertura.
> **Estado actual:** tras completar las olas `v0.1.11`–`v0.1.15` (incluyendo modularización de monolitos, bundle JS en copia única y optimización de RAM/streaming), hay **0 brechas críticas, altas, medias ni bajas abiertas** en código, pruebas o CI.

---

## Pendientes abiertos (prioridad baja / mejora continua)

| ID | Área | Qué falta y por qué conviene hacerlo |
| :--- | :--- | :--- |
| **DT-01** | **Modularización de archivos restantes** | Ya se dividieron `backup_dedup`, `notifications`, `network_ops`, `trash`, `privileged_delete`, `helpers/network`, `helpers/security_audit`, `helper/dispatch`, `misc.js` y `system/apps.js`. Quedan pendientes los restantes >800 líneas (`crates/nas-web/templates/layout.html`, `crates/nas-engine/src/backup_dedup/mod.rs`, `helpers/backup/{migrate,install,permanent,restore}.rs`, `src/core/{deploy,updater}.sh`). |
| **DT-02** | **Pruebas unitarias JS y E2E en navegador** | Hoy la puerta 3 de CI valida sintaxis (`node --check`) y `qa_ui_audit.py --static` verifica IDs/handlers. Falta añadir pruebas unitarias JS o E2E headless que ejerzan flujos de modal/UI en navegador real. |
| **DT-03** | **Nomenclatura interna heredada** | En Rust interno permanecen nombres como `ServerRole::Arquivos` (`nas-core/src/config.rs`) y `crates/nas-web/src/legacy.rs` (que atiende rutas productivas, no código muerto). Renombrar solo cuando no rompa contratos JSON/externos. |
| **DT-04** | **Retiro progresivo de shims Bash en BATS** | `src/core/*.sh` y `tests/parity/fixtures/*.php` se conservan solo porque las suites BATS y el extractor de paridad todavía validan contra ellos. Podrán retirarse cuando todas las pruebas apunten 100% a los binarios `nas` reales. |
| **DT-05** | **Pulido UX opcional en `#users`** | El rediseño principal de `#users` (KPI cards, pestañas, chips por rol y visor Samba en vivo) ya está en producción; solo quedan opcionales la asignación por *tag chips* arrastrables (Drag & Drop HTML5) y edición en lote en la matriz de permisos. |

---

<details>
<summary>Histórico cerrado (v0.1.11–v0.1.14 y Lotes de Auditoría 1–6)</summary>

* **Seguridad e integridad (cerrado):** `FileRoot` (`resolve` bloqueando symlinks intra-raíz y `resolve_readable` bloqueando `.trash`, `.nas_staging`, `.tmp_zip`, `LOGS_BACKUP`, `.freeze_meta.json`, `.upload-*`, `zip_*.tmp` y bloqueo de `?root=nas|principal` en rol `BACKUP`) + `.tmp_zip`/`unidades/<id>` + papelera privilegiada (`files-delete` + `.trash/.meta`, verificación de credenciales externas AD/SSSD por PAM `libpam.so.0` sin bypass `sudo`), validación temprana de destino en `files_upload_inner`, `grp_superadmin`/grupos maestros protegidos contra escalada en todos los endpoints de usuarios, restauración local restringida a `/srv/nas/`, `GET /api/logs` restringido a admins, auditoría completa en `logout` y `system_reboot` (`SUCCESS`/`FAILED`), validación de rol antes de `render_shell`, validación de secretos antes de escapar vía `/usr/bin/systemd-run` y rutas absolutas `/usr/bin/nice`, `apply_staged_samba` (`O_EXCL` + entropía `0600`) sin TOCTOU, escrituras atómicas `O_EXCL` en `/etc/nut/*` y `backup/install.rs` antes de `chown`/`rename`, `symlink_metadata` en `CRED_FILE` CIFS y `!is_symlink()` en contenedores de `backup_dedup.rs`, validación `Ed25519` en `install.sh`/`nas update` y `updater.sh` sin descargas ni fallbacks predecibles en `/tmp`, secretos fuera de `nas deploy plan`, `BackupTask::plan` sin `sshpass -e` y `sshpass -f` (sin `SSHPASS` ni `argv`), escrituras atómicas `O_EXCL` en `/etc/*`, sudoers `nas-web-rust` acotado para `realm` y `rollback` y validado con `visudo -cf` en BATS (`PATH="$PATH:/usr/sbin"`), CSP con `blob:` y `'wasm-unsafe-eval'`, `aide-common` en dependencias base, `workflow_dispatch` en `release.yml` vía `env:`, regex `StrictHostKeyChecking=no` ampliado en CI, cero `.expect()` y cero `sh -c` en producción.
* **Almacenamiento y respaldos (cerrado):** `is_os_disk()` multi-padre, detección de pools Btrfs y PVs/VGs (incluyendo particiones) unificada en `check_and_clean_lvm_for_disks` antes de `pvcreate`/`vgremove` (también al ampliar pools LVM), bloqueo de *overmount*, saneamiento `/etc/fstab` (`nofail`), `perm_dest_unit`/`PERM_ROOT` con `stat -c %d` y `mountpoint -q`, promoción `rsync` `0/23/24` + `-s`, RAII `ContainerProtectionGuard` en `backup_dedup.rs`, staging ZIP/`install.sh`/`updater.sh` fuera de `/tmp`/`/var` y `/`, y ZIP64 streaming.
* **Backend Web, UI y CI (cerrado):** I/O bloqueante y `Drop` de temporales fuera de Tokio (`run_system_blocking`/`run_heavy_blocking`/`spawn_blocking`), `daemon_reload` verificando resultado, `TestDirGuard`/`TestFileRoot` RAII en pruebas unitarias de `nas-web`, auditoría `SUCCESS`/`FAILED` completa, rate-limits acotados y persistentes, atributos `data-*` en lugar de `onclick` interpolados, `#btn-preview-edit` oculto en rutas protegidas, UI coherente en rol `BACKUP` (incluyendo ocultamiento de pestaña/matriz de permisos en `#users`), verificación `/healthz` con reintentos en `packaging/install.sh`, retiro de `assets.sha256` obsoleto, pruebas seguras RAII en servidor activo y puertas CI completas en `ci.yml` + `release.yml`.

</details>
