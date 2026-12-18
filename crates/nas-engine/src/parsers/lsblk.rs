//! Parser de `lsblk -J -o ...` (inventario de dispositivos de bloque).

use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
struct RawLsblk {
    #[serde(default)]
    blockdevices: Vec<RawDevice>,
}

#[derive(Debug, Deserialize)]
struct RawDevice {
    #[serde(default)]
    name: String,
    #[serde(default)]
    size: Option<SizeValue>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    mountpoint: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    fstype: Option<String>,
    #[serde(default)]
    rota: Option<RotaValue>,
    #[serde(default)]
    uuid: Option<String>,
    #[serde(default)]
    tran: Option<String>,
    #[serde(rename = "disc-max", default)]
    disc_max: Option<SizeValue>,
    #[serde(default)]
    children: Vec<RawDevice>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum SizeValue {
    Text(String),
    Num(u64),
}

impl SizeValue {
    fn to_human_string(&self) -> String {
        match self {
            Self::Text(text) => text.trim().to_string(),
            Self::Num(bytes) => format_bytes(*bytes),
        }
    }

    fn to_bytes(&self) -> Option<u64> {
        match self {
            Self::Num(bytes) => Some(*bytes),
            Self::Text(text) => parse_human_bytes(text),
        }
    }
}

fn parse_human_bytes(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<u64>() {
        return Some(n);
    }
    let idx = s.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let (num_part, unit_part) = s.split_at(idx);
    let val: f64 = num_part.trim().parse().ok()?;
    let unit = unit_part.trim().to_ascii_uppercase();
    let mult: f64 = match unit.as_str() {
        "B" => 1.0,
        "K" | "KB" | "KIB" => 1024.0,
        "M" | "MB" | "MIB" => 1024.0 * 1024.0,
        "G" | "GB" | "GIB" => 1024.0 * 1024.0 * 1024.0,
        "T" | "TB" | "TIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "P" | "PB" | "PIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    Some((val * mult).round() as u64)
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * KIB;
    const GIB: f64 = 1024.0 * MIB;
    const TIB: f64 = 1024.0 * GIB;

    let b = bytes as f64;
    if b >= TIB {
        format!("{:.1}T", b / TIB)
    } else if b >= GIB {
        format!("{:.1}G", b / GIB)
    } else if b >= MIB {
        format!("{:.1}M", b / MIB)
    } else if b >= KIB {
        format!("{:.1}K", b / KIB)
    } else {
        format!("{bytes}B")
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RotaValue {
    Bool(bool),
    Num(u8),
    Text(String),
}

impl RotaValue {
    fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            Self::Num(value) => Some(*value != 0),
            Self::Text(value) => match value.trim().to_lowercase().as_str() {
                "1" | "true" | "yes" => Some(true),
                "0" | "false" | "no" => Some(false),
                _ => None,
            },
        }
    }
}

/// Dispositivo de bloque normalizado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlockDevice {
    /// Nombre del dispositivo (sin `/dev/`).
    pub name: String,
    /// Tamaño legible.
    pub size: String,
    /// Tipo (`disk`, `part`, `lvm`, `crypt`, ...).
    pub kind: String,
    /// Punto de montaje, si está montado.
    pub mountpoint: Option<String>,
    /// Modelo del hardware, si aplica.
    pub model: Option<String>,
    /// Sistema de archivos detectado.
    pub fstype: Option<String>,
    /// Indica si el dispositivo es mecánico (`Some(true)`) o flash (`Some(false)`).
    pub rotational: Option<bool>,
    /// UUID del sistema de archivos o partición, si aplica.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    /// Bus/transporte del dispositivo (`sata`, `nvme`, `usb`, `sas`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    /// Límite máximo de descarte (`DISC-MAX`) en bytes (`0` indica sin TRIM).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc_max_bytes: Option<u64>,
    /// Dispositivos hijos (particiones, volúmenes).
    pub children: Vec<BlockDevice>,
}

impl BlockDevice {
    /// Recorre el árbol y devuelve todos los dispositivos en orden.
    pub fn flatten(&self) -> Vec<&Self> {
        let mut out = vec![self];
        for child in &self.children {
            out.extend(child.flatten());
        }
        out
    }

    /// Ruta completa del dispositivo.
    pub fn device_path(&self) -> String {
        format!("/dev/{}", self.name)
    }
}

/// Convierte la salida de `lsblk -J` en dispositivos normalizados.
pub fn parse(raw: &str) -> Result<Vec<BlockDevice>, serde_json::Error> {
    let parsed: RawLsblk = serde_json::from_str(raw)?;
    Ok(parsed.blockdevices.into_iter().map(convert).collect())
}

fn convert(raw: RawDevice) -> BlockDevice {
    BlockDevice {
        name: raw.name,
        size: raw
            .size
            .map(|s| s.to_human_string())
            .unwrap_or_else(|| "N/D".to_string()),
        kind: raw.kind.unwrap_or_else(|| "desconocido".to_string()),
        mountpoint: raw.mountpoint.filter(|m| !m.is_empty()),
        model: raw
            .model
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty()),
        fstype: raw.fstype.filter(|f| !f.is_empty()),
        rotational: raw.rota.and_then(|r| r.as_bool()),
        uuid: raw
            .uuid
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty()),
        transport: raw
            .tran
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty()),
        disc_max_bytes: raw.disc_max.and_then(|d| d.to_bytes()),
        children: raw.children.into_iter().map(convert).collect(),
    }
}

/// Devuelve los discos físicos, excluyendo el disco del sistema operativo.
pub fn physical_disks<'a>(
    devices: &'a [BlockDevice],
    os_disk: Option<&str>,
) -> Vec<&'a BlockDevice> {
    devices
        .iter()
        .filter(|device| device.kind == "disk")
        .filter(|device| !device.name.starts_with("loop") && !device.name.starts_with("sr"))
        .filter(|device| os_disk.map_or(true, |os| !device.name.eq_ignore_ascii_case(os)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{parse, physical_disks};

    const LSBLK_JSON: &str = r#"{
      "blockdevices": [
        {"name":"sda","size":"1.8T","type":"disk","mountpoint":null,"model":"ST2000DM008-2FR102","rota":true,
         "children":[
           {"name":"sda1","size":"1.8T","type":"part","mountpoint":"/srv/nas","model":null,"rota":true,"children":[]}
         ]},
        {"name":"nvme0n1","size":"238.5G","type":"disk","mountpoint":null,"model":"Samsung SSD","rota":false,
         "children":[
           {"name":"nvme0n1p2","size":"237G","type":"part","mountpoint":"/","model":null,"rota":false,"children":[]}
         ]},
        {"name":"loop0","size":"64M","type":"loop","mountpoint":"/snap","model":null,"rota":false,"children":[]}
      ]
    }"#;

    #[test]
    fn parsea_arbol_de_dispositivos() {
        let devices = parse(LSBLK_JSON).expect("json válido");
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].name, "sda");
        assert_eq!(devices[0].rotational, Some(true));
        assert_eq!(devices[0].children.len(), 1);
        assert_eq!(
            devices[0].children[0].mountpoint.as_deref(),
            Some("/srv/nas")
        );
        assert_eq!(devices[1].rotational, Some(false));
    }

    #[test]
    fn excluye_loop_y_disco_del_so() {
        let devices = parse(LSBLK_JSON).expect("json válido");
        let disks = physical_disks(&devices, Some("nvme0n1"));
        assert_eq!(disks.len(), 1);
        assert_eq!(disks[0].name, "sda");
        assert_eq!(disks[0].device_path(), "/dev/sda");
    }

    #[test]
    fn tolera_rota_como_texto() {
        let json = r#"{"blockdevices":[{"name":"sdb","size":"2T","type":"disk","rota":"1","children":[]}]}"#;
        let devices = parse(json).expect("json válido");
        assert_eq!(devices[0].rotational, Some(true));
    }

    #[test]
    fn tolera_size_como_entero_en_bytes() {
        let json =
            r#"{"blockdevices":[{"name":"sda","size":250059350016,"type":"disk","children":[]}]}"#;
        let devices = parse(json).expect("json con bytes numéricos");
        assert_eq!(devices[0].size, "232.9G");
    }

    #[test]
    fn json_invalido_es_error() {
        assert!(parse("no-json").is_err());
    }

    #[test]
    fn parsea_uuid_opcional_para_agrupacion_btrfs() {
        let json = r#"{
          "blockdevices": [
            {"name":"sda","size":"2T","type":"disk","uuid":null,"children":[
              {"name":"sda1","size":"2T","type":"part","fstype":"btrfs","mountpoint":"/srv/nas","uuid":"07168427-c131-4b01-822d-8ebdcf220d4e","children":[]}
            ]},
            {"name":"sdb","size":"2T","type":"disk","uuid":null,"children":[
              {"name":"sdb1","size":"2T","type":"part","fstype":"btrfs","mountpoint":null,"uuid":"07168427-c131-4b01-822d-8ebdcf220d4e","children":[]}
            ]}
          ]
        }"#;
        let devices = parse(json).expect("json con uuid");
        assert_eq!(devices[0].uuid, None);
        assert_eq!(
            devices[0].children[0].uuid.as_deref(),
            Some("07168427-c131-4b01-822d-8ebdcf220d4e")
        );
        assert_eq!(
            devices[1].children[0].uuid.as_deref(),
            Some("07168427-c131-4b01-822d-8ebdcf220d4e")
        );
    }
}
