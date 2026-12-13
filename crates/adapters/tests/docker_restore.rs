//! The restore side of the Docker adapter against a fake `docker` executable. The fake keeps the
//! volumes as directories, plays every throw-away container by running its script with the real
//! `sh`, `tar`, `cp` and `find` on those directories, and answers `compose ps` and `inspect` from
//! files the test writes.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use aegis_adapters::DockerBackup;
use aegis_application::{Content, Patience, RestoreDocker, VolumeSource};
use aegis_domain::{HostPath, ProjectName, StackName, VolumeName};

#[cfg(test)]
const FAKE: &str = r#"#!/bin/sh
echo "$*" >> "$ROOT/log"
case "$1" in
  volume)
    case "$2" in
      inspect) [ -d "$ROOT/volumes/$3" ]; exit $? ;;
      create) mkdir -p "$ROOT/volumes/$3"; exit 0 ;;
      rm) [ -d "$ROOT/volumes/$3" ] && rm -rf "$ROOT/volumes/$3"; exit $? ;;
    esac ;;
  compose)
    case "$4" in
      ps) cat "$ROOT/ids" 2>/dev/null; exit 0 ;;
      *) exit 0 ;;
    esac ;;
  inspect) cat "$ROOT/state-$4"; exit 0 ;;
  run)
    shift 6
    exprs=""
    while [ "$1" = "-v" ]; do
      spec=$2; src=${spec%%:*}; rest=${spec#*:}; dst=${rest%%:*}
      case "$src" in
        /*) host=$src ;;
        *) host="$ROOT/volumes/$src"; mkdir -p "$host" ;;
      esac
      exprs="$exprs -e s#$dst#$host#g"
      shift 2
    done
    shift
    script=$2; shift 3
    if [ -f "$ROOT/fail-on" ]; then
      case "$script" in *"$(cat "$ROOT/fail-on")"*) echo "SECRET-DATA" >&2; exit 3 ;; esac
    fi
    exec sh -c "$(printf '%s' "$script" | sed $exprs)" sh "$@"
    ;;
esac
"#;

#[cfg(test)]
struct Setup {
    root: PathBuf,
    program: PathBuf,
}

#[cfg(test)]
async fn setup(name: &str) -> Setup {
    let root = std::env::temp_dir().join(format!("aegis-restore-{}-{name}", std::process::id()));
    tokio::fs::remove_dir_all(&root).await.ok();
    tokio::fs::create_dir_all(root.join("volumes"))
        .await
        .unwrap();
    tokio::fs::create_dir_all(root.join("spool")).await.unwrap();
    let script = FAKE.replace("$ROOT", &root.display().to_string());
    let program = root.join("docker");
    tokio::fs::write(&program, script).await.unwrap();
    let executable = std::fs::Permissions::from_mode(0o755);
    tokio::fs::set_permissions(&program, executable)
        .await
        .unwrap();
    Setup { root, program }
}

#[cfg(test)]
impl Setup {
    fn docker(&self) -> DockerBackup {
        DockerBackup::with_program(self.program.display().to_string()).with_image("backup:1")
    }

    fn volume(&self, name: &str) -> PathBuf {
        self.root.join("volumes").join(name)
    }

    /// Put the file of `line`, written `name=text`, in the volume.
    fn put(&self, volume: &str, line: &str) {
        let (file, text) = line.split_once('=').unwrap();
        let folder = self.volume(volume);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(file), text).unwrap();
    }

    fn read(&self, volume: &str, file: &str) -> Option<String> {
        std::fs::read_to_string(self.volume(volume).join(file)).ok()
    }

    /// A tar archive with one file in the spool folder.
    fn spool(&self, file: &str, text: &str) -> HostPath {
        let content = self.root.join("content");
        std::fs::create_dir_all(&content).unwrap();
        std::fs::write(content.join(file), text).unwrap();
        let path = self.root.join("spool/restore.tar");
        let made = Command::new("tar")
            .arg("-C")
            .arg(&content)
            .arg("-cf")
            .arg(&path)
            .arg(".")
            .status()
            .unwrap();
        assert!(made.success());
        std::fs::remove_dir_all(&content).unwrap();
        HostPath::new(path.display().to_string()).unwrap()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.root.join("log")).unwrap_or_default()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.root.join(name), text).unwrap();
    }
}

#[cfg(test)]
fn source() -> VolumeSource {
    let project = ProjectName::for_stack(&StackName::new("vault").unwrap()).unwrap();
    VolumeSource::new(project, VolumeName::new("data").unwrap())
}

#[cfg(test)]
fn project() -> ProjectName {
    ProjectName::for_stack(&StackName::new("vault").unwrap()).unwrap()
}

#[cfg(test)]
const LIVE: &str = "aegis-vault_data";
#[cfg(test)]
const SAFETY: &str = "aegis-vault_data-pre-restore";

#[cfg(test)]
const fn patience(seconds: u64) -> Patience {
    Patience::new(Duration::from_secs(seconds))
}

#[cfg(test)]
async fn body_of_a_volume_that_does_not_exist_is_an_error_not_an_empty_volume() {
    let world = setup("missing").await;
    let looked = world.docker().content(&source()).await;
    let reason = looked.unwrap_err().to_string();
    assert!(reason.contains("does not exist"), "{reason}");
}

#[cfg(test)]
async fn body_of_an_empty_volume_is_empty_and_one_with_a_file_is_occupied() {
    let world = setup("content").await;
    std::fs::create_dir_all(world.volume(LIVE)).unwrap();
    let docker = world.docker();
    assert_eq!(docker.content(&source()).await.unwrap(), Content::Empty);
    world.put(LIVE, "db=rows");
    assert_eq!(docker.content(&source()).await.unwrap(), Content::Occupied);
}

#[cfg(test)]
async fn body_of_a_hidden_file_makes_a_volume_occupied() {
    let world = setup("hidden").await;
    world.put(LIVE, ".secret=x");
    let found = world.docker().content(&source()).await;
    assert_eq!(found.unwrap(), Content::Occupied);
}

#[cfg(test)]
async fn body_of_filling_a_volume_replaces_what_it_held_with_the_archive_and_nothing_else() {
    let world = setup("fill").await;
    world.put(LIVE, "old=old data");
    let spool = world.spool("new", "new data");
    world.docker().fill(&source(), &spool).await.unwrap();
    assert_eq!(world.read(LIVE, "new").as_deref(), Some("new data"));
    assert_eq!(world.read(LIVE, "old"), None);
}

#[cfg(test)]
async fn body_of_the_old_data_is_kept_aside_and_put_back_after_a_fill() {
    let world = setup("round").await;
    world.put(LIVE, "old=old data");
    let docker = world.docker();
    docker.keep_copy(&source()).await.unwrap();
    assert_eq!(world.read(SAFETY, "old").as_deref(), Some("old data"));
    filled_and_put_back(&world, &docker).await;
    assert_old_data_is_back(&world);
    docker.drop_copy(&source()).await.unwrap();
    assert!(!world.volume(SAFETY).exists());
}

#[cfg(test)]
fn assert_old_data_is_back(world: &Setup) {
    assert_eq!(world.read(LIVE, "old").as_deref(), Some("old data"));
    assert_eq!(world.read(LIVE, "new"), None);
}

#[cfg(test)]
async fn filled_and_put_back(world: &Setup, docker: &DockerBackup) {
    let spool = world.spool("new", "new data");
    docker.fill(&source(), &spool).await.unwrap();
    docker.put_back(&source()).await.unwrap();
}

#[cfg(test)]
async fn body_of_a_failed_safety_copy_does_not_leave_a_half_filled_safety_volume() {
    let world = setup("aside").await;
    world.put(LIVE, "old=x");
    world.write("fail-on", "cp -a /aegis-from");
    let docker = world.docker();
    assert!(docker.keep_copy(&source()).await.is_err());
    assert!(!docker.holds_safety_copy(&source()).await.unwrap());
}

#[cfg(test)]
async fn body_of_a_safety_volume_is_noticed() {
    let world = setup("safety").await;
    let docker = world.docker();
    assert!(!docker.holds_safety_copy(&source()).await.unwrap());
    std::fs::create_dir_all(world.volume(SAFETY)).unwrap();
    assert!(docker.holds_safety_copy(&source()).await.unwrap());
}

#[cfg(test)]
async fn body_of_a_readable_tar_archive_verifies_and_anything_else_does_not() {
    let world = setup("verify").await;
    let docker = world.docker();
    let good = world.spool("file", "text");
    docker.verify(&good).await.unwrap();
    std::fs::write(
        world.root.join("spool/restore.tar"),
        "not a tar archive at all",
    )
    .unwrap();
    assert!(docker.verify(&good).await.is_err());
}

#[cfg(test)]
async fn body_of_a_stack_is_healthy_when_every_container_runs_and_the_checked_ones_are_healthy() {
    let world = setup("healthy").await;
    world.write("ids", "one\ntwo\nthree\n");
    world.write("state-one", "running 0 \n");
    world.write("state-two", "running 0 healthy\n");
    world.write("state-three", "exited 0 \n");
    let docker = world.docker();
    docker.wait_healthy(&project(), patience(5)).await.unwrap();
}

#[cfg(test)]
async fn body_of_an_unhealthy_or_stopped_container_fails_the_wait_at_once() {
    let world = setup("unhealthy").await;
    world.write("ids", "one\n");
    world.write("state-one", "running 0 unhealthy\n");
    let docker = world.docker();
    assert!(docker.wait_healthy(&project(), patience(5)).await.is_err());
    world.write("state-one", "exited 1 \n");
    assert!(docker.wait_healthy(&project(), patience(5)).await.is_err());
}

#[cfg(test)]
async fn body_of_a_container_that_is_still_starting_when_the_wait_ends_fails_it() {
    let world = setup("starting").await;
    world.write("ids", "one\n");
    world.write("state-one", "running 0 starting\n");
    let waited = world.docker().wait_healthy(&project(), patience(1)).await;
    let reason = waited.unwrap_err().to_string();
    assert!(reason.contains("still not healthy"), "{reason}");
}

#[cfg(test)]
async fn body_of_a_stack_without_containers_is_not_healthy() {
    let world = setup("none").await;
    let waited = world.docker().wait_healthy(&project(), patience(5)).await;
    assert!(waited.unwrap_err().to_string().contains("no containers"));
}

#[cfg(test)]
async fn body_of_nothing_runs_without_a_backup_image_and_the_output_of_a_command_is_never_reported()
{
    let world = setup("image").await;
    let bare = DockerBackup::with_program(world.program.display().to_string());
    let reason = bare.verify(&world.spool("f", "t")).await.unwrap_err();
    assert!(reason.to_string().contains("AEGIS_BACKUP_IMAGE"));
    world.put(LIVE, "old=x");
    world.write("fail-on", "tar -C");
    let spool = world.spool("f", "t");
    let failed = world.docker().fill(&source(), &spool).await.unwrap_err();
    assert!(!failed.to_string().contains("SECRET-DATA"), "{failed}");
    assert!(!world.log().contains("SECRET-DATA"));
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn a_volume_that_does_not_exist_is_an_error_not_an_empty_volume() {
    runtime().block_on(body_of_a_volume_that_does_not_exist_is_an_error_not_an_empty_volume());
}

#[test]
fn an_empty_volume_is_empty_and_one_with_a_file_is_occupied() {
    runtime().block_on(body_of_an_empty_volume_is_empty_and_one_with_a_file_is_occupied());
}

#[test]
fn a_hidden_file_makes_a_volume_occupied() {
    runtime().block_on(body_of_a_hidden_file_makes_a_volume_occupied());
}

#[test]
fn filling_a_volume_replaces_what_it_held_with_the_archive_and_nothing_else() {
    runtime().block_on(
        body_of_filling_a_volume_replaces_what_it_held_with_the_archive_and_nothing_else(),
    );
}

#[test]
fn the_old_data_is_kept_aside_and_put_back_after_a_fill() {
    runtime().block_on(body_of_the_old_data_is_kept_aside_and_put_back_after_a_fill());
}

#[test]
fn a_failed_safety_copy_does_not_leave_a_half_filled_safety_volume() {
    runtime().block_on(body_of_a_failed_safety_copy_does_not_leave_a_half_filled_safety_volume());
}

#[test]
fn a_safety_volume_is_noticed() {
    runtime().block_on(body_of_a_safety_volume_is_noticed());
}

#[test]
fn a_readable_tar_archive_verifies_and_anything_else_does_not() {
    runtime().block_on(body_of_a_readable_tar_archive_verifies_and_anything_else_does_not());
}

#[test]
fn a_stack_is_healthy_when_every_container_runs_and_the_checked_ones_are_healthy() {
    runtime().block_on(
        body_of_a_stack_is_healthy_when_every_container_runs_and_the_checked_ones_are_healthy(),
    );
}

#[test]
fn an_unhealthy_or_stopped_container_fails_the_wait_at_once() {
    runtime().block_on(body_of_an_unhealthy_or_stopped_container_fails_the_wait_at_once());
}

#[test]
fn a_container_that_is_still_starting_when_the_wait_ends_fails_it() {
    runtime().block_on(body_of_a_container_that_is_still_starting_when_the_wait_ends_fails_it());
}

#[test]
fn a_stack_without_containers_is_not_healthy() {
    runtime().block_on(body_of_a_stack_without_containers_is_not_healthy());
}

#[test]
fn nothing_runs_without_a_backup_image_and_the_output_of_a_command_is_never_reported() {
    runtime().block_on(
        body_of_nothing_runs_without_a_backup_image_and_the_output_of_a_command_is_never_reported(),
    );
}
