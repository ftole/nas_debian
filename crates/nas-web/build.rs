//! Script de compilación de `nas-web`: concatena una única vez el JS propio en `CORE_BUNDLE_JS`
//! y genera rangos de sub-slice para eliminar ~539 KiB duplicados en `.rodata`.

use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    let groups: &[(&str, &str, &[&str])] = &[
        (
            "LIB_API_JS",
            "Helpers compartidos (lib): API.",
            &["assets/js/lib/api.js"],
        ),
        (
            "LIB_MODAL_JS",
            "Helpers compartidos (lib): modales.",
            &["assets/js/lib/modal.js"],
        ),
        (
            "LIB_TOAST_JS",
            "Helpers compartidos (lib): toasts.",
            &["assets/js/lib/toast.js"],
        ),
        (
            "LIB_UTILS_JS",
            "Helpers compartidos (lib): utilidades.",
            &["assets/js/lib/utils.js"],
        ),
        (
            "MODULE_DASHBOARD_JS",
            "Módulos por dominio: dashboard.",
            &["assets/js/modules/dashboard.js"],
        ),
        (
            "MODULE_FILES_JS",
            "Módulos por dominio: files.",
            &[
                "assets/js/modules/files.js",
                "assets/js/modules/files/render.js",
                "assets/js/modules/files/actions.js",
                "assets/js/modules/files/trash.js",
                "assets/js/modules/files/preview.js",
                "assets/js/modules/files/viewers.js",
                "assets/js/modules/files/archive.js",
            ],
        ),
        (
            "MODULE_SHARES_JS",
            "Módulos por dominio: shares.",
            &["assets/js/modules/shares.js"],
        ),
        (
            "MODULE_BACKUPS_JS",
            "Módulos por dominio: backups.",
            &[
                "assets/js/modules/backups.js",
                "assets/js/modules/backups/actions.js",
            ],
        ),
        (
            "MODULE_USERS_JS",
            "Módulos por dominio: usuarios.",
            &[
                "assets/js/modules/users.js",
                "assets/js/modules/users/crud.js",
                "assets/js/modules/users/permissions.js",
            ],
        ),
        (
            "MODULE_STORAGE_JS",
            "Módulos por dominio: almacenamiento.",
            &[
                "assets/js/modules/storage.js",
                "assets/js/modules/storage/wizard.js",
                "assets/js/modules/storage/pools.js",
            ],
        ),
        (
            "MODULE_SERVICES_JS",
            "Módulos por dominio: services.",
            &["assets/js/modules/services.js"],
        ),
        (
            "MODULE_LOGS_JS",
            "Módulos por dominio: logs.",
            &["assets/js/modules/logs.js"],
        ),
        (
            "MODULE_TERMINAL_JS",
            "Módulos por dominio: terminal.",
            &["assets/js/modules/terminal.js"],
        ),
        (
            "MODULE_DOMAIN_JS",
            "Módulos por dominio: domain.",
            &["assets/js/modules/domain.js"],
        ),
        (
            "MODULE_SYSTEM_JS",
            "Módulos por dominio: system.",
            &[
                "assets/js/modules/system.js",
                "assets/js/modules/system/apps.js",
                "assets/js/modules/system/security_audit.js",
                "assets/js/modules/system/packages.js",
            ],
        ),
        (
            "MODULE_MISC_JS",
            "Módulos por dominio: misc.",
            &[
                "assets/js/modules/misc.js",
                "assets/js/modules/networking/firewall.js",
                "assets/js/modules/networking/tools.js",
            ],
        ),
        (
            "MODULE_NOTIFICATIONS_JS",
            "Módulos por dominio: notificaciones.",
            &["assets/js/modules/notifications.js"],
        ),
        (
            "APP_JS",
            "Comportamiento del panel (sin modificar).",
            &["assets/js/app.js"],
        ),
    ];

    let mut bundle: Vec<u8> = Vec::with_capacity(600 * 1024);
    let mut slices_src = String::from(
        "/// Paquete unificado de JS propio del panel en orden exacto de carga (copia única en `.rodata`).\n\
         pub const CORE_BUNDLE_JS: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/core_bundle.js\"));\n\n\
         const fn bundle_slice(start: usize, end: usize) -> &'static [u8] {\n\
             CORE_BUNDLE_JS.split_at(end).0.split_at(start).1\n\
         }\n\n",
    );

    let mut first_global = true;
    for (const_name, doc, files) in groups {
        let mut group_start = None;
        for rel in *files {
            let abs = manifest_dir.join(rel);
            println!("cargo:rerun-if-changed={}", abs.display());
            if !first_global {
                bundle.push(b'\n');
            }
            first_global = false;
            let file_start = bundle.len();
            if group_start.is_none() {
                group_start = Some(file_start);
            }
            let bytes = fs::read(&abs).unwrap_or_else(|e| panic!("leer {}: {e}", abs.display()));
            bundle.extend_from_slice(&bytes);
        }
        let start = group_start.unwrap_or(0);
        let end = bundle.len();
        slices_src.push_str(&format!(
            "/// {doc}\npub const {const_name}: &[u8] = bundle_slice({start}, {end});\n"
        ));
    }

    let mut out_bundle =
        fs::File::create(out_dir.join("core_bundle.js")).expect("create core_bundle.js");
    out_bundle.write_all(&bundle).expect("write core_bundle.js");
    fs::write(out_dir.join("assets_slices.rs"), slices_src).expect("write assets_slices.rs");
}
