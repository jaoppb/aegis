//! Finding the agent's own container behind a `network_mode: service:` sidecar, with Docker
//! replaced by a script.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aegis_adapters::DockerHosting;
use aegis_application::process::Argument;
use aegis_application::{
    BuiltServices, DeployRequest, Execute, Exit, Hosting, Printed, ProcessOutput, ProcessRequest,
    Reason, Target,
};
use aegis_domain::{CommitSha, ProjectName, RepoPath};

pub mod temp_root;
use temp_root::TempRoot;

const SIDECAR: &str = "5555555555555555555555555555555555555555555555555555555555555555";
const AGENT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// A Docker that knows a tailscale sidecar and an agent in the Compose project `aegis-demo`, and
/// records every call.
#[cfg(test)]
struct Sidecar {
    agents: &'static str,
    runs: Arc<Mutex<Vec<Vec<String>>>>,
}

#[cfg(test)]
fn arguments(request: &ProcessRequest) -> Vec<String> {
    let listed = request.argument_list().as_slice().iter();
    listed.map(Argument::as_str).map(str::to_owned).collect()
}

#[cfg(test)]
fn answer(arguments: &[String], agents: &'static str) -> &'static str {
    let first = arguments.first().map(String::as_str);
    let about_sidecar = arguments.iter().any(|each| each == SIDECAR);
    match (first, about_sidecar) {
        (Some("inspect"), true) => "aegis-demo|tailscale/tailscale:1",
        (Some("inspect"), false) => "aegis-demo|agent:1",
        (Some("ps"), _) if arguments.iter().any(|each| each.starts_with("name=")) => "",
        (Some("ps"), _) => agents,
        _ => "",
    }
}

#[cfg(test)]
impl Execute for Sidecar {
    fn execute(
        &self,
        request: &ProcessRequest,
        _limit: Duration,
    ) -> impl Future<Output = Result<ProcessOutput, Reason>> + Send {
        let arguments = arguments(request);
        let printed = answer(&arguments, self.agents);
        self.runs.lock().unwrap().push(arguments);
        let printed = Printed::new(printed.as_bytes().to_vec());
        let output = ProcessOutput::new(Exit::code(0), printed, Printed::default());
        std::future::ready(Ok(output))
    }
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

/// A host whose `hostname` mount is the sidecar's, as behind `network_mode: service:tailscale`.
#[cfg(test)]
async fn behind_sidecar(
    agents: &'static str,
    name: &str,
    runs: &Arc<Mutex<Vec<Vec<String>>>>,
) -> (DockerHosting<Sidecar>, TempRoot) {
    let mounts = format!(
        "1 2 3:4 /var/lib/docker/containers/{SIDECAR}/hostname /etc/hostname rw - ext4 /dev/sda rw"
    );
    let path = TempRoot::new(&format!("mountinfo-{name}"));
    tokio::fs::write(&path, mounts).await.unwrap();
    let docker = Sidecar {
        agents,
        runs: Arc::clone(runs),
    };
    let hosting = DockerHosting::with_runner("docker", "/checkout", docker)
        .reading_mounts(path.to_path_buf());
    (hosting, path)
}

#[cfg(test)]
fn request() -> DeployRequest {
    let project = ProjectName::parse("aegis-demo").unwrap();
    let target = Target::new(project, RepoPath::new("stack").unwrap());
    let commit = CommitSha::new("abcdef1").unwrap();
    DeployRequest::new(target, commit, BuiltServices::default())
}

#[test]
fn an_agent_behind_a_sidecar_runs_the_handoff_in_its_own_image() {
    block_on(async {
        let calls = Arc::default();
        let (hosting, _mounts) = behind_sidecar(AGENT, "handoff", &calls).await;
        hosting.hand_off(&request()).await.unwrap();
        let runs = calls.lock().unwrap().clone();
        let started = runs
            .iter()
            .find(|run| run.first().map(String::as_str) == Some("run"));
        let started = started.unwrap().join(" ");
        assert!(started.contains(&format!("--volumes-from {AGENT} agent:1 handoff")));
    });
}

#[test]
fn an_agent_behind_a_sidecar_reports_its_compose_project() {
    block_on(async {
        let (hosting, _mounts) = behind_sidecar(AGENT, "project", &Arc::default()).await;
        let project = hosting.project().await.unwrap();
        assert_eq!(project, Some(ProjectName::parse("aegis-demo").unwrap()));
    });
}

#[test]
fn a_project_without_an_agent_service_refuses_the_handoff() {
    block_on(async {
        let (hosting, _mounts) = behind_sidecar("", "missing", &Arc::default()).await;
        assert!(hosting.hand_off(&request()).await.is_err());
    });
}
