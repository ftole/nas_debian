//! Implementación del comando `nas helper` y sus subcomandos fuertemente tipados.

use std::path::PathBuf;

use clap::Subcommand;

mod dispatch;

pub use dispatch::run_helper;

/// Acciones disponibles bajo `nas helper`.
#[derive(Debug, Subcommand)]
pub enum HelperAction {
    /// Aplica una configuración validada de Samba desde staging.
    #[command(alias = "samba_apply")]
    SambaApply {
        /// Archivo de configuración en staging (/var/lib/nas/staging/smbconf_*).
        staged_file: PathBuf,
    },
    /// Crea el directorio de un recurso compartido con permisos 2770.
    #[command(alias = "share_dir")]
    ShareDir {
        /// Nombre del recurso.
        #[arg(long, short)]
        name: Option<String>,
        /// Unidad de almacenamiento (por defecto: principal).
        #[arg(long, short)]
        unit: Option<String>,
        /// Nombre posicional (compatibilidad con wrappers).
        pos_name: Option<String>,
        /// Unidad posicional (compatibilidad con wrappers).
        pos_unit: Option<String>,
    },
    /// Aplica o revoca ACLs POSIX sobre un recurso compartido.
    #[command(alias = "share_acl")]
    ShareAcl {
        /// Ruta dentro de /srv/nas/.
        #[arg(long)]
        path: Option<String>,
        /// Grupo o usuario (ej: grp_sistemas o juan).
        #[arg(long)]
        principal: Option<String>,
        /// Nivel de acceso (read, write, none).
        #[arg(long)]
        level: Option<String>,
        /// Ruta posicional (compatibilidad).
        pos_path: Option<String>,
        /// Principal posicional (compatibilidad).
        pos_principal: Option<String>,
        /// Nivel posicional (compatibilidad).
        pos_level: Option<String>,
    },
    /// Gestión de usuarios y grupos corporativos.
    Accounts {
        #[command(subcommand)]
        action: AccountsAction,
    },
    /// Gestión y control de tareas de respaldo.
    #[command(alias = "backup_manage")]
    BackupManage {
        #[command(subcommand)]
        action: BackupManageAction,
    },
    /// Operaciones de almacenamiento físico, LVM y Btrfs.
    #[command(alias = "storage_apply")]
    StorageApply {
        #[command(subcommand)]
        action: StorageApplyAction,
    },
    /// Sesiones interactivas de terminal PTY sobre tmux.
    Terminal {
        /// Usuario POSIX autenticado.
        #[arg(short, long)]
        user: String,
        #[command(subcommand)]
        action: TerminalAction,
    },
    /// Purga archivos en las papeleras de reciclaje Samba (.recycle).
    #[command(alias = "purge_recycle")]
    PurgeRecycle {
        /// Días de antigüedad para purgar (por defecto: 15).
        #[arg(long, default_value_t = 15)]
        days: u32,
    },
    /// Repara runners y lanza (una sola vez) la migración de deduplicación de respaldos.
    #[command(alias = "backup_dedup_migration")]
    BackupDedupMigration,
    /// Elimina un archivo o carpeta con credenciales privilegiadas (root/sudo) vía stdin.
    #[command(alias = "files_delete")]
    FilesDelete,
    /// Gestión segura de red con protección anti-rotura y reversión automática.
    #[command(alias = "network_manage")]
    NetworkManage {
        #[command(subcommand)]
        action: NetworkManageAction,
    },
    /// Auditorías integrales de seguridad bajo demanda (`quick`, `lynis`, `aide`).
    #[command(alias = "security_audit")]
    SecurityAudit {
        #[command(subcommand)]
        action: SecurityAuditAction,
    },
    /// Gestión controlada de paquetes Debian y actualizaciones de software (`nas helper package-manage`).
    #[command(alias = "package_manage")]
    PackageManage {
        #[command(subcommand)]
        action: PackageManageAction,
    },
}

/// Subcomandos de gestión segura de red (`nas helper network-manage`).
#[derive(Debug, Subcommand)]
pub enum NetworkManageAction {
    /// Configura servidores DNS IPv4 de forma atómica.
    #[command(alias = "set_dns")]
    SetDns {
        /// Lista de servidores DNS IPv4 separados por coma o espacio.
        servers: String,
    },
    /// Actualiza el Workgroup SMB (bloqueado si el servidor pertenece a AD).
    #[command(alias = "set_workgroup")]
    SetWorkgroup {
        /// Nuevo Workgroup NetBIOS (máx. 15 caracteres).
        workgroup: String,
    },
    /// Reinicia o activa/desactiva un servicio de descubrimiento (`wsdd2` o `nmbd`).
    #[command(alias = "control_discovery")]
    ControlDiscovery {
        /// Servicio permitido (`wsdd2` o `nmbd`).
        service: String,
        /// Acción (`restart`, `enable` o `disable`).
        action: String,
    },
    /// Aplica configuración IPv4/MTU de una interfaz con auto-reversión en 90 segundos.
    #[command(alias = "apply_interface")]
    ApplyInterface {
        /// Nombre de la interfaz (`eno1`, `eth0`, etc.).
        iface: String,
        /// Modo (`static` o `dhcp`).
        mode: String,
        /// Dirección CIDR (ej. `10.10.1.222/24`) si `mode == static`.
        #[arg(long)]
        address: Option<String>,
        /// Puerta de enlace IPv4 opcional si `mode == static`.
        #[arg(long)]
        gateway: Option<String>,
        /// MTU opcional (`576..=9000`).
        #[arg(long)]
        mtu: Option<u32>,
    },
    /// Confirma la conectividad tras un cambio de interfaz y cancela la auto-reversión.
    #[command(alias = "confirm_pending")]
    ConfirmPending,
    /// Revierte inmediatamente el cambio de red pendiente al respaldo anterior.
    #[command(alias = "rollback_pending")]
    RollbackPending,
    /// Lista estado y reglas actuales del cortafuegos UFW en JSON.
    #[command(alias = "firewall_list")]
    FirewallList,
    /// Habilita un puerto TCP/UDP en UFW con comentario obligatorio explicando su función.
    #[command(alias = "allow_port")]
    AllowPort {
        /// Puerto TCP/UDP (1..=65535).
        port: u16,
        /// Protocolo (`tcp` o `udp`).
        proto: String,
        /// Comentario descriptivo de su función.
        comment: String,
    },
    /// Elimina una regla no crítica de puerto en UFW.
    #[command(alias = "remove_port")]
    RemovePort {
        /// Puerto TCP/UDP (1..=65535).
        port: u16,
        /// Protocolo (`tcp` o `udp`).
        proto: String,
    },
}

/// Subcomandos de auditoría de seguridad (`nas helper security-audit`).
#[derive(Debug, Subcommand)]
pub enum SecurityAuditAction {
    /// Lanza una auditoría (`quick`, `lynis`, `aide` o `aide_init`).
    Run {
        /// Modo de auditoría (`quick`, `lynis`, `aide`, `aide_init`).
        mode: String,
    },
    /// Worker ejecutado en segundo plano vía `systemd-run`.
    Worker {
        /// Modo del worker (`lynis`, `aide`, `aide_init`).
        mode: String,
    },
    /// Devuelve en JSON el estado actual de auditorías y herramientas.
    Status,
}

/// Subcomandos de gestión controlada de paquetes (`nas helper package-manage`).
#[derive(Debug, Subcommand)]
pub enum PackageManageAction {
    /// Lista paquetes instalados y actualizaciones disponibles en caché local.
    Status,
    /// Sincroniza índices de repositorios Debian (`apt-get update`).
    Check,
    /// Actualiza un único paquete instalado sin tocar otros paquetes ni configuraciones locales.
    UpgradeOne {
        /// Nombre del paquete Debian.
        package: String,
    },
    /// Actualiza todos los paquetes con actualización disponible sin `autoremove` ni borrar configuraciones.
    UpgradeAll,
    /// Worker ejecutado en segundo plano vía `systemd-run`.
    Worker {
        /// Modo del worker (`check`, `upgrade_one`, `upgrade_all`).
        mode: String,
        /// Paquete objetivo cuando `mode == "upgrade_one"`.
        package: Option<String>,
    },
}

/// Subcomandos de gestión de cuentas (`nas helper accounts`).
#[derive(Debug, Subcommand)]
pub enum AccountsAction {
    /// Crea un usuario nuevo.
    #[command(alias = "create_user")]
    CreateUser {
        username: String,
        full_name: String,
        #[arg(default_value = "-")]
        password: String,
        #[arg(default_value = "0")]
        admin: String,
        #[arg(default_value = "0")]
        web: String,
        #[arg(default_value = "0")]
        samba: String,
        #[arg(default_value = "")]
        groups: String,
    },
    /// Actualiza un usuario existente.
    #[command(alias = "update_user")]
    UpdateUser {
        username: String,
        full_name: String,
        #[arg(default_value = "--keep-password")]
        password: String,
        #[arg(default_value = "0")]
        admin: String,
        #[arg(default_value = "0")]
        web: String,
        #[arg(default_value = "0")]
        samba: String,
        #[arg(default_value = "")]
        groups: String,
    },
    /// Activa o suspende una cuenta de usuario.
    #[command(alias = "toggle_user")]
    ToggleUser {
        username: String,
        #[arg(default_value = "1")]
        enable: String,
    },
    /// Elimina una cuenta de usuario.
    #[command(alias = "delete_user")]
    DeleteUser { username: String },
    /// Crea un grupo corporativo.
    #[command(alias = "create_group")]
    CreateGroup { group: String },
    /// Renombra un grupo corporativo.
    #[command(alias = "rename_group")]
    RenameGroup { old: String, new: String },
    /// Elimina un grupo corporativo.
    #[command(alias = "delete_group")]
    DeleteGroup { group: String },
    /// Añade un usuario a un grupo.
    #[command(alias = "add-member", alias = "add_group_member", alias = "add_member")]
    AddGroupMember { username: String, group: String },
    /// Quita un usuario de un grupo.
    #[command(
        alias = "remove-member",
        alias = "remove_group_member",
        alias = "remove_member"
    )]
    RemoveGroupMember { username: String, group: String },
    /// Reporta el estado TSV de las cuentas gestionables.
    Status,
}

/// Subcomandos de tareas de respaldo (`nas helper backup-manage`).
#[derive(Debug, Subcommand)]
pub enum BackupManageAction {
    /// Instala una tarea preparada desde /var/lib/nas/staging.
    Install { id: String },
    /// Valida e instala una tarea a partir de su especificación JSON por entrada estándar.
    #[command(alias = "install_spec")]
    InstallSpec {
        /// Omite la congelación inicial síncrona (p. ej. al iniciar una migración permanente).
        #[arg(long)]
        skip_initial_freeze: bool,
    },
    /// Escribe o actualiza el cron de una tarea.
    #[command(alias = "write_cron")]
    WriteCron {
        id: String,
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        content: Option<String>,
        /// Archivo o '-' para stdin posicional (compatibilidad).
        pos_file: Option<PathBuf>,
    },
    /// Elimina el cron de una tarea.
    #[command(alias = "delete_cron")]
    DeleteCron { id: String },
    /// Escribe o actualiza el archivo de credenciales.
    #[command(alias = "write_cred")]
    WriteCred {
        id: String,
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        content: Option<String>,
        /// Archivo o '-' para stdin posicional (compatibilidad).
        pos_file: Option<PathBuf>,
    },
    /// Elimina el archivo de credenciales.
    #[command(alias = "delete_cred")]
    DeleteCred { id: String },
    /// Ejecuta manualmente una tarea de respaldo en segundo plano.
    #[command(alias = "run", alias = "run_manual")]
    RunManual { id: String },
    /// Detiene una tarea de respaldo en ejecución.
    Stop { id: String },
    /// Muestra las últimas líneas de la bitácora.
    Logs {
        id: String,
        #[arg(default_value = "200")]
        lines: usize,
    },
    /// Elimina una tarea conservando sus respaldos.
    Delete { id: String },
    /// Prueba la conectividad de un recurso CIFS.
    #[command(alias = "test_cifs")]
    TestCifs {
        host: String,
        share: String,
        user: String,
        #[arg(long)]
        password: Option<String>,
    },
    /// Prueba la conectividad SSH.
    #[command(alias = "test_ssh")]
    TestSsh {
        host: String,
        port: u16,
        user: String,
        #[arg(long)]
        password: Option<String>,
    },
    /// Prueba de conectividad genérica (cifs|ssh|local).
    Test {
        proto: String,
        host: String,
        target: String,
        #[arg(default_value = "22")]
        port: u16,
        #[arg(default_value = "")]
        user: String,
    },
    /// Congela el último snapshot como respaldo permanente inmutable.
    Freeze {
        /// Identificador de la tarea.
        id: String,
        /// Etiqueta descriptiva opcional.
        tag: Option<String>,
    },
    /// Lista los respaldos permanentes inmutables (Golden Snapshots).
    #[command(alias = "list_permanent")]
    ListPermanent {
        /// Identificador de la tarea para filtrar.
        id: Option<String>,
    },
    /// Restaura un snapshot hacia el origen de red o destino local.
    Restore {
        /// Identificador de la tarea.
        id: String,
        /// Nombre o ruta del snapshot a restaurar.
        snapshot: String,
        /// Destino local personalizado opcional.
        #[arg(long)]
        target: Option<String>,
    },
    /// Elimina un respaldo permanente inmutable.
    #[command(alias = "delete_permanent")]
    DeletePermanent {
        /// Identificador de la tarea.
        id: String,
        /// Nombre de la carpeta del respaldo (ej. FULL_2026-10-30_190000).
        name: String,
    },
    /// Lanza en segundo plano la migración de respaldos permanentes entre unidades.
    #[command(alias = "migrate_permanent")]
    MigratePermanent {
        /// Identificador de la tarea.
        id: String,
        /// Unidad origen (`principal` o `<id>`).
        source_unit: String,
        /// Unidad destino (`principal` o `<id>`).
        target_unit: String,
    },
    /// Worker ejecutado vía `systemd-run` para migrar respaldos permanentes.
    #[command(alias = "migrate_permanent_worker")]
    MigratePermanentWorker {
        /// Identificador de la tarea.
        id: String,
        /// Unidad origen (`principal` o `<id>`).
        source_unit: String,
        /// Unidad destino (`principal` o `<id>`).
        target_unit: String,
    },
}

/// Subcomandos de almacenamiento (`nas helper storage-apply`).
#[derive(Debug, Subcommand)]
pub enum StorageApplyAction {
    /// Limpia firmas y particiones de un disco.
    #[command(alias = "wipe_disk")]
    WipeDisk { confirm: String, device: String },
    /// Formatea un disco/partición y lo monta en /srv/nas.
    #[command(alias = "format", alias = "format_single")]
    FormatSingle {
        confirm: String,
        device: String,
        #[arg(default_value = "ext4")]
        fstype: String,
        #[arg(default_value = "0")]
        unmount: String,
    },
    /// Configura LVM sobre un disco y lo monta en /srv/nas.
    #[command(alias = "lvm", alias = "setup_lvm")]
    SetupLvm {
        confirm: String,
        disk: String,
        vg: String,
        lv: String,
        #[arg(default_value = "100%FREE")]
        size: String,
        #[arg(default_value = "ext4")]
        fstype: String,
        #[arg(default_value = "0")]
        unmount: String,
    },
    /// Extiende un grupo de volúmenes LVM existente.
    #[command(alias = "extend_pool")]
    ExtendPool { confirm: String, device: String },
    /// Extiende un pool existente (/srv/nas o /srv/nas/unidades/<id>) en LVM o Btrfs.
    #[command(alias = "extend_pool_target")]
    ExtendPoolTarget {
        confirm: String,
        target: String,
        device: String,
        #[arg(default_value = "0")]
        metadata_raid1: String,
    },
    /// Crea un nuevo pool (1 o N discos) con Btrfs (single/raid1), ext4 o LVM.
    #[command(alias = "create_pool")]
    CreatePool {
        confirm: String,
        target: String,
        mode: String,
        devices: String,
        #[arg(default_value = "0")]
        unmount: String,
    },
    /// Sanea /etc/fstab retirando entradas huérfanas y normalizando nofail.
    #[command(alias = "sanitize_fstab")]
    SanitizeFstab { confirm: String },
    /// Crea un subvolumen Btrfs en /srv/nas.
    #[command(alias = "subvolume", alias = "create_subvolume")]
    CreateSubvolume { confirm: String, name: String },
    /// Elimina un subvolumen Btrfs en /srv/nas.
    #[command(alias = "delete_subvolume")]
    DeleteSubvolume { confirm: String, name: String },
    /// Formatea y monta una unidad en /srv/nas/unidades/<unidad>.
    #[command(alias = "add-unit", alias = "add_unit", alias = "mount_unit")]
    MountUnit {
        confirm: String,
        device: String,
        unit: String,
        #[arg(default_value = "ext4")]
        fstype: String,
    },
    /// Desmonta una unidad y la retira de /etc/fstab.
    #[command(alias = "umount_unit")]
    UmountUnit { confirm: String, unit: String },
    /// Retira un miembro de un pool Btrfs multi-dispositivo en línea.
    #[command(alias = "remove_pool_device")]
    RemovePoolDevice {
        confirm: String,
        target: String,
        device: String,
    },
    /// Consulta el estado de scrub Btrfs de una unidad o /srv/nas.
    #[command(alias = "scrub_unit_status")]
    ScrubUnitStatus { unit: String },
    /// Inicia scrub Btrfs en una unidad o /srv/nas.
    #[command(alias = "scrub_unit_start")]
    ScrubUnitStart { unit: String },
    /// Ejecuta fstrim en una unidad o /srv/nas.
    #[command(alias = "trim_unit")]
    TrimUnit { unit: String },
    /// Activa o desactiva la caché volátil de escritura de un disco físico con regla udev.
    #[command(alias = "set_write_cache")]
    SetWriteCache {
        confirm: String,
        device: String,
        mode: String,
    },
    /// Consulta el estado S.M.A.R.T. de un dispositivo físico (solo lectura, para uso acotado desde nas-web).
    #[command(alias = "smart_health")]
    SmartHealth { device: String },
    /// Consulta el estado write-cache (`hdparm -W`) de un disco físico (solo lectura).
    #[command(alias = "write_cache_status")]
    WriteCacheStatus { device: String },
    /// Auto-instala NUT, detecta el UPS USB y configura apagado automático.
    #[command(alias = "ups_configure")]
    UpsConfigure {
        confirm: String,
        #[arg(default_value = "35")]
        min_battery_pct: u8,
    },
    /// Desactiva el monitoreo UPS local (nut).
    #[command(alias = "ups_disable")]
    UpsDisable { confirm: String },
}

/// Subcomandos de terminal (`nas helper terminal`).
#[derive(Debug, Subcommand)]
pub enum TerminalAction {
    /// Inicia la sesión tmux.
    Start {
        #[arg(default_value = "200")]
        cols: u16,
        #[arg(default_value = "50")]
        rows: u16,
    },
    /// Envía teclas o texto a la sesión.
    Keys {
        input: String,
        #[arg(long, default_value_t = false)]
        enter: bool,
    },
    /// Envía texto sin Enter (compatibilidad con wrapper legado).
    Raw { input: String },
    /// Envía texto con Enter (compatibilidad con wrapper legado).
    #[command(alias = "raw_enter")]
    RawEnter { input: String },
    /// Envía una tecla especial (Enter, Tab, C-c, etc.).
    Key { key_name: String },
    /// Captura la pantalla del terminal y directorio actual.
    Capture,
    /// Redimensiona la geometría del terminal.
    Resize {
        #[arg(default_value = "200")]
        cols: u16,
        #[arg(default_value = "50")]
        rows: u16,
    },
    /// Termina la sesión tmux.
    Kill,
    /// Comprueba si la sesión está activa.
    Exists,
}
