//! A look of the controller reports what it found under a `look` span.

use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use aegis_adapters::api::Hub;
use aegis_adapters::logging::Tracing;
use aegis_adapters::{FsRepo, SerdeStackParser, SopsCheck};
use aegis_application::{GitError, Poller, Repository, Upstream};
use aegis_domain::CommitSha;
use tracing::Subscriber;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;

pub mod temp_root;
use temp_root::TempRoot;

/// The names of the spans each event happened under, innermost first.
#[cfg(test)]
#[derive(Clone, Default)]
struct Scopes(Arc<Mutex<Vec<Vec<String>>>>);

#[cfg(test)]
impl<Sub: Subscriber + for<'span> LookupSpan<'span>> Layer<Sub> for Scopes {
    fn on_event(&self, event: &tracing::Event<'_>, context: Context<'_, Sub>) {
        let scope = context.event_scope(event);
        let names = scope
            .into_iter()
            .flatten()
            .map(|span| span.name().to_owned());
        self.0.lock().unwrap().push(names.collect());
    }
}

#[cfg(test)]
struct Remote;

#[cfg(test)]
impl Upstream for Remote {
    fn advance(&self) -> impl Future<Output = Result<CommitSha, GitError>> + Send {
        ready(Ok(CommitSha::new("abc1234").unwrap()))
    }
}

#[cfg(test)]
async fn tick() {
    let root = TempRoot::new("look-spans");
    let compose = root.join("hosts/host/web/compose.yaml");
    tokio::fs::create_dir_all(compose.parent().unwrap())
        .await
        .unwrap();
    tokio::fs::write(compose, "services:\n  web:\n    image: nginx:1\n")
        .await
        .unwrap();
    let source = SerdeStackParser::offline();
    let repository = Repository::new(FsRepo::new(root.to_path_buf()), source, SopsCheck);
    let poller = Poller::new(Remote, repository).with_events(Tracing);
    Hub::new(&[]).unwrap().tick(&poller).await;
}

#[test]
fn a_loaded_commit_is_logged_under_the_look_span() {
    let scopes = Scopes::default();
    let subscriber = tracing_subscriber::registry().with(scopes.clone());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tracing::subscriber::with_default(subscriber, || runtime.block_on(tick()));
    let seen = scopes.0.lock().unwrap().clone();
    assert_eq!(seen, [vec!["look".to_owned()]]);
}
