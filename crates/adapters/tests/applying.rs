//! The decorator that records the commit applied to a reserved stack, over a fake runner.

use std::future::Future;

use aegis_adapters::{ApplyingCompose, Markers};
use aegis_application::{
    BuiltServices, ComposeError, ComposeRunner, DeployRequest, Reason, Target,
};
use aegis_domain::{CommitSha, ProjectName, RepoPath, StackName};

/// A runner that succeeds, or fails when `broken`.
#[cfg(test)]
struct Runner {
    broken: bool,
}

#[cfg(test)]
impl ComposeRunner for Runner {
    fn converge(
        &self,
        _request: &DeployRequest,
    ) -> impl Future<Output = Result<(), ComposeError>> + Send {
        let failure = ComposeError::new(Reason::new(&"compose failed"));
        std::future::ready(if self.broken { Err(failure) } else { Ok(()) })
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
fn setup(name: &str, broken: bool) -> (ApplyingCompose<Runner>, Markers) {
    let root = std::env::temp_dir().join(format!("aegis-applying-{}-{name}", std::process::id()));
    block_on(tokio::fs::remove_dir_all(&root)).ok();
    let markers = Markers::new(root.join("state"), root.join("repo"));
    let reserved = vec![project("controller")];
    let compose = ApplyingCompose::new(Runner { broken }, markers.clone(), reserved);
    (compose, markers)
}

#[test]
fn a_deploy_that_succeeds_records_its_commit_for_a_reserved_stack() {
    let (compose, markers) = setup("success", false);
    block_on(compose.converge(&request("controller"))).unwrap();
    let applied = block_on(markers.applied(&project("controller")));
    assert_eq!(applied, Some(CommitSha::new("abcdef1").unwrap()));
}

#[test]
fn a_deploy_that_fails_records_nothing() {
    let (compose, markers) = setup("failure", true);
    block_on(compose.converge(&request("controller"))).unwrap_err();
    assert_eq!(block_on(markers.applied(&project("controller"))), None);
}

#[test]
fn a_stack_that_is_not_reserved_records_nothing() {
    let (compose, markers) = setup("other", false);
    block_on(compose.converge(&request("web"))).unwrap();
    assert_eq!(block_on(markers.applied(&project("web"))), None);
}
