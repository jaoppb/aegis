//! The state probe against a fake `docker` executable that exits as told.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use aegis_adapters::DockerStateProbe;
use aegis_application::{SidecarImages, StateLocation, StateProbe, StateVolume, TAILSCALE_IMAGE};
use aegis_domain::{ImagePins, ImageRef, ProjectName, StackName, VolumeName};

#[cfg(test)]
async fn fake(name: &str, exit_code: i32) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("aegis-{}-{name}", std::process::id()));
    tokio::fs::remove_dir_all(&root).await.ok();
    tokio::fs::create_dir_all(&root).await.unwrap();
    let log = root.join("log");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> {}\nexit {exit_code}\n",
        log.display()
    );
    let program = root.join("docker");
    tokio::fs::write(&program, script).await.unwrap();
    let executable = std::fs::Permissions::from_mode(0o755);
    tokio::fs::set_permissions(&program, executable)
        .await
        .unwrap();
    (program, log)
}

#[cfg(test)]
fn project() -> ProjectName {
    ProjectName::for_stack(&StackName::new("vaultwarden").unwrap()).unwrap()
}

#[cfg(test)]
fn volume() -> VolumeName {
    VolumeName::new("tailscale-state-vaultwarden").unwrap()
}

#[cfg(test)]
fn location() -> StateLocation {
    StateLocation::new(project(), volume())
}

#[test]
fn a_state_file_in_the_volume_means_the_node_has_joined() {
    runtime().block_on(async {
        let (program, log) = fake("populated", 0).await;
        let probe = DockerStateProbe::with_program(program.display().to_string());
        assert_eq!(probe.probe(&location()).await, Ok(StateVolume::Populated));
        let ran = tokio::fs::read_to_string(log).await.unwrap();
        assert!(
            ran.contains("-v aegis-vaultwarden_tailscale-state-vaultwarden:/var/lib/tailscale:ro"),
            "{ran}"
        );
        assert!(ran.contains(TAILSCALE_IMAGE), "{ran}");
        assert!(
            ran.contains("--network none")
                && ran.contains("-s /var/lib/tailscale/tailscaled.state")
        );
    });
}

#[test]
fn the_probe_runs_the_tailscale_image_the_sidecar_is_pinned_to() {
    runtime().block_on(async {
        let (program, log) = fake("pinned", 0).await;
        let probe = DockerStateProbe::with_program(program.display().to_string());
        let pinned = ImageRef::new("registry.local/tailscale:v9.9.9").unwrap();
        let images = SidecarImages::from_pins(ImagePins::none().with_tailscale(pinned));
        let location = location().with_images(images);
        assert_eq!(probe.probe(&location).await, Ok(StateVolume::Populated));
        let ran = tokio::fs::read_to_string(log).await.unwrap();
        assert!(ran.contains("registry.local/tailscale:v9.9.9"), "{ran}");
        assert!(!ran.contains(TAILSCALE_IMAGE), "{ran}");
    });
}

#[test]
fn no_state_file_means_the_node_has_never_joined() {
    runtime().block_on(async {
        let (program, _) = fake("empty", 1).await;
        let probe = DockerStateProbe::with_program(program.display().to_string());
        assert_eq!(probe.probe(&location()).await, Ok(StateVolume::Empty));
    });
}

#[test]
fn a_docker_failure_is_an_error_and_never_an_empty_volume() {
    runtime().block_on(async {
        let (program, _) = fake("broken", 125).await;
        let probe = DockerStateProbe::with_program(program.display().to_string());
        let error = probe.probe(&location()).await.unwrap_err();
        assert!(error.to_string().contains("125"), "{error}");
    });
}

#[test]
fn a_missing_docker_is_an_error() {
    runtime().block_on(async {
        let probe = DockerStateProbe::with_program("/nonexistent/aegis-docker");
        assert!(probe.probe(&location()).await.is_err());
    });
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}
