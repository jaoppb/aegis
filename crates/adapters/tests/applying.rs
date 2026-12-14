//! The decorator that records the commit applied to a reserved stack, over a fake runner.

use std::future::Future;

use aegis_adapters::{ApplyingCompose, Markers};
use aegis_application::{
    BuiltServices, ComposeError, ComposeRunner, DeployRequest, Reason, Target,
};
use aegis_domain::{CommitSha, ProjectName, RepoPath, StackName};

/// A runner that answers every deploy with `answer`.
#[cfg(test)]
struct Runner {
    answer: Result<(), &'static str>,
}

#[cfg(test)]
impl ComposeRunner for Runner {
    fn converge(
        &self,
        _request: &DeployRequest,
    ) -> impl Future<Output = Result<(), ComposeError>> + Send {
        let answer = self
            .answer
            .map_err(|text| ComposeError::new(Reason::new(&text)));
        std::future::ready(answer)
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
fn setup(name: &str, answer: Result<(), &'static str>) -> (ApplyingCompose<Runner>, Markers) {
    let root = std::env::temp_dir().join(format!("aegis-applying-{}-{name}", std::process::id()));
    block_on(tokio::fs::remove_dir_all(&root)).ok();
    let markers = Markers::new(root.join("state"), root.join("repo"));
    let reserved = vec![project("controller")];
    let compose = ApplyingCompose::new(Runner { answer }, markers.clone(), reserved);
    (compose, markers)
}

#[test]
fn a_deploy_that_succeeds_records_its_commit_for_a_reserved_stack() {
    let (compose, markers) = setup("success", Ok(()));
    block_on(compose.converge(&request("controller"))).unwrap();
    let applied = block_on(markers.applied(&project("controller")));
    assert_eq!(applied, Some(CommitSha::new("abcdef1").unwrap()));
}

#[test]
fn a_deploy_that_fails_records_nothing() {
    let (compose, markers) = setup("failure", Err("compose failed"));
    block_on(compose.converge(&request("controller"))).unwrap_err();
    assert_eq!(block_on(markers.applied(&project("controller"))), None);
}

#[test]
fn a_stack_that_is_not_reserved_records_nothing() {
    let (compose, markers) = setup("other", Ok(()));
    block_on(compose.converge(&request("web"))).unwrap();
    assert_eq!(block_on(markers.applied(&project("web"))), None);
}
