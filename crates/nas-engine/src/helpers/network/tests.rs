use super::*;

#[test]
fn protege_interfaces_y_servicios_criticos() {
    assert!(validate_managed_interface("eno1").is_ok());
    assert!(validate_managed_interface("enp3s0").is_ok());
    assert!(validate_managed_interface("lo").is_err());
    assert!(validate_managed_interface("docker0").is_err());
    assert!(validate_managed_interface("veth123").is_err());
    assert!(validate_managed_interface("../eth0").is_err());

    let runner = Runner::new();
    assert!(control_discovery_service(&runner, "sshd", "restart").is_err());
    assert!(control_discovery_service(&runner, "smbd", "disable").is_err());
    assert!(control_discovery_service(&runner, "nginx", "restart").is_err());
}

#[test]
fn valida_dns_workgroup_cidr_y_gateway_en_subred() {
    assert_eq!(
        parse_dns_servers("10.16.0.23, 10.16.0.60").unwrap(),
        vec!["10.16.0.23", "10.16.0.60"]
    );
    assert!(parse_dns_servers("0.0.0.0").is_err());
    assert!(parse_dns_servers("1.1.1.1,2.2.2.2,3.3.3.3,4.4.4.4").is_err());

    assert!(validate_workgroup("TEAM-JOFRATO").is_ok());
    assert!(validate_workgroup("MAS_DE_QUINCE_CARACTERES").is_err());

    let (ip, prefix) = parse_ipv4_cidr("10.10.1.222/24").unwrap();
    assert!(validate_gateway_in_subnet(ip, prefix, "10.10.1.1").is_ok());
    assert!(validate_gateway_in_subnet(ip, prefix, "192.168.1.1").is_err());
    assert!(validate_gateway_in_subnet(ip, prefix, "10.10.1.222").is_err());
}

#[test]
fn reescribe_interfaces_conservando_lo_y_comentarios() {
    let orig = "\
source /etc/network/interfaces.d/*

# Loopback
auto lo
iface lo inet loopback

# Primaria
auto eno1
iface eno1 inet static
address 10.10.1.222/24
gateway 10.10.1.1
dns-nameservers 10.16.0.23 10.16.0.60
";
    let updated = rewrite_interfaces_stanza(
        orig,
        "eno1",
        "static",
        Some("10.10.1.225/24"),
        Some("10.10.1.1"),
        Some(1500),
        &[],
    )
    .unwrap();
    assert!(updated.contains("iface lo inet loopback"));
    assert!(updated.contains("address 10.10.1.225/24"));
    assert!(updated.contains("dns-nameservers 10.16.0.23 10.16.0.60"));
    assert!(updated.contains("mtu 1500"));
    assert!(!updated.contains("10.10.1.222/24"));

    let orig_with_comment = "\
auto eno1
iface eno1 inet static
# antiguo gateway
gateway 10.10.1.99
address 10.10.1.222/24
";
    let updated_comment =
        rewrite_interfaces_stanza(orig_with_comment, "eno1", "dhcp", None, None, None, &[])
            .unwrap();
    assert!(!updated_comment.contains("10.10.1.99"));
    assert!(!updated_comment.contains("10.10.1.222/24"));
    assert!(updated_comment.contains("iface eno1 inet dhcp"));

    let dns_updated = update_interfaces_dns(orig, &["1.1.1.1".into()]).unwrap();
    assert!(dns_updated.contains("dns-nameservers 1.1.1.1"));
    assert!(!dns_updated.contains("10.16.0.23"));
}

#[test]
fn parsea_reglas_ufw_y_protege_puertos_criticos() {
    let ufw_out = "\
Status: active

To                         Action      From
--                         ------      ----
22/tcp                     ALLOW       Anywhere                   # Acceso SSH
445/tcp                    ALLOW       10.10.1.0/24               # Samba LAN
8088/tcp                   ALLOW       Anywhere                   # Agente monitoreo
";
    let (active, rules) = parse_ufw_status_output(ufw_out);
    assert!(active);
    assert_eq!(rules.len(), 3);
    assert!(rules[0].protected);
    assert!(rules[1].protected);
    assert!(!rules[2].protected);
    assert_eq!(rules[2].comment, "Agente monitoreo");

    assert!(validate_firewall_comment("Agente de respaldo NAS").is_ok());
    assert!(validate_firewall_comment("a").is_err());
    assert!(validate_firewall_comment("test; rm -rf /").is_err());
    assert!(validate_firewall_comment("test 'quote'").is_err());

    let runner = Runner::new();
    assert!(remove_firewall_port(&runner, 22, "tcp").is_err());
    assert!(remove_firewall_port(&runner, 443, "tcp").is_err());
    assert!(remove_firewall_port(&runner, 445, "tcp").is_err());
}
