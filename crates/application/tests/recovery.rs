//! The recovery of reserved stacks whose last apply was cut off, over fake ports.

use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use aegis_application::{
    Applied, Event, Events, Interruptions, Reason, Reconcile, ReconcileError, ReconcileEvent,
    Recovery,
};
use aegis_domain::{
    CommitSha, Deployment, HostName, Origin, ProjectName, RepoPath, Report, ReservedStacks,
    StackName, StackReport, StackReports,
};

/// Every reconcile asked of the inner reconciler, in order: the stack, or `None` for a whole host.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<Option<String>>>>);

#[cfg(test)]
impl Asked {
    fn stacks(&self) -> Vec<Option<String>> {
        self.0.lock().unwrap().clone()
    }
}

/// What goes wrong, if anything.
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Trouble {
    Nothing,
    ComposeFails,
    DockerIsDown,
}

/// A reconciler that brings every stack it is given up, or fails them when `broken`.
#[cfg(test)]
struct Inner {
    asked: Asked,
    trouble: Trouble,
}

#[cfg(test)]
impl Inner {
    fn report(&self, commit: CommitSha, stack: Option<&StackName>) -> Report {
        let host = HostName::new("host").unwrap();
        let failed = Deployment::Failed(aegis_domain::Detail::new("compose failed"));
        let deployment = match self.trouble {
            Trouble::ComposeFails => failed,
            _ => Deployment::Running,
        };
        let reports: Vec<StackReport> = stack
            .map(|name| RepoPath::new(format!("aegis/{name}")).unwrap())
            .map(|directory| StackReport::new(directory, deployment))
            .into_iter()
            .collect();
        Report::new(Origin::new(host, commit), StackReports::new(reports))
    }
}

#[cfg(test)]
impl Reconcile for Inner {
    fn reconcile(
        &self,
        commit: CommitSha,
    ) -> impl Future<Output = Result<Report, ReconcileError>> + Send {
        self.asked.0.lock().unwrap().push(None);
        ready(Ok(self.report(commit, None)))
    }

    fn reconcile_only(
        &self,
        commit: CommitSha,
        stack: StackName,
    ) -> impl Future<Output = Result<Report, ReconcileError>> + Send {
        let name = Some(stack.as_str().to_owned());
        self.asked.0.lock().unwrap().push(name);
        ready(Ok(self.report(commit, Some(&stack))))
    }
}

/// Docker that finds the projects in `cut` interrupted.
#[cfg(test)]
struct Docker {
    cut: Vec<&'static str>,
    behind: Vec<&'static str>,
    trouble: Trouble,
}

#[cfg(test)]
impl Docker {
    fn state(&self, project: &ProjectName) -> Applied {
        let name = project.stack_name();
        match (self.cut.contains(&name), self.behind.contains(&name)) {
            (true, _) => Applied::Interrupted,
            (false, true) => Applied::Behind,
            (false, false) => Applied::Complete,
        }
    }
}

#[cfg(test)]
impl Interruptions for Docker {
    fn applied(
        &self,
        project: &ProjectName,
        _commit: &CommitSha,
    ) -> impl Future<Output = Result<Applied, Reason>> + Send {
        let found = self.state(project);
        let down = Reason::new(&"docker is down");
        ready(match self.trouble {
            Trouble::DockerIsDown => Err(down),
            _ => Ok(found),
        })
    }
}

#[cfg(test)]
#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<Event>>>);

#[cfg(test)]
impl Events for Heard {
    fn record(&self, event: &Event) {
        self.0.lock().unwrap().push(event.clone());
    }
}

#[cfg(test)]
struct Setup {
    cut: Vec<&'static str>,
    behind: Vec<&'static str>,
    trouble: Trouble,
}

#[cfg(test)]
fn setup(cut: &[&'static str]) -> Setup {
    Setup {
        cut: cut.to_vec(),
        behind: Vec::new(),
        trouble: Trouble::Nothing,
    }
}

/// A recovery of the reserved stacks `controller` and `agent`, for the given setup.
#[cfg(test)]
fn recovery(setup: Setup) -> (Recovery<Inner, Docker, Heard>, Asked, Heard) {
    let asked = Asked::default();
    let heard = Heard::default();
    let inner = Inner {
        asked: asked.clone(),
        trouble: setup.trouble,
    };
    let docker = Docker {
        cut: setup.cut,
        behind: setup.behind,
        trouble: setup.trouble,
    };
    let names = ["agent", "controller"].map(|name| StackName::new(name).unwrap());
    let reserved = ReservedStacks::new(names.to_vec());
    let recovery = Recovery::new(inner, docker, reserved).with_events(heard.clone());
    (recovery, asked, heard)
}

#[cfg(test)]
fn commit() -> CommitSha {
    CommitSha::new("abc1234").unwrap()
}

#[cfg(test)]
fn recorded(heard: &Heard) -> Vec<ReconcileEvent> {
    let events = heard.0.lock().unwrap().clone();
    let reconciles = events.into_iter().filter_map(|event| match event {
        Event::Reconcile(each) => Some(each),
        _ => None,
    });
    reconciles.collect()
}

#[cfg(test)]
fn directory(name: &str) -> RepoPath {
    RepoPath::new(format!("aegis/{name}")).unwrap()
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread().build();
    runtime.unwrap().block_on(future)
}

#[test]
fn an_interrupted_reserved_stack_is_applied_again() {
    block_on(async {
        let (recovery, asked, _) = recovery(setup(&["controller"]));
        recovery.recover(&commit()).await;
        assert_eq!(asked.stacks(), [Some("controller".to_owned())]);
    });
}

#[test]
fn a_running_reserved_stack_behind_the_desired_commit_is_applied_again() {
    block_on(async {
        let behind = Setup {
            behind: vec!["controller"],
            ..setup(&[])
        };
        let (recovery, asked, heard) = recovery(behind);
        recovery.recover(&commit()).await;
        assert_eq!(asked.stacks(), [Some("controller".to_owned())]);
        let recovered = ReconcileEvent::Recovered {
            directory: directory("controller"),
        };
        assert_eq!(recorded(&heard), [recovered]);
    });
}

#[test]
fn an_interrupted_reserved_stack_is_reported_recovered() {
    block_on(async {
        let (recovery, _, heard) = recovery(setup(&["controller"]));
        recovery.recover(&commit()).await;
        let recovered = ReconcileEvent::Recovered {
            directory: directory("controller"),
        };
        assert_eq!(recorded(&heard), [recovered]);
    });
}

#[test]
fn a_complete_reserved_stack_is_left_alone() {
    block_on(async {
        let (recovery, asked, heard) = recovery(setup(&[]));
        recovery.recover(&commit()).await;
        assert_eq!(asked.stacks(), []);
        assert_eq!(recorded(&heard), []);
    });
}

#[test]
fn the_stack_of_the_agent_is_recovered_after_the_others() {
    block_on(async {
        let (recovery, asked, _) = recovery(setup(&["agent", "controller"]));
        recovery.recover(&commit()).await;
        let order = [Some("controller".to_owned()), Some("agent".to_owned())];
        assert_eq!(asked.stacks(), order);
    });
}

#[test]
fn an_apply_that_fails_again_is_reported_failed() {
    block_on(async {
        let broken = Setup {
            trouble: Trouble::ComposeFails,
            ..setup(&["controller"])
        };
        let (recovery, _, heard) = recovery(broken);
        recovery.recover(&commit()).await;
        let failed = ReconcileEvent::RecoveryFailed {
            directory: directory("controller"),
        };
        assert_eq!(recorded(&heard), [failed]);
    });
}

#[test]
fn a_stack_docker_cannot_be_asked_about_is_reported_failed() {
    block_on(async {
        let down = Setup {
            trouble: Trouble::DockerIsDown,
            ..setup(&["controller"])
        };
        let (recovery, asked, heard) = recovery(down);
        recovery.recover(&commit()).await;
        assert_eq!(asked.stacks(), []);
        assert_eq!(recorded(&heard).len(), 2);
    });
}

#[test]
fn a_reconcile_recovers_first_and_then_deploys_the_host() {
    block_on(async {
        let (recovery, asked, _) = recovery(setup(&["controller"]));
        recovery.reconcile(commit()).await.unwrap();
        assert_eq!(asked.stacks(), [Some("controller".to_owned()), None]);
    });
}

#[test]
fn a_reconcile_of_one_stack_recovers_nothing() {
    block_on(async {
        let (recovery, asked, _) = recovery(setup(&["controller"]));
        let stack = StackName::new("web").unwrap();
        recovery.reconcile_only(commit(), stack).await.unwrap();
        assert_eq!(asked.stacks(), [Some("web".to_owned())]);
    });
}
