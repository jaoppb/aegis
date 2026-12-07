//! The decisions a reconcile reports through the event port, over the real repository adapters
//! with fake git, compose and removal ports.

use std::future::{Future, ready};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use aegis_adapters::{FsRepo, SerdeStackParser, SopsCheck};
use aegis_application::{
    Checkout, ComposeError, ComposeRunner, Count, DeployRequest, Event, Events, GitError, Reason,
    Reconcile, ReconcileEvent, ReconcilePorts, Reconciler, Removal, Repository, SweepSkip,
};
use aegis_domain::{
    CommitSha, Deployment, HostName, HostPaths, NodeLabel, ProjectNames, RepoPath, StackName,
    StackReport, StackReports, Tombstone, TombstoneError,
};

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
impl Heard {
    fn reconciles(&self) -> Vec<ReconcileEvent> {
        let heard = self.0.lock().unwrap().clone();
        let reconciles = heard.into_iter().filter_map(|event| match event {
            Event::Reconcile(each) => Some(each),
            _ => None,
        });
        reconciles.collect()
    }
}

#[cfg(test)]
#[derive(Clone, Default)]
struct Compose {
    failing: Option<&'static str>,
}

#[cfg(test)]
impl ComposeRunner for Compose {
    fn converge(
        &self,
        request: &DeployRequest,
    ) -> impl Future<Output = Result<(), ComposeError>> + Send {
        let broken = self.failing == Some(request.target().project().as_str());
        let failure = ComposeError::new(Reason::new(&"compose failed"));
        ready((!broken).then_some(()).ok_or(failure))
    }
}

#[cfg(test)]
struct Git;

#[cfg(test)]
impl Checkout for Git {
    fn sync(&self, _commit: &CommitSha) -> impl Future<Output = Result<(), GitError>> + Send {
        ready(Ok(()))
    }
}

/// Purges every tombstone and takes down one orphan.
#[cfg(test)]
struct Removing;

#[cfg(test)]
impl Removal for Removing {
    fn orphans(&self, _declared: &ProjectNames) -> impl Future<Output = StackReports> + Send {
        let directory = RepoPath::new("hosts/host/old").unwrap();
        let report = StackReport::new(directory, Deployment::Running);
        ready(StackReports::new(vec![report]))
    }

    fn purge(
        &self,
        _tombstone: &Tombstone,
        _taken: &HostPaths,
    ) -> impl Future<Output = Deployment> + Send {
        ready(Deployment::Purged)
    }
}

#[cfg(test)]
fn checkout(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("aegis-events-{}-{name}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    for (path, text) in files {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    root
}

#[cfg(test)]
fn reconciler(root: &Path, compose: Compose, heard: &Heard) -> impl Reconcile {
    let repository = Repository::new(FsRepo::new(root), SerdeStackParser::offline(), SopsCheck);
    let ports = ReconcilePorts::new(Git, compose, repository).with_events(heard.clone());
    Reconciler::new(HostName::new("host").unwrap(), ports).with_removal(Removing)
}

#[cfg(test)]
fn heard_from(name: &str, files: &[(&str, &str)]) -> Vec<ReconcileEvent> {
    let (root, heard) = (checkout(name, files), Heard::default());
    let reconciler = reconciler(&root, Compose::default(), &heard);
    let commit = CommitSha::new("abc1234").unwrap();
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(reconciler.reconcile(commit))
        .unwrap();
    heard.reconciles()
}

#[cfg(test)]
fn directory(path: &str) -> RepoPath {
    RepoPath::new(path).unwrap()
}

#[cfg(test)]
const WEB: (&str, &str) = (
    "hosts/host/web/compose.yaml",
    "services:\n  web:\n    image: nginx:1\n",
);
#[cfg(test)]
const APP: &str = "services:\n  app:\n    image: nginx:1\n";
#[cfg(test)]
const BROKEN: &str = "services:\n  x:\n    volumes:\n      - ./missing:/x\n";
#[cfg(test)]
const OLD: &str =
    "services:\n  app:\n    image: nginx:1\n    volumes:\n      - /srv/data/old:/mnt/old\n";
#[cfg(test)]
const PURGED: &str = "[lifecycle]\nstate = \"purged\"\n";
#[cfg(test)]
const PURGED_EXPOSED: &str = "tags = [\"tag:app\"]\n\n[lifecycle]\nstate = \"purged\"\n\n[nodes.app]\nroutes = [{ service = \"app\", port = 80 }]\n";

#[test]
fn a_stack_brought_up_is_reported_deployed() {
    let heard = heard_from("deployed", &[WEB]);
    let deployed = ReconcileEvent::Deployed {
        directory: directory("hosts/host/web"),
    };
    assert!(heard.contains(&deployed), "{heard:?}");
}

#[test]
fn a_stack_compose_fails_to_bring_up_is_reported_failed() {
    let root = checkout("failed", &[WEB]);
    let heard = Heard::default();
    let compose = Compose {
        failing: Some("aegis-web"),
    };
    let commit = CommitSha::new("abc1234").unwrap();
    let reconciler = reconciler(&root, compose, &heard);
    let runtime = tokio::runtime::Builder::new_current_thread().build();
    runtime
        .unwrap()
        .block_on(reconciler.reconcile(commit))
        .unwrap();
    let failed = ReconcileEvent::DeployFailed {
        directory: directory("hosts/host/web"),
    };
    assert!(heard.reconciles().contains(&failed));
}

#[test]
fn a_rejected_stack_is_reported_with_the_number_of_rules_it_broke() {
    let heard = heard_from("rejected", &[WEB, ("hosts/host/bad/compose.yaml", BROKEN)]);
    let found = heard.iter().find_map(|event| match event {
        ReconcileEvent::Rejected {
            directory,
            violations,
        } => Some((directory, violations)),
        _ => None,
    });
    let (rejected, count) = found.unwrap();
    assert_eq!(rejected, &directory("hosts/host/bad"));
    assert!(count.get() > 0);
}

#[test]
fn a_tombstone_named_like_a_reserved_stack_is_reported_refused() {
    let files = [
        WEB,
        ("aegis/old/compose.yaml", APP),
        ("hosts/host/old/aegis.toml", PURGED),
        ("hosts/host/old/compose.yaml", OLD),
    ];
    let refused = ReconcileEvent::PurgeRefused {
        directory: directory("hosts/host/old"),
        reason: TombstoneError::SharesReservedProject,
    };
    assert!(heard_from("refused", &files).contains(&refused));
}

#[test]
fn a_tombstone_waits_while_a_stack_of_the_host_is_rejected() {
    let files = [
        ("hosts/host/web/compose.yaml", BROKEN),
        ("hosts/host/old/aegis.toml", PURGED),
        ("hosts/host/old/compose.yaml", OLD),
    ];
    let deferred = ReconcileEvent::PurgeDeferred {
        directory: directory("hosts/host/old"),
    };
    assert!(heard_from("deferred", &files).contains(&deferred));
}

#[test]
fn a_node_another_stack_may_use_is_reported_held() {
    let files = [
        WEB,
        ("hosts/host2/bad/compose.yaml", BROKEN),
        ("hosts/host/old/aegis.toml", PURGED_EXPOSED),
        ("hosts/host/old/compose.yaml", APP),
    ];
    let held = ReconcileEvent::NodeHeld {
        directory: directory("hosts/host/old"),
        node: NodeLabel::new("app").unwrap(),
    };
    assert!(heard_from("held", &files).contains(&held));
}

#[test]
fn a_carried_out_tombstone_is_reported_purged() {
    let files = [
        WEB,
        ("hosts/host/old/aegis.toml", PURGED),
        ("hosts/host/old/compose.yaml", OLD),
    ];
    let purged = ReconcileEvent::Purged {
        directory: directory("hosts/host/old"),
        outcome: aegis_application::PurgeKind::Purged,
    };
    assert!(heard_from("purged", &files).contains(&purged));
}

#[test]
fn the_sweep_reports_how_many_projects_it_took_down() {
    let swept = ReconcileEvent::Swept {
        projects: Count::of(1),
    };
    assert!(heard_from("swept", &[WEB]).contains(&swept));
}

#[test]
fn the_sweep_is_skipped_when_a_whole_directory_cannot_be_read() {
    let skipped = ReconcileEvent::SweepSkipped {
        cause: SweepSkip::UnsafeRejection,
    };
    assert!(heard_from("unsafe", &[("hosts", "not a directory")]).contains(&skipped));
}

#[test]
fn a_sync_of_one_stack_reports_the_sweep_as_scoped() {
    let root = checkout("scoped", &[WEB]);
    let heard = Heard::default();
    let reconciler = reconciler(&root, Compose::default(), &heard);
    let commit = CommitSha::new("abc1234").unwrap();
    let stack = StackName::new("web").unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().build();
    let sync = reconciler.reconcile_only(commit, stack);
    runtime.unwrap().block_on(sync).unwrap();
    let skipped = ReconcileEvent::SweepSkipped {
        cause: SweepSkip::Scoped,
    };
    assert!(heard.reconciles().contains(&skipped));
}
