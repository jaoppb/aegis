//! How the controller reports why it did not start.

use std::process::Command;

#[test]
fn a_startup_error_is_one_line_of_its_display_text() {
    let controller = Command::new(env!("CARGO_BIN_EXE_aegis-controller"))
        .env_clear()
        .env("AEGIS_LOG_FORMAT", "xml")
        .output()
        .unwrap();
    let stderr = String::from_utf8(controller.stderr).unwrap();
    assert_eq!(controller.status.code(), Some(1), "{stderr}");
    assert_eq!(
        stderr,
        "Error: AEGIS_LOG_FORMAT must be `human` or `json`, not \"xml\"\n"
    );
}
