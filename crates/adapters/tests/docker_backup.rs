//! The backup adapter against a fake `docker` executable. The fake logs every call, answers
//! `volume inspect` from a directory of volumes and plays the copy container with the real `tar`
//! and `age`, so the archive it writes can be decrypted and restored.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use aegis_adapters::{DockerBackup, FsVault};
use aegis_application::{ArchiveJob, BackupDocker, Vault, VolumeSource};
use aegis_domain::{
    Archive, ArgWord, Argv, HostPath, Moment, PreCommand, ProjectName, Recipient, Recipients,
    ServiceName, StackName, VolumeName,
};

const FAKE: &str = r#"#!/bin/sh
echo "$*" >> "$LOG"
case "$1" in
  volume) [ -d "$VOLUMES/$3" ]; exit $? ;;
  compose) exit "${COMPOSE_EXIT:-0}" ;;
  run)
    shift 7
    volume=${1%%:*}; shift
    shift; outdir=${1%%:*}; shift
    shift 4
    out=$2; file=${out#/out/}; shift 2
    [ -n "$SECRET_OUTPUT" ] && { echo "$SECRET_OUTPUT" >&2; exit 3; }
    tar -C "$VOLUMES/$volume" -cf - . | age -o "$outdir/$file" "$@"
    ;;
esac
"#;

#[cfg(test)]
struct Setup {
    root: PathBuf,
    program: PathBuf,
}

#[cfg(test)]
impl Setup {
    async fn log(&self) -> String {
        tokio::fs::read_to_string(self.root.join("log"))
            .await
            .unwrap_or_default()
    }

    fn volumes(&self) -> PathBuf {
        self.root.join("volumes")
    }
}

#[cfg(test)]
async fn setup(name: &str) -> Setup {
    let root = std::env::temp_dir().join(format!("aegis-backup-{}-{name}", std::process::id()));
    tokio::fs::remove_dir_all(&root).await.ok();
    tokio::fs::create_dir_all(root.join("volumes"))
        .await
        .unwrap();
    let script = FAKE
        .replace("$LOG", &root.join("log").display().to_string())
        .replace("$VOLUMES", &root.join("volumes").display().to_string());
    let program = root.join("docker");
    tokio::fs::write(&program, script).await.unwrap();
    let executable = std::fs::Permissions::from_mode(0o755);
    tokio::fs::set_permissions(&program, executable)
        .await
        .unwrap();
    Setup { root, program }
}

#[cfg(test)]
fn backup(setup: &Setup) -> DockerBackup {
    DockerBackup::with_program(setup.program.display().to_string()).with_image("backup:1")
}

#[cfg(test)]
fn project() -> ProjectName {
    ProjectName::for_stack(&StackName::new("vault").unwrap()).unwrap()
}

#[cfg(test)]
fn job(folder: &Path, keys: &[&str]) -> ArchiveJob {
    let source = VolumeSource::new(project(), VolumeName::new("data").unwrap());
    let recipients = keys.iter().map(|key| Recipient::new(*key).unwrap());
    let archive = Archive::new(VolumeName::new("data").unwrap(), Moment::from_seconds(7));
    let output = format!("{}/{}", folder.display(), archive.partial_name());
    ArchiveJob::new(
        source,
        Recipients::new(recipients.collect()),
        HostPath::new(output).unwrap(),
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
fn keygen(root: &Path) -> (PathBuf, String) {
    let identity = root.join("identity.txt");
    let output = Command::new("age-keygen")
        .arg("-o")
        .arg(&identity)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let text = String::from_utf8(output.stderr).unwrap();
    let public = text.trim().rsplit(' ').next().unwrap().to_owned();
    (identity, public)
}

/// Whether the log mentions every one of `parts`.
#[cfg(test)]
fn mentions(log: &str, parts: &[&str]) -> bool {
    parts.iter().all(|part| log.contains(part))
}

#[cfg(test)]
async fn compose_commands() {
    let world = setup("compose").await;
    let docker = backup(&world);
    let argv = Argv::new(vec![
        ArgWord::new("sqlite3").unwrap(),
        ArgWord::new(".backup").unwrap(),
    ]);
    let pre = PreCommand::new(ServiceName::new("web").unwrap(), argv);
    docker.run_pre_command(&project(), &pre).await.unwrap();
    docker.stop(&project()).await.unwrap();
    docker.start(&project()).await.unwrap();
    let log = world.log().await;
    let calls = [
        "compose -p aegis-vault exec -T web sqlite3 .backup",
        "compose -p aegis-vault stop",
        "compose -p aegis-vault start",
    ];
    assert!(mentions(&log, &calls), "{log}");
}

#[test]
fn a_stack_is_stopped_started_and_given_its_pre_command_through_compose() {
    runtime().block_on(compose_commands());
}

#[cfg(test)]
async fn copy_container() {
    let world = setup("run").await;
    tokio::fs::create_dir_all(world.volumes().join("aegis-vault_data"))
        .await
        .unwrap();
    let folder = world.root.join("out");
    tokio::fs::create_dir_all(&folder).await.unwrap();
    let docker = backup(&world);
    let copied = docker
        .archive(&job(&folder, &["age1aaaa", "age1bbbb"]))
        .await;
    let log = world.log().await;
    let mount = format!("-v {}:/out backup:1", folder.display());
    let calls = [
        "volume inspect aegis-vault_data",
        "run --rm --network none --entrypoint sh",
        "-v aegis-vault_data:/data:ro",
        &mount,
        "-o /out/data-7.tar.age.partial -r age1aaaa -r age1bbbb",
    ];
    assert!(mentions(&log, &calls), "{log}");
    assert!(copied.is_err(), "age refuses a made-up key: {copied:?}");
}

#[test]
fn the_copy_runs_in_a_container_without_a_network_that_mounts_the_volume_read_only() {
    runtime().block_on(copy_container());
}

#[cfg(test)]
async fn missing_volume() {
    let world = setup("missing").await;
    let docker = backup(&world);
    let error = docker
        .archive(&job(&world.root, &["age1aaaa"]))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("does not exist"), "{error}");
    assert!(!world.log().await.contains("run --rm"));
}

#[test]
fn a_volume_that_does_not_exist_is_an_error_and_nothing_is_created() {
    runtime().block_on(missing_volume());
}

#[cfg(test)]
async fn no_image() {
    let world = setup("noimage").await;
    let docker = DockerBackup::with_program(world.program.display().to_string());
    let error = docker
        .archive(&job(&world.root, &["age1aaaa"]))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("AEGIS_BACKUP_IMAGE"), "{error}");
}

#[test]
fn without_an_image_there_is_no_copy() {
    runtime().block_on(no_image());
}

#[cfg(test)]
async fn noisy_failure() {
    let world = setup("secret").await;
    tokio::fs::create_dir_all(world.volumes().join("aegis-vault_data"))
        .await
        .unwrap();
    let script = tokio::fs::read_to_string(&world.program).await.unwrap();
    let script = script.replace("[ -n \"$SECRET_OUTPUT\" ]", "[ -n \"hunter2\" ]");
    let script = script.replace("\"$SECRET_OUTPUT\"", "hunter2");
    tokio::fs::write(&world.program, script).await.unwrap();
    let error = backup(&world)
        .archive(&job(&world.root, &["age1aaaa"]))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("exited with"), "{error}");
    assert!(!error.to_string().contains("hunter2"), "{error}");
}

#[test]
fn a_failed_command_reports_its_exit_and_never_its_output() {
    runtime().block_on(noisy_failure());
}

#[cfg(test)]
async fn fill_volume(world: &Setup) {
    let volume = world.volumes().join("aegis-vault_data");
    tokio::fs::create_dir_all(volume.join("sub")).await.unwrap();
    tokio::fs::write(volume.join("db.sqlite3"), b"vault rows")
        .await
        .unwrap();
    tokio::fs::write(volume.join("sub/attachment"), b"a file")
        .await
        .unwrap();
}

/// The documented restore: decrypt with the offline key, extract into an empty directory.
#[cfg(test)]
async fn restore(identity: &Path, sealed: &Path, into: &Path) -> bool {
    tokio::fs::create_dir_all(into).await.unwrap();
    let plain = Command::new("age")
        .args(["-d", "-i"])
        .arg(identity)
        .arg(sealed)
        .output()
        .unwrap();
    let mut extract = Command::new("tar")
        .arg("-C")
        .arg(into)
        .args(["-xf", "-"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = extract.stdin.take();
    stdin.unwrap().write_all(&plain.stdout).unwrap();
    extract.wait().unwrap().success()
}

#[cfg(test)]
async fn publish_one(world: &Setup, folder: &Path, public: &str) -> PathBuf {
    let archive = Archive::new(VolumeName::new("data").unwrap(), Moment::from_seconds(7));
    let place = HostPath::new(folder.display().to_string()).unwrap();
    backup(world)
        .archive(&job(folder, &[public]))
        .await
        .unwrap();
    FsVault.publish(&place, &archive).await.unwrap();
    folder.join(archive.file_name())
}

#[cfg(test)]
async fn read(path: PathBuf) -> Vec<u8> {
    tokio::fs::read(path).await.unwrap()
}

#[cfg(test)]
fn leaks(bytes: &[u8]) -> bool {
    bytes.windows(10).any(|window| window == b"vault rows")
}

/// Whether restoring `sealed` gives back the files `fill_volume` wrote.
#[cfg(test)]
async fn restores_the_files(identity: &Path, sealed: &Path, into: &Path) -> bool {
    let extracted = restore(identity, sealed, into).await;
    let rows = read(into.join("db.sqlite3")).await;
    let attached = read(into.join("sub/attachment")).await;
    extracted && rows == b"vault rows" && attached == b"a file"
}

/// A volume backed up to a sealed archive, and the key that opens it.
#[cfg(test)]
struct Archived {
    world: Setup,
    identity: PathBuf,
    sealed: PathBuf,
}

#[cfg(test)]
async fn archived(name: &str) -> Archived {
    let world = setup(name).await;
    fill_volume(&world).await;
    let (identity, public) = keygen(&world.root);
    let folder = world.root.join("backups/vault");
    tokio::fs::create_dir_all(&folder).await.unwrap();
    let sealed = publish_one(&world, &folder, &public).await;
    Archived {
        world,
        identity,
        sealed,
    }
}

#[cfg(test)]
async fn round_trip() {
    let done = archived("roundtrip").await;
    let restored = done.world.root.join("restored");
    assert!(restores_the_files(&done.identity, &done.sealed, &restored).await);
}

#[cfg(test)]
async fn sealed_archive() {
    let done = archived("sealed").await;
    assert!(!leaks(&read(done.sealed).await));
}

#[test]
fn an_archive_does_not_hold_the_volume_in_plain_text() {
    runtime().block_on(sealed_archive());
}

#[test]
fn an_archive_decrypts_with_the_offline_key_and_restores_the_volume() {
    runtime().block_on(round_trip());
}
