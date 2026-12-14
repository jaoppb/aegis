//! The decorator that hands the agent's own stack to the helper, over fake ports.

use std::future::Future;
use std::sync::{Arc, Mutex};

use aegis_adapters::{Cause, HandingOffCompose, Kind, Marker, Markers};
use aegis_application::{
    BuiltServices, ComposeError, ComposeRunner, DeployRequest, Hosting, Reason, Target,
};
use aegis_domain::{CommitSha, ProjectName, RepoPath, StackName};

/// A host that runs in the project `own` and records the stacks it was asked to hand off.
#[cfg(test)]
struct Host {
    own: Option<ProjectName>,
    handed: Arc<Mutex<Vec<String>>>,
}

#[cfg(test)]
impl Hosting for Host {
    fn project(&self) -> impl Future<Output = Result<Option<ProjectName>, Reason>> + Send {
        std::future::ready(Ok(self.own.clone()))
    }

    fn hand_off(&self, request: &DeployRequest) -> impl Future<Output = Result<(), Reason>> + Send {
        let project = request.target().project().to_string();
        self.handed.lock().unwrap().push(project);
        std::future::ready(Ok(()))
    }
}

/// A runner that records the stacks it deployed.
#[cfg(test)]
struct Runner(Arc<Mutex<Vec<String>>>);

#[cfg(test)]
impl ComposeRunner for Runner {
    fn converge(
        &self,
        request: &DeployRequest,
    ) -> impl Future<Output = Result<(), ComposeError>> + Send {
        self.0
            .lock()
            .unwrap()
            .push(request.target().project().to_string());
        std::future::ready(Ok(()))
    }
}

#[cfg(test)]
fn project(name: &str) -> ProjectName {
    ProjectName::for_stack(&StackName::new(name).unwrap()).unwrap()
}

#[cfg(test)]
fn request(name: &str) -> DeployRequest {
    let target = Target::new(project(name), RepoPath::new("aegis/agent").unwrap());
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
struct Setup {
    compose: HandingOffCompose<Runner, Host>,
    deployed: Arc<Mutex<Vec<String>>>,
    handed: Arc<Mutex<Vec<String>>>,
    markers: Markers,
}

#[cfg(test)]
fn setup(name: &str, own: Option<ProjectName>) -> Setup {
    let checkout =
        std::env::temp_dir().join(format!("aegis-handoff-{}-{name}", std::process::id()));
    block_on(async {
        tokio::fs::remove_dir_all(&checkout).await.ok();
        tokio::fs::create_dir_all(checkout.join(".git"))
            .await
            .unwrap();
    });
    let deployed = Arc::new(Mutex::new(Vec::new()));
    let handed = Arc::new(Mutex::new(Vec::new()));
    let host = Host {
        own,
        handed: Arc::clone(&handed),
    };
    let runner = Runner(Arc::clone(&deployed));
    let markers = Markers::new(checkout.join("state"), &checkout);
    Setup {
        compose: HandingOffCompose::new(runner, host, markers.clone()),
        deployed,
        handed,
        markers,
    }
}

#[test]
fn another_stack_is_deployed_by_the_runner() {
    let setup = setup("other", Some(project("agent")));
    block_on(setup.compose.converge(&request("web"))).unwrap();
    assert_eq!(*setup.deployed.lock().unwrap(), ["aegis-web"]);
    assert!(setup.handed.lock().unwrap().is_empty());
}

#[test]
fn the_stack_the_agent_runs_in_is_handed_off_and_not_deployed() {
    let setup = setup("own", Some(project("agent")));
    block_on(setup.compose.converge(&request("agent"))).unwrap();
    assert_eq!(*setup.handed.lock().unwrap(), ["aegis-agent"]);
    assert!(setup.deployed.lock().unwrap().is_empty());
}

#[test]
fn an_agent_outside_a_compose_project_deploys_every_stack_itself() {
    let setup = setup("outside", None);
    block_on(setup.compose.converge(&request("agent"))).unwrap();
    assert_eq!(*setup.deployed.lock().unwrap(), ["aegis-agent"]);
}

#[cfg(test)]
fn rolled_back(sha: &str, cause: Cause) -> Marker {
    let commit = CommitSha::new(sha).unwrap();
    Marker::new(project("agent"), commit, Kind::Handoff).because(cause)
}

#[test]
fn a_commit_the_helper_rolled_back_is_refused_instead_of_handed_off_again() {
    let setup = setup("refused", Some(project("agent")));
    block_on(
        setup
            .markers
            .write(&rolled_back("abcdef1", Cause::Unhealthy)),
    );
    let error = block_on(setup.compose.converge(&request("agent"))).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("rolled back: the new containers were not healthy")
    );
    assert!(setup.handed.lock().unwrap().is_empty());
}

#[test]
fn a_newer_commit_is_handed_off_even_after_an_older_one_was_rolled_back() {
    let setup = setup("newer", Some(project("agent")));
    block_on(
        setup
            .markers
            .write(&rolled_back("0123456", Cause::Unhealthy)),
    );
    block_on(setup.compose.converge(&request("agent"))).unwrap();
    assert_eq!(*setup.handed.lock().unwrap(), ["aegis-agent"]);
}

#[test]
fn a_marker_an_older_agent_left_in_the_git_directory_still_refuses_its_commit() {
    let setup = setup("legacy", Some(project("agent")));
    let legacy = setup.markers.checkout().join(".git/aegis-handoff-failed");
    block_on(tokio::fs::write(legacy, "abcdef1\nagent is restarting\n")).unwrap();
    let error = block_on(setup.compose.converge(&request("agent"))).unwrap_err();
    assert!(error.to_string().contains("was rolled back"));
    assert!(setup.handed.lock().unwrap().is_empty());
}
