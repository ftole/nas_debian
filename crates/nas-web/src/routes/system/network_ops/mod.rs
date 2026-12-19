//! Operaciones de red, cortafuegos UFW y diagnóstico activo en `/api/system/network*`.

mod firewall;
mod interfaces;
mod probe;

pub use firewall::{network_firewall_allow, network_firewall_delete, network_firewall_list};
pub use interfaces::{
    network_apply_interface, network_confirm_interface, network_control_service,
    network_rollback_interface, network_set_dns, network_set_workgroup,
};
pub use probe::{network_dns_check, network_probe};
