//! The URL of the controller: `https`, because the controller serves TLS only.

use aegis_application::ControllerUrl;
use aegis_domain::ValueError;

#[test]
fn http_is_accepted_for_a_loopback_controller_only() {
    let loopback = [
        "http://127.0.0.1:7480",
        "http://localhost",
        "http://[::1]:7480/",
    ];
    assert!(loopback.iter().all(|url| ControllerUrl::new(*url).is_ok()));
    let lookalike = [
        "http://127.0.0.1.evil.example",
        "http://localhost.evil.example:7480",
    ];
    assert!(
        lookalike
            .iter()
            .all(|url| ControllerUrl::new(*url).is_err())
    );
}

#[test]
fn a_plain_http_controller_url_names_the_https_it_needs() {
    let error = ControllerUrl::new("http://ctl.tailnet.ts.net:7480").unwrap_err();
    assert_eq!(error, ValueError::NotHttps);
    assert!(error.to_string().contains("https://"));
}
