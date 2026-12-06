//! The `[backup]` table of `aegis.toml`: where the archives go, how often, to whom and how the
//! copy is made consistent.

use std::time::Duration;

use aegis_adapters::policy;
use aegis_application::ParseError;
use aegis_domain::{Stopping, VolumeName};

const FULL: &str = r#"
[backup]
volumes = ["data", "db"]

[backup.archive]
destination = "/srv/HD/backup"
recipients = ["age1hostkey0", "age1offline0"]

[backup.schedule]
every = "24h"
keep = 7

[backup.consistency]
stop = true

[backup.consistency.pre_command]
service = "vaultwarden"
command = ["sqlite3", "/data/db.sqlite3", ".backup /data/db.bak"]
"#;

fn rejected(text: &str) -> String {
    match policy::parse(text) {
        Err(ParseError::InvalidValue { path, reason, .. }) => format!("{path}: {reason}"),
        Err(other) => other.to_string(),
        Ok(_) => String::new(),
    }
}

#[test]
fn a_stack_without_a_backup_table_declares_no_backup() {
    assert!(policy::parse("").unwrap().backup().is_none());
}

#[test]
fn a_stack_declares_scheduled_backups_of_named_volumes() {
    let found = policy::parse(FULL).unwrap();
    let backup = found.backup().unwrap();
    assert_eq!(backup.destination().as_str(), "/srv/HD/backup");
    assert_eq!(backup.schedule().every().length(), Duration::from_hours(24));
    assert_eq!(backup.schedule().keep().count(), 7);
    assert_eq!(backup.recipients().len(), 2);
    let volumes: Vec<&str> = backup.volumes().iter().map(VolumeName::as_str).collect();
    assert_eq!(volumes, ["data", "db"]);
}

#[test]
fn consistency_is_a_pre_command_and_an_optional_stop() {
    let found = policy::parse(FULL).unwrap();
    let consistency = found.backup().unwrap().consistency();
    assert_eq!(consistency.stops(), Stopping::Briefly);
    let pre = consistency.pre_command().unwrap();
    assert_eq!(pre.service().as_str(), "vaultwarden");
    assert_eq!(pre.argv().len(), 3);
}

#[test]
fn without_stop_or_a_pre_command_the_copy_is_crash_consistent_only() {
    let text = "[backup]\nvolumes = [\"data\"]\n[backup.archive]\ndestination = \"/srv/b\"\n\
                recipients = [\"age1abc\"]\n[backup.schedule]\nevery = \"1h\"\nkeep = 1\n";
    let found = policy::parse(text).unwrap();
    let consistency = found.backup().unwrap().consistency();
    assert_eq!(consistency.stops(), Stopping::Never);
    assert!(consistency.pre_command().is_none());
}

#[test]
fn a_destination_must_be_an_absolute_path() {
    let text = FULL.replace("/srv/HD/backup", "backups");
    assert_eq!(
        rejected(&text),
        "backup.archive.destination: path must be absolute"
    );
}

#[test]
fn an_interval_that_is_not_a_count_and_a_unit_is_refused() {
    let text = FULL.replace("24h", "daily");
    assert!(rejected(&text).starts_with("backup.schedule.every: interval must be"));
}

#[test]
fn keeping_nothing_is_refused() {
    let text = FULL.replace("keep = 7", "keep = 0");
    assert_eq!(
        rejected(&text),
        "backup.schedule.keep: keep must be at least 1"
    );
}

#[test]
fn only_public_age_keys_are_recipients() {
    let text = FULL.replace("age1offline0", "AGE-SECRET-KEY-1ABC");
    assert!(rejected(&text).starts_with("backup.archive.recipients[1]:"));
}

#[test]
fn a_backup_needs_a_recipient_and_a_volume() {
    let no_keys = FULL.replace(r#"["age1hostkey0", "age1offline0"]"#, "[]");
    assert_eq!(
        rejected(&no_keys),
        "backup.archive.recipients: value is empty"
    );
    let no_volumes = FULL.replace(r#"["data", "db"]"#, "[]");
    assert_eq!(rejected(&no_volumes), "backup.volumes: value is empty");
}

#[test]
fn an_unknown_backup_key_is_refused() {
    let text = format!("{FULL}\n[backup.extra]\nx = 1\n");
    assert!(policy::parse(&text).is_err());
    let misspelt = FULL.replace("keep =", "kept =");
    assert!(policy::parse(&misspelt).is_err());
}

#[test]
fn an_unknown_key_in_a_backup_table_is_blamed_on_that_table() {
    let text = FULL.replace("keep = 7", "keep = 7\nforever = true");
    assert!(
        rejected(&text).starts_with("backup.schedule:"),
        "{}",
        rejected(&text)
    );
}

#[test]
fn a_backup_without_a_schedule_is_refused() {
    let text = FULL.replace("[backup.schedule]\nevery = \"24h\"\nkeep = 7\n", "");
    assert!(policy::parse(&text).is_err());
}
