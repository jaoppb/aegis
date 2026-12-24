//! How the agent reports why it did not start.

use std::process::Command;

#[test]
fn a_startup_error_is_one_line_of_its_display_text() {
    let agent = Command::new(env!("CARGO_BIN_EXE_aegis-agent"))
        .env_clear()
        .output()
        .unwrap();
    let stderr = String::from_utf8(agent.stderr).unwrap();
    assert_eq!(agent.status.code(), Some(1), "{stderr}");
    let report = stderr.lines().last().unwrap();
    assert_eq!(report, "Error: AEGIS_LISTEN is not set", "{stderr}");
}

#[test]
fn a_handoff_error_is_one_line_of_its_display_text() {
    let agent = Command::new(env!("CARGO_BIN_EXE_aegis-agent"))
        .env_clear()
        .arg("handoff")
        .output()
        .unwrap();
    let stderr = String::from_utf8(agent.stderr).unwrap();
    assert_eq!(agent.status.code(), Some(1), "{stderr}");
    let report = stderr.lines().last().unwrap();
    assert_eq!(
        report, "Error: invalid arguments: --project is missing",
        "{stderr}"
    );
}
