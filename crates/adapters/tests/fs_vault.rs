//! The backup folder on a real directory.

use std::path::PathBuf;

use aegis_adapters::{FsVault, SystemCalendar};
use aegis_application::{Calendar, Vault};
use aegis_domain::{Archive, HostPath, Moment, VolumeName};

#[cfg(test)]
fn folder(name: &str) -> (PathBuf, HostPath) {
    let path = std::env::temp_dir().join(format!("aegis-vault-{}-{name}", std::process::id()));
    std::fs::remove_dir_all(&path).ok();
    let host = HostPath::new(path.display().to_string()).unwrap();
    (path, host)
}

#[cfg(test)]
fn archive(volume: &str, seconds: u64) -> Archive {
    Archive::new(
        VolumeName::new(volume).unwrap(),
        Moment::from_seconds(seconds),
    )
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn a_missing_folder_is_created_for_its_owner_only_and_holds_no_archive() {
    let (path, host) = folder("create");
    let found = runtime().block_on(FsVault.archives(&host)).unwrap();
    assert!(found.is_empty());
    let mode =
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn finished_archives_are_listed_and_everything_else_is_ignored() {
    let (path, host) = folder("list");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("data-10.tar.age"), b"x").unwrap();
    std::fs::write(path.join("notes.txt"), b"x").unwrap();
    let found = runtime().block_on(FsVault.archives(&host)).unwrap();
    let names: Vec<String> = found.iter().map(Archive::file_name).collect();
    assert_eq!(names, ["data-10.tar.age"]);
    assert!(path.join("notes.txt").exists());
}

#[test]
fn half_written_files_of_an_earlier_run_are_deleted() {
    let (path, host) = folder("partial");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("data-10.tar.age.partial"), b"x").unwrap();
    runtime().block_on(FsVault.archives(&host)).unwrap();
    assert!(!path.join("data-10.tar.age.partial").exists());
}

#[test]
fn publishing_renames_the_partial_file_and_abandoning_or_discarding_a_missing_file_is_fine() {
    let (path, host) = folder("publish");
    std::fs::create_dir_all(&path).unwrap();
    let wanted = archive("data", 10);
    std::fs::write(path.join(wanted.partial_name()), b"x").unwrap();
    runtime().block_on(async {
        FsVault.publish(&host, &wanted).await.unwrap();
        FsVault.abandon(&host, &wanted).await.unwrap();
        FsVault.discard(&host, &archive("data", 99)).await.unwrap();
    });
    assert!(path.join(wanted.file_name()).exists());
    runtime().block_on(FsVault.discard(&host, &wanted)).unwrap();
    assert!(!path.join(wanted.file_name()).exists());
}

#[test]
fn the_calendar_tells_a_recent_time() {
    assert!(SystemCalendar.now().seconds() > 1_700_000_000);
}
