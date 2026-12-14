//! The `[privileges.<service>]` tables of `aegis.toml`.

use aegis_adapters::policy;
use aegis_application::ParseError;
use aegis_domain::{Capability, Device, ServiceName};

#[cfg(test)]
fn declared(text: &str, service: &str) -> (Vec<String>, Vec<String>) {
    let parsed = policy::parse(text).unwrap();
    let service = ServiceName::new(service).unwrap();
    let grant = parsed.privileges().for_service(&service);
    let devices = grant.devices().iter().map(Device::to_string).collect();
    let capabilities = grant
        .capabilities()
        .iter()
        .map(Capability::to_string)
        .collect();
    (devices, capabilities)
}

#[test]
fn a_service_declares_its_devices_and_capabilities() {
    let text =
        "[privileges.plex]\ndevices = [\"/dev/dri:/dev/dri\"]\ncap_add = [\"cap_sys_nice\"]\n";
    let (devices, capabilities) = declared(text, "plex");
    assert_eq!(devices, ["/dev/dri:/dev/dri"]);
    assert_eq!(capabilities, ["SYS_NICE"]);
}

#[test]
fn a_service_without_a_table_declares_nothing() {
    let (devices, capabilities) = declared("[privileges.plex]\ndevices = [\"/dev/dri\"]\n", "web");
    assert!(devices.is_empty() && capabilities.is_empty());
}

#[test]
fn a_file_without_privileges_declares_nothing() {
    assert!(
        policy::parse("tags = [\"tag:a\"]\n")
            .unwrap()
            .privileges()
            .is_empty()
    );
}

#[test]
fn an_unknown_key_in_a_privileges_table_is_refused() {
    let error = policy::parse("[privileges.plex]\nprivileged = true\n").unwrap_err();
    assert!(error.to_string().contains("privileged"), "{error}");
}

#[test]
fn a_bad_device_is_blamed_on_its_line_and_key() {
    let error = policy::parse("[privileges.plex]\ndevices = [\"sda\"]\n").unwrap_err();
    let ParseError::InvalidValue { path, line, .. } = error else {
        panic!("{error}");
    };
    assert_eq!(path.to_string(), "privileges.plex.devices[0]");
    assert_eq!(line.map(|line| line.to_string()), Some("2".to_owned()));
}

#[test]
fn a_bad_capability_is_refused() {
    let error = policy::parse("[privileges.plex]\ncap_add = [\"NET ADMIN\"]\n").unwrap_err();
    assert!(error.to_string().contains("forbidden character"), "{error}");
}

#[test]
fn a_declaration_remembers_its_line() {
    let parsed =
        policy::parse("tags = [\"tag:a\"]\n\n[privileges.plex]\ncap_add = [\"SYS_NICE\"]\n")
            .unwrap();
    let declaration = parsed.privileges().iter().next().unwrap();
    assert!(declaration.place().line().is_some());
}
