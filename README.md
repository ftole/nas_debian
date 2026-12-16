# NAS Debian 13 & Central de Respaldos Multiplataforma

<div align="center">

![Debian 13 Trixie](https://img.shields.io/badge/OS-Debian%2013%20Trixie-A81D33?style=for-the-badge&logo=debian&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-1.80%2B%20Workspace-000000?style=for-the-badge&logo=rust&logoColor=white)
![Versión](https://img.shields.io/badge/Release-v0.1.14-0EA5E9?style=for-the-badge)
![Samba 4](https://img.shields.io/badge/SMB-2.10..3.11%20%2B%20VFS-0078D6?style=for-the-badge&logo=windows&logoColor=white)
![Offline](https://img.shields.io/badge/Panel%20Web-100%25%20Offline-0F172A?style=for-the-badge)

**Servidor departamental de archivos SMB y central de copias de seguridad deduplicadas sobre Debian 13 (`x86_64`), pensado para redes cerradas sin nube y hardware sencillo.**

</div>

---

## En pocas palabras

Este proyecto convierte una instalación limpia de **Debian 13 Trixie** en un servidor NAS rápido, predecible y fácil de mantener, reemplazando viejos scripts frágiles por binarios nativos en **Rust**:

* **Carpetas compartidas para oficinas (+100 equipos):** Samba 4 ajustado para Excel/Office (`SMB2_10`–`SMB3_11`, firma obligatoria, módulos VFS `acl_xattr`/`streams_xattr`/`recycle`) y permisos heredables por grupo para evitar archivos bloqueados.
* **Respaldos sin duplicar espacio:** replica carpetas de Windows (`mount.cifs` solo lectura), servidores Linux (`SSH` + `rsync`) o rutas locales. Los archivos sin cambios se enlazan con `--link-dest` (ahorro típico >85%) y cada copia terminada se protege contra borrados accidentales (`chattr +i` / Btrfs `ro`).
* **Panel web 100% offline y bajo consumo:** todo el panel (iconos, terminal PTY y visores locales de Excel, Word, PowerPoint, PDF, ZIP y RAR) vive dentro de `nas-web` sin pedir recursos a internet.
* **Separación estricta de privilegios:** el panel web corre sin `root` (`nas-web`) y delega tareas administrativas en **10 subcomandos acotados** (`/usr/local/bin/nas helper <acción>`), dejando todo registrado en auditoría encadenada (`nas-audit`) y `auditd`.

![Arquitectura General del Sistema](./docs/assets/arquitectura_general.svg)

---

## Los 3 Roles del Servidor

Según la función de cada equipo en tu red, el asistente inicial adapta el formato de disco, Samba y las tareas automáticas:

| Rol | Para qué sirve | Filesystem por defecto | Qué configura automáticamente |
| :--- | :--- | :--- | :--- |
| **`ARCHIVOS`** | Servidor de carpetas para usuarios (`SRV-NAS`) | **`ext4`** *(admite `--btrfs`)* | Recursos compartidos `2770`, papelera `.recycle` con purga diaria (>15 días) y montaje resiliente (`commit=5,errors=remount-ro,nofail`). |
| **`BACKUP`** | Central dedicada de copias (`SRV-BKP`) | **`Btrfs`** *(admite `--ext4`)* | Contenedores protegidos `BACKUPS_HISTORICOS`, `BACKUPS_PERMANENTES` y `LOGS_BACKUP`, compresión `zstd:3`, *scrub* mensual y deduplicación automática. Oculta "Redes compartidas" en la UI. |
| **`ARCHIVOS_BACKUP`** | Nodo todo-en-uno para sedes pequeñas | **`Btrfs`** *(admite `--ext4`)* | Activa ambos mundos en el mismo servidor conservando el aislamiento de rutas protegidas. |

---

## Puesta en Marcha en 2 Pasos

> [!NOTE]
> Solo necesitas **Debian 13 Trixie (`x86_64`)** recién instalado con acceso `sudo`/`root` y un disco adicional para los datos (`/dev/sdb`, `/dev/nvme1n1`, etc.). El código bloquea cualquier formateo accidental sobre el disco del sistema operativo (`is_os_disk()`).

### 1. Instalar la plataforma

```bash
curl -fsSL https://raw.githubusercontent.com/ftole/nas_debian/main/install.sh | sudo bash
```

Si prefieres compilar localmente desde un repositorio clonado:

```bash
sudo bash install.sh --build-from-source
```

### 2. Aprovisionar disco, rol y Samba

```bash
# Ejemplo A: servidor departamental ARCHIVOS (formatea /dev/sdb; exige --yes y --format-token)
sudo nas deploy apply \
  --disk /dev/sdb \
  --role ARCHIVOS \
  --workgroup TEAM-JOFRATO \
  --netbios SRV-NAS \
  --admin admin \
  --format-token SI-FORMATEAR \
  --yes

# Ejemplo B: central BACKUP en SSD reutilizando partición existente (--keep-data no formatea)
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

Al terminar, entra a `https://<IP-del-servidor>`. Si la contraseña de `admin` se autogeneró, se imprime **una sola vez** en consola y su archivo temporal se borra al instante.

> [!IMPORTANT]
> **Requisito eléctrico en producción:** si usas discos de consumo (SSD SATA/NVMe sin protección contra pérdida de energía PLP), conecta un **UPS/No-Break** (integrable con `nut` desde el panel). Evita bloqueos del controlador en solo lectura tras un corte eléctrico.

---

## Interfaces de Administración

| Herramienta | Cómo acceder | Cuándo usarla |
| :--- | :--- | :--- |
| **Panel Web** | `https://<IP-del-servidor>` | Gestión diaria, explorador con visores offline, respaldos, usuarios, discos y terminal web. |
| **CLI (`nas`)** | `nas <subcomando> [--json]` | Diagnóstico rápido, automatización y tareas de mantenimiento (`status`, `diag`, `storage`, `backup`, `audit`, `update`). |
| **Asistente visual (`nas-tui`)** | `sudo nas-tui` | Operación con teclado por consola local o SSH sin abrir navegador. |
| **Flota remota (`nasctl`)** | `nasctl --inventory inventory.yaml` | Consultar o actualizar varios servidores por SSH al mismo tiempo. |

---

## ¿Qué documento leer según lo que necesites?

| Si quieres... | Entra aquí |
| :--- | :--- |
| **Instalar, operar, crear respaldos o resolver un fallo** | **[Manual Operativo](./docs/manual.md)** |
| **Entender cómo funciona el sistema por dentro** | **[Arquitectura](./docs/arquitectura.md)** • **[Discos y Pools Btrfs](./docs/almacenamiento.md)** |
| **Revisar cómo protegemos acceso, Samba, disco y actualizaciones** | **[Seguridad y Endurecimiento](./docs/seguridad.md)** |
| **Consultar tecnologías usadas y glosario de siglas** | **[Stack Tecnológico](./docs/tecnologias.md)** |
| **Compilar, desplegar cambios en vivo, correr CI o publicar release** | **[Laboratorio y Desarrollo](./docs/lab_y_desarrollo.md)** • **[Contrato `AGENTS.md`](./AGENTS.md)** |
| **Ver qué mejoras estructurales siguen abiertas hoy** | **[Deuda Técnica Viva](./docs/deuda_tecnica.md)** |

<details>
<summary>Mapa de diagramas vectoriales en <code>docs/assets/</code></summary>

* [arquitectura_general.svg](./docs/assets/arquitectura_general.svg) — Visión general de capas, panel web, `nas helper` y discos.
* [workspace_crates.svg](./docs/assets/workspace_crates.svg) — Cómo se relacionan los 11 crates del workspace Rust.
* [frontera_privilegios.svg](./docs/assets/frontera_privilegios.svg) — Flujo `nas-exec` / `sudo -n` hacia los 10 subcomandos `nas helper`.
* [roles_almacenamiento.svg](./docs/assets/roles_almacenamiento.svg) — Diferencias entre `ARCHIVOS`, `BACKUP` y `ARCHIVOS_BACKUP`.
* [modelo_seguridad.svg](./docs/assets/modelo_seguridad.svg) — Controles automáticos de fábrica vs endurecimiento bajo demanda.
* [flujo_backups.svg](./docs/assets/flujo_backups.svg) — Flujo completo de respaldos (`stdin`, `flock`, staging, retención y permanentes).
* [flujo_autenticacion_y_privilegios.svg](./docs/assets/flujo_autenticacion_y_privilegios.svg) — Ciclo HTTP/CSRF/`PBKDF2` hasta `nas helper`.
* [ciclo_release_y_actualizacion.svg](./docs/assets/ciclo_release_y_actualizacion.svg) — Puertas CI, firma `Ed25519` y actualización atómica A/B.
* [entorno_lab_worktrees.svg](./docs/assets/entorno_lab_worktrees.svg) — Trabajo paralelo seguro con `git worktree`.

</details>
