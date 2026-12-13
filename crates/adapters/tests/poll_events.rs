//! What a look at the repository reports through the event port, over the real repository
//! adapters and a fake upstream.

use std::future::{Future, ready};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aegis_adapters::{FsRepo, SerdeStackParser, SopsCheck};
use aegis_application::{
    Count, Event, Events, GitError, LookEvent, Poller, Reason, Repository, Upstream,
};
use aegis_domain::CommitSha;

#[cfg(test)]
#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<Event>>>);

#[cfg(test)]
impl Events for Heard {
    fn record(&self, event: &Event) {
        self.0.lock().unwrap().push(event.clone());
    }
}

/// Answers every fetch with the same result.
#[cfg(test)]
struct Remote(Option<&'static str>);

#[cfg(test)]
impl Upstream for Remote {
    fn advance(&self) -> impl Future<Output = Result<CommitSha, GitError>> + Send {
        let commit = self.0.map(|text| CommitSha::new(text).unwrap());
        ready(commit.ok_or_else(|| GitError::new(Reason::new(&"offline"))))
    }
}

#[cfg(test)]
async fn checkout(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("aegis-look-{}-{name}", std::process::id()));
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

#[cfg(test)]
fn looked(name: &str, remote: Remote, files: &[(&str, &str)]) -> Vec<Event> {
    let runtime = tokio::runtime::Builder::new_current_thread().build();
    runtime.unwrap().block_on(async {
        let root = checkout(name, files).await;
        let source = SerdeStackParser::offline();
        let repository = Repository::new(FsRepo::new(root), source, SopsCheck);
        let heard = Heard::default();
        let poller = Poller::new(remote, repository).with_events(heard.clone());
        poller.observe().await;
        heard.0.lock().unwrap().clone()
    })
}

#[cfg(test)]
const WEB: (&str, &str) = (
    "hosts/host/web/compose.yaml",
    "services:\n  web:\n    image: nginx:1\n",
);

#[test]
fn a_loaded_commit_is_reported_with_the_stacks_it_rejected() {
    let broken = (
        "hosts/host/bad/compose.yaml",
        "services:\n  x:\n    volumes:\n      - ./missing:/x\n",
    );
    let events = looked("loaded", Remote(Some("abc1234")), &[WEB, broken]);
    let expected = LookEvent::Loaded {
        commit: CommitSha::new("abc1234").unwrap(),
        rejected: Count::new(1),
    };
    assert_eq!(events, [Event::Look(expected)]);
}

#[test]
fn a_commit_whose_hosts_directory_cannot_be_read_is_reported_unloadable() {
    let events = looked(
        "unloadable",
        Remote(Some("abc1234")),
        &[("hosts", "a file")],
    );
    let [Event::Look(LookEvent::Unloadable { commit, violations })] = events.as_slice() else {
        panic!("not unloadable: {events:?}");
    };
    assert_eq!(commit, &CommitSha::new("abc1234").unwrap());
    assert!(violations.get() > 0);
}

#[test]
fn a_remote_that_cannot_be_fetched_is_reported_unreachable() {
    let events = looked("unreachable", Remote(None), &[WEB]);
    assert_eq!(events, [Event::Look(LookEvent::Unreachable)]);
}
