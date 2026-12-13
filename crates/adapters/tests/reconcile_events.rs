//! The decisions a reconcile reports through the event port, over the real repository adapters
//! with fake git, compose and removal ports.

use std::future::{Future, ready};
use std::path::PathBuf;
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
async fn checkout(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("aegis-events-{}-{name}", std::process::id()));
    tokio::fs::remove_dir_all(&root).await.ok();
    for (path, text) in files {
        let file = root.join(path);
        tokio::fs::create_dir_all(file.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(file, text).await.unwrap();
    }
    root
}

/// How a reconcile of a checkout runs: which project compose fails, and the one stack to sync.
#[cfg(test)]
#[derive(Default)]
struct Setting {
    failing: Option<&'static str>,
    only: Option<&'static str>,
}

#[cfg(test)]
async fn reconcile(root: PathBuf, setting: Setting) -> Vec<ReconcileEvent> {
    let source = SerdeStackParser::offline();
    let repository = Repository::new(FsRepo::new(root), source, SopsCheck);
    let heard = Heard::default();
    let compose = Compose {
        failing: setting.failing,
    };
    let ports = ReconcilePorts::new(Git, compose, repository).with_events(heard.clone());
    let host = HostName::new("host").unwrap();
    let reconciler = Reconciler::new(host, ports).with_removal(Removing);
    let commit = CommitSha::new("abc1234").unwrap();
    let stacks = setting.only.map(|name| StackName::new(name).unwrap());
    match stacks {
        Some(stack) => reconciler.reconcile_only(commit, stack).await,
        None => reconciler.reconcile(commit).await,
    }
    .unwrap();
    heard.reconciles()
}

/// What one reconcile of the checkout `files` reports.
#[cfg(test)]
fn run(name: &str, files: &[(&str, &str)], setting: Setting) -> Vec<ReconcileEvent> {
    let runtime = tokio::runtime::Builder::new_current_thread().build();
    runtime.unwrap().block_on(async {
        let root = checkout(name, files).await;
        reconcile(root, setting).await
    })
}

#[cfg(test)]
fn heard_from(name: &str, files: &[(&str, &str)]) -> Vec<ReconcileEvent> {
    run(name, files, Setting::default())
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
    let setting = Setting {
        failing: Some("aegis-web"),
        only: None,
    };
    let heard = run("failed", &[WEB], setting);
    let failed = ReconcileEvent::DeployFailed {
        directory: directory("hosts/host/web"),
    };
    assert!(heard.contains(&failed), "{heard:?}");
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
        projects: Count::new(1),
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
    let heard = run(
        "scoped",
        &[WEB],
        Setting {
            failing: None,
            only: Some("web"),
        },
    );
    let skipped = ReconcileEvent::SweepSkipped {
        cause: SweepSkip::Scoped,
    };
    assert!(heard.contains(&skipped), "{heard:?}");
}
