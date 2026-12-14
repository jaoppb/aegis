//! How the compose parser reads what a service that a node's `via` names may and may not ask for.

use aegis_adapters::compose;
use aegis_domain::{Networking, Privileges};

#[test]
fn a_service_that_sets_network_mode_joins_another_namespace() {
    let text = "services:\n  nfs:\n    image: x\n    network_mode: host\n";
    let parsed = compose::parse(text).unwrap();
    assert_eq!(
        parsed.services().as_slice()[0].networking(),
        Networking::Mode
    );
}

#[test]
fn a_service_adding_more_than_net_admin_or_privileged_has_wide_privileges() {
    let narrow = "cap_add: [NET_ADMIN]";
    let wide = ["cap_add: [NET_ADMIN, SYS_ADMIN]", "privileged: true"];
    let privileges = |key: &str| {
        let text = format!("services:\n  vpn:\n    image: x\n    {key}\n");
        compose::parse(&text).unwrap().services().as_slice()[0].privileges()
    };
    assert_eq!(privileges(narrow), Privileges::Narrow);
    assert_eq!(privileges("privileged: false"), Privileges::Narrow);
    for key in wide {
        assert_eq!(privileges(key), Privileges::Wide, "{key}");
    }
}
