//! Assets originales del panel, servidos byte a byte desde el binario sin duplicación en `.rodata`.

include!(concat!(env!("OUT_DIR"), "/assets_slices.rs"));

/// Visor de hojas de cálculo.
pub const XLSX_JS: &[u8] = include_bytes!("../assets/js/vendor/xlsx.full.min.js");
/// Compresión en el navegador.
pub const JSZIP_JS: &[u8] = include_bytes!("../assets/js/vendor/jszip.min.js");
/// Vista previa de documentos Word.
pub const DOCX_JS: &[u8] = include_bytes!("../assets/js/vendor/docx-preview.min.js");
/// Motor unrar (glue JS de Emscripten) para el inspector de archivos comprimidos.
pub const UNRAR_JS: &[u8] = include_bytes!("../assets/js/vendor/unrar.js");
/// Binario WebAssembly del motor unrar.
pub const UNRAR_WASM: &[u8] = include_bytes!("../assets/js/vendor/unrar.wasm");
