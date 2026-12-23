//! The state probe against a fake Engine API that ends its throw-away container as told, and the
//! life of such a container: pulled when its image is missing, removed however it ends.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aegis_adapters::DockerStateProbe;
use aegis_application::{
    Clock, Elapsed, SidecarImages, StateLocation, StateProbe, StateVolume, TAILSCALE_IMAGE,
};
use aegis_domain::{ImagePins, ImageRef, ProjectName, StackName, VolumeName};
use serde_json::json;

pub mod fake_engine;
pub mod temp_root;
use fake_engine::{FakeEngine, Received, Reply, throwaway_reply};

/// A daemon whose throw-away container ends with `code`.
#[cfg(test)]
fn fake(name: &str, code: i64) -> FakeEngine {
    FakeEngine::start(&format!("st-{name}"), move |call| {
        throwaway_reply(call, code, "boom").unwrap()
    })
}

/// A daemon that knows the image only after it was pulled.
#[cfg(test)]
fn without_image(name: &str) -> FakeEngine {
    FakeEngine::start(&format!("st-{name}"), pulling(Arc::default()))
}

#[cfg(test)]
fn pulling(pulled: Arc<AtomicBool>) -> impl Fn(&Received) -> Reply + Send + Sync + 'static {
    move |call| lacking(call, &pulled)
}

#[cfg(test)]
fn lacking(call: &Received, pulled: &AtomicBool) -> Reply {
    if call.path == "/images/create" {
        pulled.store(true, Ordering::SeqCst);
        return Reply::found(json!({ "status": "Downloaded" }));
    }
    if call.path == "/containers/create" && !pulled.load(Ordering::SeqCst) {
        return Reply::status(404, "No such image");
    }
    throwaway_reply(call, 0, "").unwrap()
}

/// A clock whose limit for the whole run has passed.
struct Impatient;

impl Clock for Impatient {
    async fn timeout<Work>(&self, limit: Duration, work: Work) -> Result<Work::Output, Elapsed>
    where
        Work: std::future::Future + Send,
        Work::Output: Send,
    {
        let short = limit.min(Duration::from_millis(500));
        tokio::time::timeout(short, work).await.map_err(|_| Elapsed)
    }
}

/// A container whose wait is never answered.
#[cfg(test)]
fn never_waits(call: &Received) -> Reply {
    if call.path.ends_with("/wait") {
        return Reply::Silence;
    }
    throwaway_reply(call, 0, "").unwrap()
}

#[cfg(test)]
fn removed(daemon: &FakeEngine) -> bool {
    daemon
        .received()
        .iter()
        .any(|call| call.method == "DELETE" && call.path == "/containers/tmp1")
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
        let daemon = fake("populated", 0);
        let probe = DockerStateProbe::with_socket(daemon.socket());
        assert_eq!(probe.probe(&location()).await, Ok(StateVolume::Populated));
        let ran = daemon.log();
        assert!(
            ran.contains("aegis-vaultwarden_tailscale-state-vaultwarden:/var/lib/tailscale:ro"),
            "{ran}"
        );
        assert!(ran.contains(TAILSCALE_IMAGE), "{ran}");
        assert!(ran.contains("\"NetworkMode\":\"none\""), "{ran}");
        assert!(
            ran.contains("\"-s\",\"/var/lib/tailscale/tailscaled.state\""),
            "{ran}"
        );
        assert!(removed(&daemon));
    });
}

#[test]
fn the_probe_runs_the_tailscale_image_the_sidecar_is_pinned_to() {
    runtime().block_on(async {
        let daemon = fake("pinned", 0);
        let probe = DockerStateProbe::with_socket(daemon.socket());
        let pinned = ImageRef::new("registry.local/tailscale:v9.9.9").unwrap();
        let images = SidecarImages::from_pins(ImagePins::none().with_tailscale(pinned));
        let location = location().with_images(images);
        assert_eq!(probe.probe(&location).await, Ok(StateVolume::Populated));
        let ran = daemon.log();
        assert!(ran.contains("registry.local/tailscale:v9.9.9"), "{ran}");
        assert!(!ran.contains(TAILSCALE_IMAGE), "{ran}");
    });
}

#[test]
fn no_state_file_means_the_node_has_never_joined() {
    runtime().block_on(async {
        let daemon = fake("empty", 1);
        let probe = DockerStateProbe::with_socket(daemon.socket());
        assert_eq!(probe.probe(&location()).await, Ok(StateVolume::Empty));
    });
}

#[test]
fn a_docker_failure_is_an_error_and_never_an_empty_volume() {
    runtime().block_on(async {
        let daemon = fake("broken", 125);
        let probe = DockerStateProbe::with_socket(daemon.socket());
        let error = probe.probe(&location()).await.unwrap_err();
        assert!(error.to_string().contains("125"), "{error}");
        assert!(removed(&daemon));
    });
}

#[test]
fn a_missing_docker_is_an_error() {
    runtime().block_on(async {
        let probe = DockerStateProbe::with_socket("/nonexistent/docker.sock");
        assert!(probe.probe(&location()).await.is_err());
    });
}

#[test]
fn a_throwaway_container_whose_image_is_missing_is_pulled_then_created() {
    runtime().block_on(async {
        let daemon = without_image("pull");
        let probe = DockerStateProbe::with_socket(daemon.socket());
        assert_eq!(probe.probe(&location()).await, Ok(StateVolume::Populated));
        let paths: Vec<String> = daemon
            .received()
            .into_iter()
            .map(|call| call.path)
            .collect();
        let wanted = ["/containers/create", "/images/create", "/containers/create"];
        assert_eq!(&paths[..3], &wanted);
    });
}

#[test]
fn a_throwaway_container_is_removed_when_the_call_times_out() {
    runtime().block_on(async {
        let daemon = FakeEngine::start("st-slow", never_waits);
        let probe = DockerStateProbe::with_socket(daemon.socket()).with_clock(Impatient);
        let error = probe.probe(&location()).await.unwrap_err();
        assert!(error.to_string().contains("did not answer"), "{error}");
        assert!(removed(&daemon));
    });
}

#[test]
fn a_daemon_that_never_answers_becomes_a_reason_once_the_limit_passes() {
    runtime().block_on(async {
        let daemon = FakeEngine::start("st-mute", |_| Reply::Silence);
        let probe = DockerStateProbe::with_socket(daemon.socket()).with_clock(Impatient);
        let error = probe.probe(&location()).await.unwrap_err();
        assert!(error.to_string().contains("did not answer"), "{error}");
    });
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}
