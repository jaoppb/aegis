//! A deploy is not a success while a service of the stack is left stuck.

use std::future::Future;

use aegis_application::{
    BuiltServices, ComposeError, ComposeRunner, DeployRequest, ExitCode, Reason, ServiceChecked,
    ServiceState, ServiceStates, ServiceStatus, ServiceStatuses, Target,
};
use aegis_domain::{CommitSha, ProjectName, RepoPath, ServiceName, StackName};

/// A runner whose `up` always succeeds.
#[cfg(test)]
struct Succeeds;

#[cfg(test)]
impl ComposeRunner for Succeeds {
    fn converge(
        &self,
        _request: &DeployRequest,
    ) -> impl Future<Output = Result<(), ComposeError>> + Send {
        std::future::ready(Ok(()))
    }
}

/// Services in fixed states, or Docker that cannot be asked.
#[cfg(test)]
struct States(Result<ServiceStatuses, Reason>);

#[cfg(test)]
impl ServiceStates for States {
    fn states(
        &self,
        _project: &ProjectName,
    ) -> impl Future<Output = Result<ServiceStatuses, Reason>> + Send {
        std::future::ready(self.0.clone())
    }
}

#[cfg(test)]
fn request() -> DeployRequest {
    let stack = StackName::new("proxy").unwrap();
    let target = Target::new(
        ProjectName::for_stack(&stack).unwrap(),
        RepoPath::new("hosts/host/proxy").unwrap(),
    );
    let commit = CommitSha::new("abcdef1").unwrap();
    DeployRequest::new(target, commit, BuiltServices::default())
}

#[cfg(test)]
fn status(name: &str, state: ServiceState) -> ServiceStatus {
    ServiceStatus::new(ServiceName::new(name).unwrap(), state)
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
}

#[cfg(test)]
fn converge(states: Result<ServiceStatuses, Reason>) -> Result<(), ComposeError> {
    let checked = ServiceChecked::new(Succeeds, States(states));
    runtime().block_on(checked.converge(&request()))
}

#[test]
fn a_deploy_that_leaves_a_service_created_fails_naming_it() {
    let each = vec![
        status("gluetun", ServiceState::Running),
        status("vpn-routes", ServiceState::Created),
    ];
    let error = converge(Ok(ServiceStatuses::new(each))).unwrap_err();
    assert!(error.to_string().contains("vpn-routes"), "{error}");
}

#[test]
fn a_service_that_exited_with_an_error_fails_the_deploy() {
    let exited = ServiceState::Exited(ExitCode::new(1));
    assert!(converge(Ok(ServiceStatuses::new(vec![status("web", exited)]))).is_err());
}

#[test]
fn a_dead_or_restarting_service_fails_the_deploy() {
    for state in [ServiceState::Dead, ServiceState::Restarting] {
        assert!(converge(Ok(ServiceStatuses::new(vec![status("web", state)]))).is_err());
    }
}

#[test]
fn running_services_and_a_finished_one_shot_job_are_a_success() {
    let each = vec![
        status("web", ServiceState::Running),
        status("init", ServiceState::Exited(ExitCode::new(0))),
    ];
    assert_eq!(converge(Ok(ServiceStatuses::new(each))), Ok(()));
}

#[test]
fn docker_that_cannot_be_asked_fails_the_deploy() {
    assert!(converge(Err(Reason::new(&"docker is down"))).is_err());
}
