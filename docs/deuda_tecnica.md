# Deuda Técnica Activa (`v0.1.14`)

> **Para quién es:** equipo de desarrollo que planifica las próximas mejoras de mantenibilidad y cobertura.
> **Estado actual:** tras completar las olas `v0.1.11`–`v0.1.14` y los **3 lotes de remediación de auditoría** (`66879e4..8c15390`), hay **0 brechas críticas, altas ni medias abiertas** en código, pruebas o CI.

---

## Pendientes abiertos (prioridad baja / mejora continua)

| ID | Área | Qué falta y por qué conviene hacerlo |
| :--- | :--- | :--- |
| **DT-01** | **Modularización de archivos grandes** | Dividir gradualmente archivos que superan las ~800 líneas para facilitar mantenimiento: `crates/nas-web/templates/layout.html` (`~3,700` líneas), `crates/nas-engine/src/backup_dedup.rs` (`~3,035` líneas), `crates/nas-web/assets/js/app.js` (`~845` líneas), `src/core/{deploy,updater}.sh` y `scripts/qa_live_runner.py`. |
| **DT-02** | **Pruebas unitarias JS y E2E en navegador** | Hoy la puerta 3 de CI valida sintaxis (`node --check`) y `qa_ui_audit.py --static` verifica IDs/handlers. Falta añadir pruebas unitarias JS o E2E headless que ejerzan flujos de modal/UI en navegador real. |
| **DT-03** | **Nomenclatura interna heredada** | En Rust interno permanecen nombres como `ServerRole::Arquivos` (`nas-core/src/config.rs`) y `crates/nas-web/src/legacy.rs` (que atiende rutas productivas, no código muerto). Renombrar solo cuando no rompa contratos JSON/externos. |
| **DT-04** | **Retiro progresivo de shims Bash en BATS** | `src/core/*.sh` y `tests/parity/fixtures/*.php` se conservan solo porque las suites BATS y el extractor de paridad todavía validan contra ellos. Podrán retirarse cuando todas las pruebas apunten 100% a los binarios `nas` reales. |
| **DT-05** | **Pulido UX opcional en `#users`** | El rediseño principal de `#users` (KPI cards, pestañas, chips por rol y visor Samba en vivo) ya está en producción; solo quedan opcionales la asignación por *tag chips* arrastrables (Drag & Drop HTML5) y edición en lote en la matriz de permisos. |

---

<details>
<summary>Histórico cerrado (v0.1.11–v0.1.14 y Lotes de Auditoría 1–3)</summary>

* **Seguridad e integridad (cerrado):** `FileRoot` + `.tmp_zip`/`unidades/<id>` + papelera privilegiada (`files-delete` + `.trash/.meta`), `grp_superadmin` protegido contra escalada, `GET /api/logs` restringido a admins, `apply_staged_samba` sin TOCTOU, validación `Ed25519` en `install.sh`/`nas update`, secretos por `stdin` y `sshpass -f` (sin `SSHPASS` ni `argv`), escrituras atómicas `O_EXCL` en `/etc/*`, cero `.expect()` y cero `sh -c` en producción.
* **Almacenamiento y respaldos (cerrado):** `is_os_disk()` multi-padre, detección de pools Btrfs y PVs antes de `vgremove`, bloqueo de *overmount*, saneamiento `/etc/fstab` (`nofail`), `perm_dest_unit`/`PERM_ROOT` con `stat -c %d` y `mountpoint -q`, promoción `rsync` `0/23/24` + `-s`, RAII `ContainerProtectionGuard` en `backup_dedup.rs`, staging ZIP fuera de `/tmp`/`/var`, y ZIP64 streaming.
* **Backend Web, UI y CI (cerrado):** I/O bloqueante movido fuera de Tokio (`run_system_blocking`/`spawn_blocking`), auditoría `SUCCESS`/`FAILED` completa, rate-limits acotados y persistentes, atributos `data-*` en lugar de `onclick` interpolados, UI coherente en rol `BACKUP`, pruebas seguras RAII en servidor activo y puertas CI completas en `ci.yml` + `release.yml`.

</details>
