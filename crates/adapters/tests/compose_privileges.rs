//! The devices, capabilities and `privileged` flag the compose parser reads from a service.

use aegis_adapters::compose;
use aegis_domain::{Capability, Device, Elevation};

#[cfg(test)]
fn rejection(text: &str) -> String {
    let error = compose::parse(text).err();
    error.map_or_default(|error| error.to_string())
}

#[test]
fn a_service_reads_its_devices_capabilities_and_privileged_flag() {
    let text = "services:\n  app:\n    devices: ['/dev/dri:/dev/dri']\n    cap_add: [cap_sys_nice, NET_ADMIN]\n    privileged: true\n";
    let summary = compose::parse(text).unwrap();
    let service = summary.services().iter().next().unwrap();
    let devices: Vec<&str> = service
        .requested()
        .devices()
        .iter()
        .map(Device::as_str)
        .collect();
    let capabilities: Vec<&str> = service
        .requested()
        .capabilities()
        .iter()
        .map(Capability::as_str)
        .collect();
    assert_eq!(devices, ["/dev/dri:/dev/dri"]);
    assert_eq!(capabilities, ["SYS_NICE", "NET_ADMIN"]);
    assert_eq!(service.elevation(), Elevation::Privileged);
}

#[test]
fn a_service_that_is_not_privileged_asks_for_nothing_by_default() {
    let summary = compose::parse("services:\n  app:\n    privileged: false\n").unwrap();
    let service = summary.services().iter().next().unwrap();
    assert!(service.requested().is_empty());
    assert_eq!(service.elevation(), Elevation::Plain);
}

#[test]
fn a_device_in_the_long_syntax_is_refused() {
    let long = "services:\n  app:\n    devices:\n      - {source: /dev/sda, target: /dev/sda}\n";
    assert!(rejection(long).contains("`services.app.devices[0]`"));
}

#[test]
fn a_device_that_is_not_an_absolute_path_is_refused() {
    let text = "services:\n  app:\n    devices: ['sda:sda']\n";
    assert!(rejection(text).contains("service `app`"));
}
