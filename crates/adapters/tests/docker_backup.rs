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
    fn log(&self) -> String {
        std::fs::read_to_string(self.root.join("log")).unwrap_or_default()
    }

    fn volumes(&self) -> PathBuf {
        self.root.join("volumes")
    }
}

#[cfg(test)]
fn setup(name: &str) -> Setup {
    let root = std::env::temp_dir().join(format!("aegis-backup-{}-{name}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("volumes")).unwrap();
    let script = FAKE
        .replace("$LOG", &root.join("log").display().to_string())
        .replace("$VOLUMES", &root.join("volumes").display().to_string());
    let program = root.join("docker");
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    Setup { root, program }
}

#[cfg(test)]
fn backup(setup: &Setup) -> DockerBackup {
    DockerBackup::with_program(setup.program.display().to_string()).with_image("backup:1")
}

#[cfg(test)]
fn project() -> ProjectName {
    ProjectName::of(&StackName::new("vault").unwrap()).unwrap()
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

#[test]
fn a_stack_is_stopped_started_and_given_its_pre_command_through_compose() {
    let world = setup("compose");
    let docker = backup(&world);
    let argv = Argv::new(vec![
        ArgWord::new("sqlite3").unwrap(),
        ArgWord::new(".backup").unwrap(),
    ]);
    let pre = PreCommand::new(ServiceName::new("web").unwrap(), argv);
    runtime().block_on(async {
        docker.run_pre_command(&project(), &pre).await.unwrap();
        docker.stop(&project()).await.unwrap();
        docker.start(&project()).await.unwrap();
    });
    let log = world.log();
    assert!(
        log.contains("compose -p aegis-vault exec -T web sqlite3 .backup"),
        "{log}"
    );
    assert!(log.contains("compose -p aegis-vault stop"), "{log}");
    assert!(log.contains("compose -p aegis-vault start"), "{log}");
}

#[test]
fn the_copy_runs_in_a_container_without_a_network_that_mounts_the_volume_read_only() {
    let world = setup("run");
    std::fs::create_dir_all(world.volumes().join("aegis-vault_data")).unwrap();
    let folder = world.root.join("out");
    std::fs::create_dir_all(&folder).unwrap();
    let docker = backup(&world);
    let keys = ["age1aaaa", "age1bbbb"];
    let copied = runtime().block_on(docker.archive(&job(&folder, &keys)));
    let log = world.log();
    assert!(log.contains("volume inspect aegis-vault_data"), "{log}");
    assert!(
        log.contains("run --rm --network none --entrypoint sh"),
        "{log}"
    );
    assert!(log.contains("-v aegis-vault_data:/data:ro"), "{log}");
    assert!(
        log.contains(&format!("-v {}:/out backup:1", folder.display())),
        "{log}"
    );
    assert!(
        log.contains("-o /out/data-7.tar.age.partial -r age1aaaa -r age1bbbb"),
        "{log}"
    );
    assert!(copied.is_err(), "age refuses a made-up key: {copied:?}");
}

#[test]
fn a_volume_that_does_not_exist_is_an_error_and_nothing_is_created() {
    let world = setup("missing");
    let docker = backup(&world);
    let error = runtime()
        .block_on(docker.archive(&job(&world.root, &["age1aaaa"])))
        .unwrap_err();
    assert!(error.to_string().contains("does not exist"), "{error}");
    assert!(!world.log().contains("run --rm"));
}

#[test]
fn without_an_image_there_is_no_copy() {
    let world = setup("noimage");
    let docker = DockerBackup::with_program(world.program.display().to_string());
    let error = runtime()
        .block_on(docker.archive(&job(&world.root, &["age1aaaa"])))
        .unwrap_err();
    assert!(error.to_string().contains("AEGIS_BACKUP_IMAGE"), "{error}");
}

#[test]
fn a_failed_command_reports_its_exit_and_never_its_output() {
    let world = setup("secret");
    std::fs::create_dir_all(world.volumes().join("aegis-vault_data")).unwrap();
    let script = std::fs::read_to_string(&world.program).unwrap();
    let script = script.replace("[ -n \"$SECRET_OUTPUT\" ]", "[ -n \"hunter2\" ]");
    let script = script.replace("\"$SECRET_OUTPUT\"", "hunter2");
    std::fs::write(&world.program, script).unwrap();
    let docker = backup(&world);
    let error = runtime()
        .block_on(docker.archive(&job(&world.root, &["age1aaaa"])))
        .unwrap_err();
    assert!(error.to_string().contains("exited with"), "{error}");
    assert!(!error.to_string().contains("hunter2"), "{error}");
}

#[cfg(test)]
fn fill_volume(world: &Setup) {
    let volume = world.volumes().join("aegis-vault_data");
    std::fs::create_dir_all(volume.join("sub")).unwrap();
    std::fs::write(volume.join("db.sqlite3"), b"vault rows").unwrap();
    std::fs::write(volume.join("sub/attachment"), b"a file").unwrap();
}

/// The documented restore: decrypt with the offline key, extract into an empty directory.
#[cfg(test)]
fn restore(identity: &Path, sealed: &Path, into: &Path) -> bool {
    std::fs::create_dir_all(into).unwrap();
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
    extract
        .stdin
        .take()
        .unwrap()
        .write_all(&plain.stdout)
        .unwrap();
    extract.wait().unwrap().success()
}

#[cfg(test)]
fn publish_one(world: &Setup, folder: &Path, public: &str) -> PathBuf {
    let docker = backup(world);
    let archive = Archive::new(VolumeName::new("data").unwrap(), Moment::from_seconds(7));
    let place = HostPath::new(folder.display().to_string()).unwrap();
    runtime().block_on(async {
        docker.archive(&job(folder, &[public])).await.unwrap();
        FsVault.publish(&place, &archive).await.unwrap();
    });
    folder.join(archive.file_name())
}

#[test]
fn an_archive_decrypts_with_the_offline_key_and_restores_the_volume() {
    let world = setup("roundtrip");
    fill_volume(&world);
    let (identity, public) = keygen(&world.root);
    let folder = world.root.join("backups/vault");
    std::fs::create_dir_all(&folder).unwrap();
    let sealed = publish_one(&world, &folder, &public);
    let bytes = std::fs::read(&sealed).unwrap();
    assert!(!bytes.windows(10).any(|window| window == b"vault rows"));
    let restored = world.root.join("restored");
    assert!(restore(&identity, &sealed, &restored));
    assert_eq!(
        std::fs::read(restored.join("db.sqlite3")).unwrap(),
        b"vault rows"
    );
    assert_eq!(
        std::fs::read(restored.join("sub/attachment")).unwrap(),
        b"a file"
    );
}
