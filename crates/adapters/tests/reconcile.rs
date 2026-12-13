//! The reconcile use case over the real repository adapters, with fake git and compose ports.

use std::future::{Future, ready};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aegis_adapters::{FsRepo, SerdeStackParser, SopsCheck};
use aegis_application::{
    Checkout, ComposeError, ComposeRunner, DeployRequest, Exposure, GitError, Reason, Reconcile,
    ReconcileError, ReconcilePorts, Reconciler, Repository,
};
use aegis_domain::{
    CommitSha, Deployment, HostName, Report, ReservedStacks, ServiceName, StackName, StackReport,
};

#[cfg(test)]
#[derive(Clone, Default)]
struct FakeCompose {
    deployed: Arc<Mutex<Vec<DeployRequest>>>,
    failing: Vec<&'static str>,
}

#[cfg(test)]
impl FakeCompose {
    fn failing(projects: &[&'static str]) -> Self {
        Self {
            failing: projects.to_vec(),
            ..Self::default()
        }
    }

    fn requests(&self) -> Vec<DeployRequest> {
        self.deployed.lock().unwrap().clone()
    }

    fn projects(&self) -> Vec<String> {
        let requests = self.requests();
        requests
            .iter()
            .map(|request| request.target().project().to_string())
            .collect()
    }
}

#[cfg(test)]
impl ComposeRunner for FakeCompose {
    fn converge(
        &self,
        request: &DeployRequest,
    ) -> impl Future<Output = Result<(), ComposeError>> + Send {
        self.deployed.lock().unwrap().push(request.clone());
        let project = request.target().project().to_string();
        let broken = self.failing.iter().any(|name| *name == project);
        let reason = Reason::new(&format!("{project} is broken"));
        ready(
            (!broken)
                .then_some(())
                .ok_or_else(|| ComposeError::new(reason)),
        )
    }
}

#[cfg(test)]
#[derive(Clone, Default)]
struct FakeGit {
    synced: Arc<Mutex<Vec<String>>>,
    failure: Option<&'static str>,
}

#[cfg(test)]
impl Checkout for FakeGit {
    fn sync(&self, commit: &CommitSha) -> impl Future<Output = Result<(), GitError>> + Send {
        self.synced.lock().unwrap().push(commit.to_string());
        let failed = |text: &str| Err(GitError::new(Reason::new(&text)));
        ready(self.failure.map_or(Ok(()), failed))
    }
}

#[cfg(test)]
fn reconciler_with(
    git: &FakeGit,
    compose: &FakeCompose,
    reserved: &[&str],
) -> Reconciler<FakeGit, FakeCompose> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/reconcile");
    let repository = Repository::new(FsRepo::new(root), SerdeStackParser::offline(), SopsCheck);
    let ports = ReconcilePorts::new(git.clone(), compose.clone(), repository);
    let names = reserved.iter().map(|name| StackName::new(*name).unwrap());
    Reconciler::new(HostName::new("host").unwrap(), ports)
        .with_reserved(ReservedStacks::new(names.collect()))
}

#[cfg(test)]
fn reconciler(git: &FakeGit, compose: &FakeCompose) -> Reconciler<FakeGit, FakeCompose> {
    reconciler_with(git, compose, &[])
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
}

#[cfg(test)]
fn commit() -> CommitSha {
    CommitSha::new("abc1234").unwrap()
}

#[cfg(test)]
fn reconcile(git: &FakeGit, compose: &FakeCompose) -> Result<Report, ReconcileError> {
    runtime().block_on(reconciler(git, compose).reconcile(commit()))
}

#[cfg(test)]
fn stack<'report>(report: &'report Report, directory: &str) -> &'report Deployment {
    let found = report
        .stacks()
        .iter()
        .find(|stack| stack.directory().as_str() == directory);
    found.map(StackReport::deployment).unwrap()
}

#[test]
fn the_checkout_moves_to_the_commit_before_anything_is_read() {
    let git = FakeGit::default();
    reconcile(&git, &FakeCompose::default()).unwrap();
    assert_eq!(*git.synced.lock().unwrap(), ["abc1234"]);
}

#[test]
fn only_the_valid_active_stacks_of_the_host_are_deployed() {
    let compose = FakeCompose::default();
    reconcile(&FakeGit::default(), &compose).unwrap();
    assert_eq!(compose.projects(), ["aegis-builder", "aegis-web"]);
}

#[test]
fn applying_the_same_state_twice_sends_the_same_requests_and_reports_the_same() {
    let compose = FakeCompose::default();
    let first = reconcile(&FakeGit::default(), &compose).unwrap();
    let second = reconcile(&FakeGit::default(), &compose).unwrap();
    let requests = compose.requests();
    let (earlier, later) = requests.split_at(2);
    assert_eq!(requests.len(), 4);
    assert_eq!(first, second);
    assert_eq!(earlier, later);
}

#[test]
fn a_stacks_override_file_is_never_handed_to_compose() {
    let compose = FakeCompose::default();
    reconcile(&FakeGit::default(), &compose).unwrap();
    let requests = compose.requests();
    let web = requests
        .iter()
        .find(|request| request.target().project().as_str() == "aegis-web")
        .unwrap();
    assert!(web.extras().files().as_slice().is_empty());
}

#[test]
fn one_failing_stack_does_not_block_the_others() {
    let compose = FakeCompose::failing(&["aegis-builder"]);
    let report = reconcile(&FakeGit::default(), &compose).unwrap();
    let failed = stack(&report, "hosts/host/builder");
    assert!(matches!(failed, Deployment::Failed(detail) if detail.as_str().contains("is broken")));
    assert_eq!(stack(&report, "hosts/host/web"), &Deployment::Running);
}

#[test]
fn an_invalid_stack_is_reported_and_never_deployed() {
    let compose = FakeCompose::default();
    let report = reconcile(&FakeGit::default(), &compose).unwrap();
    let invalid = stack(&report, "hosts/host/broken");
    assert!(matches!(invalid, Deployment::Invalid(violations) if !violations.is_empty()));
    assert!(!compose.projects().contains(&"aegis-broken".to_owned()));
}

#[test]
fn a_stack_compose_cannot_name_a_project_for_fails_without_stopping_the_rest() {
    let report = reconcile(&FakeGit::default(), &FakeCompose::default()).unwrap();
    assert!(matches!(
        stack(&report, "hosts/host/Upper"),
        Deployment::Failed(_)
    ));
    assert_eq!(stack(&report, "hosts/host/web"), &Deployment::Running);
}

#[test]
fn built_services_are_handed_to_compose_with_the_commit() {
    let compose = FakeCompose::default();
    reconcile(&FakeGit::default(), &compose).unwrap();
    let requests = compose.requests();
    let builder = requests
        .iter()
        .find(|request| request.target().project().as_str() == "aegis-builder");
    let request = builder.unwrap();
    let built: Vec<&str> = request
        .built()
        .as_slice()
        .iter()
        .map(ServiceName::as_str)
        .collect();
    assert_eq!(built, ["App"]);
    assert_eq!(request.commit().as_str(), "abc1234");
    assert_eq!(request.target().directory().as_str(), "hosts/host/builder");
}

#[test]
fn another_hosts_stacks_are_left_alone() {
    let report = reconcile(&FakeGit::default(), &FakeCompose::default()).unwrap();
    let listed: Vec<&str> = report
        .stacks()
        .iter()
        .map(|stack| stack.directory().as_str())
        .collect();
    assert!(
        !listed
            .iter()
            .any(|directory| directory.contains("elsewhere") || directory.contains("host2"))
    );
}

#[test]
fn a_purged_stack_is_refused_not_deployed_when_removal_is_not_configured() {
    let compose = FakeCompose::default();
    let report = reconcile(&FakeGit::default(), &compose).unwrap();
    assert!(matches!(
        stack(&report, "hosts/host/gone"),
        Deployment::Failed(_)
    ));
    assert!(!compose.projects().iter().any(|name| name == "aegis-gone"));
}

#[test]
fn a_sync_of_one_stack_deploys_that_stack_alone() {
    let compose = FakeCompose::default();
    let only = StackName::new("web").unwrap();
    let report = runtime()
        .block_on(reconciler(&FakeGit::default(), &compose).reconcile_only(commit(), only))
        .unwrap();
    assert_eq!(compose.projects(), ["aegis-web"]);
    assert_eq!(report.stacks().len(), 1);
    assert_eq!(stack(&report, "hosts/host/web"), &Deployment::Running);
}

#[test]
fn a_sync_of_one_stack_reports_that_stack_when_it_is_invalid() {
    let compose = FakeCompose::default();
    let only = StackName::new("broken").unwrap();
    let report = runtime()
        .block_on(reconciler(&FakeGit::default(), &compose).reconcile_only(commit(), only))
        .unwrap();
    assert!(compose.requests().is_empty());
    assert_eq!(report.stacks().len(), 1);
    assert!(matches!(
        stack(&report, "hosts/host/broken"),
        Deployment::Invalid(_)
    ));
}

#[test]
fn a_sync_of_a_stack_the_host_does_not_have_does_nothing() {
    let compose = FakeCompose::default();
    let only = StackName::new("nowhere").unwrap();
    let report = runtime()
        .block_on(reconciler(&FakeGit::default(), &compose).reconcile_only(commit(), only))
        .unwrap();
    assert!(compose.requests().is_empty());
    assert!(report.stacks().is_empty());
}

#[test]
fn a_checkout_failure_deploys_nothing() {
    let git = FakeGit {
        failure: Some("no such commit"),
        ..FakeGit::default()
    };
    let compose = FakeCompose::default();
    let result = reconcile(&git, &compose);
    assert!(matches!(result, Err(ReconcileError::Checkout(_))));
    assert!(compose.requests().is_empty());
}

#[test]
fn a_host_deploys_a_reserved_stack_only_when_it_opts_in() {
    let compose = FakeCompose::default();
    let reconciler = reconciler_with(&FakeGit::default(), &compose, &["controller"]);
    let report = runtime().block_on(reconciler.reconcile(commit())).unwrap();
    assert!(compose.projects().contains(&"aegis-controller".to_owned()));
    assert_eq!(stack(&report, "aegis/controller"), &Deployment::Running);
}

#[test]
fn the_agents_own_stack_is_deployed_after_every_other_stack() {
    let compose = FakeCompose::default();
    let reconciler = reconciler_with(&FakeGit::default(), &compose, &["agent", "controller"]);
    runtime().block_on(reconciler.reconcile(commit())).unwrap();
    let projects = compose.projects();
    assert_eq!(projects.last().map(String::as_str), Some("aegis-agent"));
    assert!(projects.contains(&"aegis-controller".to_owned()));
}

#[test]
fn reserved_stacks_are_not_deployed_by_default() {
    let compose = FakeCompose::default();
    let report = reconcile(&FakeGit::default(), &compose).unwrap();
    assert!(!compose.projects().contains(&"aegis-controller".to_owned()));
    assert!(
        !report
            .stacks()
            .iter()
            .any(|found| found.directory().as_str().starts_with("aegis/"))
    );
}

#[test]
fn each_request_carries_the_compose_summary_of_its_stack_for_decryption() {
    let compose = FakeCompose::default();
    reconcile(&FakeGit::default(), &compose).unwrap();
    let requests = compose.requests();
    let builder = requests
        .iter()
        .find(|request| request.target().project().as_str() == "aegis-builder")
        .unwrap();
    let services = builder.extras().sources().services();
    let names: Vec<&str> = services
        .iter()
        .map(|service| service.name().as_str())
        .collect();
    assert_eq!(names, ["App", "db"]);
}

#[cfg(test)]
fn deploy_host3(compose: &FakeCompose) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/reconcile");
    let repository = Repository::new(FsRepo::new(root), SerdeStackParser::offline(), SopsCheck);
    let ports = ReconcilePorts::new(FakeGit::default(), compose.clone(), repository);
    let reconciler = Reconciler::new(HostName::new("host3").unwrap(), ports);
    runtime().block_on(reconciler.reconcile(commit())).unwrap();
}

#[cfg(test)]
fn exposure_of(compose: &FakeCompose, project: &str) -> Exposure {
    let requests = compose.requests();
    let found = requests
        .iter()
        .find(|request| request.target().project().as_str() == project)
        .unwrap();
    found.target().exposure().unwrap().clone()
}

#[test]
fn a_stack_with_a_route_is_deployed_with_its_exposure() {
    let compose = FakeCompose::default();
    deploy_host3(&compose);
    let exposure = exposure_of(&compose, "aegis-exposed");
    let node = &exposure.nodes().as_slice()[0];
    let route = &node.routes().as_slice()[0];
    assert_eq!(node.hostname().as_str(), "vault");
    assert_eq!(
        (route.service().as_str(), route.port().get()),
        ("vault", 80)
    );
    assert_eq!(exposure.tags().as_slice()[0].as_str(), "tag:app");
}

#[test]
fn a_stack_with_several_nodes_is_deployed_with_every_one_of_them() {
    let compose = FakeCompose::default();
    deploy_host3(&compose);
    let exposure = exposure_of(&compose, "aegis-shared");
    let names: Vec<&str> = exposure
        .nodes()
        .iter()
        .map(|node| node.hostname().as_str())
        .collect();
    assert_eq!(names, ["sharefile", "site"]);
    let sharefile = &exposure.nodes().as_slice()[0];
    let joined: Vec<&str> = sharefile.join().iter().map(ServiceName::as_str).collect();
    assert_eq!(joined, ["files", "timemachine"]);
    assert_eq!(exposure.nodes().as_slice()[1].routes().len(), 2);
    assert_eq!(exposure.tags().as_slice()[0].as_str(), "tag:app");
}

#[test]
fn a_stack_without_expose_is_deployed_without_an_exposure() {
    let compose = FakeCompose::default();
    deploy_host3(&compose);
    let requests = compose.requests();
    let plain = requests
        .iter()
        .find(|request| request.target().project().as_str() == "aegis-plain")
        .unwrap();
    assert!(plain.target().exposure().is_none());
}
