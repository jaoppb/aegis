//! The decorator that rolls the controller's stack back, over fake ports.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aegis_adapters::{Cause, Guarded, Kind, Marker, Markers, RollingBackCompose};
use aegis_application::{
    BuiltServices, Clock, ComposeError, ComposeRunner, Containers, DeployRequest, Elapsed, Health,
    ImageReference, Images, Reason, ServiceImage, Target,
};
use aegis_domain::{CommitSha, ProjectName, RepoPath, ServiceName, StackName};

/// A clock that never waits.
#[cfg(test)]
struct Instant;

#[cfg(test)]
impl Clock for Instant {
    fn timeout<Work>(
        &self,
        _limit: Duration,
        _work: Work,
    ) -> impl Future<Output = Result<Work::Output, Elapsed>> + Send
    where
        Work: Future + Send,
        Work::Output: Send,
    {
        std::future::ready(Err(Elapsed))
    }
}

/// A runner that records, for each deploy, the extra files it was given and may fail the first.
#[cfg(test)]
struct Runner(Arc<Mutex<Vec<usize>>>);

#[cfg(test)]
impl ComposeRunner for Runner {
    fn converge(
        &self,
        request: &DeployRequest,
    ) -> impl Future<Output = Result<(), ComposeError>> + Send {
        let files = request.extras().files().as_slice().len();
        self.0.lock().unwrap().push(files);
        std::future::ready(Ok(()))
    }
}

/// Containers that run `before` and answer every probe with `health`.
#[cfg(test)]
struct Boxes {
    before: Images,
    health: Health,
}

#[cfg(test)]
impl Containers for Boxes {
    fn images(
        &self,
        _project: &ProjectName,
    ) -> impl Future<Output = Result<Images, Reason>> + Send {
        std::future::ready(Ok(self.before.clone()))
    }

    fn health(
        &self,
        _project: &ProjectName,
    ) -> impl Future<Output = Result<Health, Reason>> + Send {
        std::future::ready(Ok(self.health.clone()))
    }

    fn pin(
        &self,
        _request: &DeployRequest,
        _images: &Images,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(Ok(()))
    }
}

#[cfg(test)]
fn project(name: &str) -> ProjectName {
    ProjectName::for_stack(&StackName::new(name).unwrap()).unwrap()
}

#[cfg(test)]
fn request(name: &str) -> DeployRequest {
    let target = Target::new(project(name), RepoPath::new("aegis/controller").unwrap());
    let commit = CommitSha::new("abcdef1").unwrap();
    DeployRequest::new(target, commit, BuiltServices::default())
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn ran(service: &str) -> Images {
    let service = ServiceName::new(service).unwrap();
    let image = ImageReference::new("controller:1");
    std::iter::once(ServiceImage::new(service, image)).collect()
}

#[cfg(test)]
struct Setup {
    compose: RollingBackCompose<Runner, Boxes, Instant>,
    deployed: Arc<Mutex<Vec<usize>>>,
    markers: Markers,
}

#[cfg(test)]
fn setup(name: &str, before: Images, health: Health) -> Setup {
    let checkout =
        std::env::temp_dir().join(format!("aegis-rollback-{}-{name}", std::process::id()));
    block_on(async {
        tokio::fs::remove_dir_all(&checkout).await.ok();
        tokio::fs::create_dir_all(checkout.join(".git"))
            .await
            .unwrap();
    });
    let deployed = Arc::new(Mutex::new(Vec::new()));
    let runner = Runner(Arc::clone(&deployed));
    let markers = Markers::new(checkout.join("state"), &checkout);
    let guarded = Guarded::new(project("controller"), markers.clone());
    let compose = RollingBackCompose::new(runner, Boxes { before, health }, guarded);
    Setup {
        compose: compose.with_clock(Instant),
        deployed,
        markers,
    }
}

#[test]
fn a_healthy_controller_is_deployed_once() {
    let setup = setup("healthy", ran("controller"), Health::Healthy);
    block_on(setup.compose.converge(&request("controller"))).unwrap();
    assert_eq!(*setup.deployed.lock().unwrap(), [0]);
}

#[test]
fn an_unhealthy_controller_is_deployed_again_on_its_previous_images_and_reported_rolled_back() {
    let reason = Reason::new(&"controller is restarting");
    let setup = setup("unhealthy", ran("controller"), Health::Failed(reason));
    let error = block_on(setup.compose.converge(&request("controller"))).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("was rolled back: the new containers were not healthy")
    );
    assert_eq!(*setup.deployed.lock().unwrap(), [0, 1]);
}

#[test]
fn a_commit_rolled_back_is_refused_without_touching_docker() {
    let reason = Reason::new(&"controller is restarting");
    let setup = setup("refused", ran("controller"), Health::Failed(reason));
    block_on(setup.compose.converge(&request("controller"))).unwrap_err();
    setup.deployed.lock().unwrap().clear();
    let error = block_on(setup.compose.converge(&request("controller"))).unwrap_err();
    assert!(error.to_string().contains("was rolled back"));
    assert!(setup.deployed.lock().unwrap().is_empty());
    assert!(setup.markers.path(&project("controller")).exists());
}

#[test]
fn a_controller_that_did_not_run_before_is_deployed_without_a_rollback() {
    let reason = Reason::new(&"controller is restarting");
    let setup = setup("first", Images::default(), Health::Failed(reason));
    block_on(setup.compose.converge(&request("controller"))).unwrap();
    assert_eq!(*setup.deployed.lock().unwrap(), [0]);
}

#[test]
fn another_stack_is_never_guarded() {
    let reason = Reason::new(&"web is restarting");
    let setup = setup("other", ran("web"), Health::Failed(reason));
    block_on(setup.compose.converge(&request("web"))).unwrap();
    assert_eq!(*setup.deployed.lock().unwrap(), [0]);
}

#[test]
fn a_newer_commit_is_deployed_after_an_older_one_was_rolled_back() {
    let setup = setup("newer", ran("controller"), Health::Healthy);
    let commit = CommitSha::new("0123456").unwrap();
    let old = Marker::new(project("controller"), commit, Kind::Rollback).because(Cause::Unhealthy);
    block_on(setup.markers.write(&old));
    block_on(setup.compose.converge(&request("controller"))).unwrap();
    assert_eq!(*setup.deployed.lock().unwrap(), [0]);
}

#[test]
fn a_marker_records_the_commit_and_a_closed_cause_and_never_the_error_text() {
    let reason = Reason::new(&"password=hunter2 leaked in a probe");
    let setup = setup("cause", ran("controller"), Health::Failed(reason));
    block_on(setup.compose.converge(&request("controller"))).unwrap_err();
    let text = block_on(tokio::fs::read_to_string(
        setup.markers.path(&project("controller")),
    ))
    .unwrap();
    assert!(text.contains("rolled_back = \"abcdef1\""));
    assert!(text.contains("kind = \"rollback\""));
    assert!(text.contains("reason = \"unhealthy\""));
    assert!(!text.contains("hunter2"));
}

#[test]
fn a_healthy_deploy_clears_the_marker_of_an_earlier_rollback() {
    let setup = setup("cleared", ran("controller"), Health::Healthy);
    let commit = CommitSha::new("0123456").unwrap();
    let old = Marker::new(project("controller"), commit, Kind::Rollback).because(Cause::Unhealthy);
    block_on(setup.markers.write(&old));
    block_on(setup.compose.converge(&request("controller"))).unwrap();
    assert!(!setup.markers.path(&project("controller")).exists());
}
