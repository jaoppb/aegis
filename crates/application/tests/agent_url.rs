//! The URL of an agent and the tailnet the agents of an install are named under.

use aegis_application::{AgentEndpoints, ControllerUrl};
use aegis_domain::ValueError;

#[test]
fn an_agent_url_must_be_https_unless_it_is_on_loopback() {
    let plain = AgentEndpoints::parse_list("h=http://h-aegis-agent:7480");
    assert_eq!(plain.unwrap_err(), ValueError::AgentNotHttps);
    assert!(AgentEndpoints::parse_list("h=http://127.0.0.1:7480").is_ok());
}

#[test]
fn the_tailnet_of_the_agents_is_read_from_the_controller_url() {
    let url = ControllerUrl::new("https://ctl.tail1234.ts.net:7480/").unwrap();
    assert_eq!(url.tailnet().unwrap(), "tail1234.ts.net");
    let others = [
        "https://c:7480",
        "https://ctl.example.com",
        "http://localhost:7480",
    ];
    let errors = others.map(|other| ControllerUrl::new(other).unwrap().tailnet().unwrap_err());
    assert!(errors.iter().all(|error| *error == ValueError::NoTailnet));
}
