//! The backup folder on a real directory.

use std::path::PathBuf;

use aegis_adapters::{FsVault, SystemCalendar};
use aegis_application::{Calendar, Vault};
use aegis_domain::{Archive, HostPath, Moment, VolumeName};

#[cfg(test)]
async fn folder(name: &str) -> (PathBuf, HostPath) {
    let path = std::env::temp_dir().join(format!("aegis-vault-{}-{name}", std::process::id()));
    tokio::fs::remove_dir_all(&path).await.ok();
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

#[cfg(test)]
async fn creates_the_folder() {
    let (path, host) = folder("create").await;
    let found = FsVault.archives(&host).await.unwrap();
    assert!(found.is_empty());
    let metadata = tokio::fs::metadata(&path).await.unwrap();
    let mode = std::os::unix::fs::PermissionsExt::mode(&metadata.permissions());
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn a_missing_folder_is_created_for_its_owner_only_and_holds_no_archive() {
    runtime().block_on(creates_the_folder());
}

#[cfg(test)]
async fn lists_archives() {
    let (path, host) = folder("list").await;
    tokio::fs::create_dir_all(&path).await.unwrap();
    tokio::fs::write(path.join("data-10.tar.age"), b"x")
        .await
        .unwrap();
    tokio::fs::write(path.join("notes.txt"), b"x")
        .await
        .unwrap();
    let found = FsVault.archives(&host).await.unwrap();
    let names: Vec<String> = found.iter().map(Archive::file_name).collect();
    assert_eq!(names, ["data-10.tar.age"]);
    assert!(path.join("notes.txt").exists());
}

#[test]
fn finished_archives_are_listed_and_everything_else_is_ignored() {
    runtime().block_on(lists_archives());
}

#[cfg(test)]
async fn clears_partials() {
    let (path, host) = folder("partial").await;
    tokio::fs::create_dir_all(&path).await.unwrap();
    let partial = path.join("data-10.tar.age.partial");
    tokio::fs::write(&partial, b"x").await.unwrap();
    FsVault.archives(&host).await.unwrap();
    assert!(!partial.exists());
}

#[test]
fn half_written_files_of_an_earlier_run_are_deleted() {
    runtime().block_on(clears_partials());
}

#[cfg(test)]
async fn publishes() {
    let (path, host) = folder("publish").await;
    tokio::fs::create_dir_all(&path).await.unwrap();
    let wanted = archive("data", 10);
    tokio::fs::write(path.join(wanted.partial_name()), b"x")
        .await
        .unwrap();
    FsVault.publish(&host, &wanted).await.unwrap();
    assert!(path.join(wanted.file_name()).exists());
    FsVault.discard(&host, &wanted).await.unwrap();
    assert!(!path.join(wanted.file_name()).exists());
}

#[test]
fn publishing_renames_the_partial_file_and_discarding_deletes_the_archive() {
    runtime().block_on(publishes());
}

#[cfg(test)]
async fn forgets_what_is_missing() {
    let (path, host) = folder("missing").await;
    tokio::fs::create_dir_all(&path).await.unwrap();
    let absent = archive("data", 99);
    FsVault.abandon(&host, &absent).await.unwrap();
    FsVault.discard(&host, &absent).await.unwrap();
}

#[test]
fn abandoning_or_discarding_a_missing_file_is_a_success() {
    runtime().block_on(forgets_what_is_missing());
}

#[test]
fn the_calendar_tells_a_recent_time() {
    assert!(SystemCalendar.now().seconds() > 1_700_000_000);
}
