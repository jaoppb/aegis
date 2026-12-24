//! `GET /v1/updates` on a real socket: the controller looks at the registries for the services of
//! the loaded commit and answers what it found.

use std::convert::Infallible;
use std::fs::{create_dir_all, write};
use std::future::{Future, ready};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aegis_adapters::api::{ApiClient, Hub, Upkeep};
use aegis_adapters::{BaseUrl, FsRepo, SerdeStackParser, SopsCheck};
use aegis_api::version_1::{BumpKind, PinHome, PinSidecar, UpdateKind, UpdatesStatus};
use aegis_application::{
    BranchName, BumpPorts, Bumper, Change, Forge, ForgeError, GitError, Merging, Poller, Proposal,
    Publisher, PullNode, PullNumber, PullRequest, PullUrl, Registry, RegistryError, Repository,
    UpdateScan, Upstream,
};
use aegis_domain::{CommitSha, Digest, ImageAddress, TagName, TagNames};
use tokio::net::TcpListener;
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt};

pub mod temp_root;
use temp_root::TempRoot;

struct Pinned;

#[cfg(test)]
impl Upstream for Pinned {
    fn advance(&self) -> impl Future<Output = Result<CommitSha, GitError>> + Send {
        ready(Ok(CommitSha::new("0123456789abcdef").unwrap()))
    }
}

struct Library;

#[cfg(test)]
impl Registry for Library {
    fn tags(
        &self,
        _address: &ImageAddress,
    ) -> impl Future<Output = Result<TagNames, RegistryError>> + Send {
        let names = ["1.27.0", "1.28.0", "2.0.0"];
        ready(Ok(names
            .iter()
            .map(|tag| TagName::new(*tag).unwrap())
            .collect()))
    }

    fn digest(
        &self,
        _address: &ImageAddress,
        _tag: &TagName,
    ) -> impl Future<Output = Result<Digest, RegistryError>> + Send {
        ready(Ok(Digest::new("sha256:aa").unwrap()))
    }
}

struct Pushed;

#[cfg(test)]
impl Publisher for Pushed {
    fn publish(&self, _change: &Change) -> impl Future<Output = Result<(), GitError>> + Send {
        ready(Ok(()))
    }
}

struct Opened;

#[cfg(test)]
impl Forge for Opened {
    fn propose(
        &self,
        _proposal: &Proposal,
    ) -> impl Future<Output = Result<PullRequest, ForgeError>> + Send {
        let url = PullUrl::new("https://forge.test/pull/3");
        ready(Ok(PullRequest::new(
            url,
            PullNode::new("PR_3"),
            PullNumber::new(3),
        )))
    }

    fn merge_when_ready(
        &self,
        _request: &PullRequest,
    ) -> impl Future<Output = Result<Merging, ForgeError>> + Send {
        ready(Ok(Merging::Waiting))
    }
}

#[cfg(test)]
fn checkout(name: &str) -> TempRoot {
    let root = TempRoot::new(&format!("upd-{name}"));
    let stack = root.join("hosts/h/web");
    create_dir_all(&stack).unwrap();
    let compose = "services:\n  web:\n    image: nginx:1.27.0\n  job:\n    build: .\n";
    write(stack.join("compose.yaml"), compose).unwrap();
    write(stack.join("aegis.toml"), "[updates]\npolicy = \"minor\"\n").unwrap();
    root
}

#[cfg(test)]
async fn serve(hub: &Hub) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = hub.update_routes();
    drop(tokio::spawn(
        async move { axum::serve(listener, router).await },
    ));
    format!("http://{address}")
}

#[cfg(test)]
async fn read(url: &str) -> UpdatesStatus {
    let client = ApiClient::new(BaseUrl::new(url)).unwrap();
    client.updates().await.unwrap()
}

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[test]
fn before_the_first_look_nothing_is_listed_and_there_is_no_age() {
    block_on(async {
        let hub = Hub::new(&[]).unwrap();
        let status = read(&serve(&hub).await).await;
        assert_eq!(status, UpdatesStatus::not_yet());
    });
}

#[test]
fn a_look_lists_the_newer_tag_and_the_built_service() {
    block_on(async {
        let root = checkout("look");
        let repository = Repository::new(
            FsRepo::new(root.to_path_buf()),
            SerdeStackParser::offline(),
            SopsCheck,
        );
        let hub = Hub::new(&[]).unwrap();
        hub.tick(&Poller::new(Pinned, repository)).await;
        hub.check_updates(&UpdateScan::new(Library)).await;
        let status = read(&serve(&hub).await).await;
        assert_eq!(status.seconds_ago(), Some(0));
        let kinds: Vec<UpdateKind> = status
            .services()
            .iter()
            .map(|each| each.outcome().kind())
            .collect();
        assert_eq!(kinds, [UpdateKind::Built, UpdateKind::NewerTag]);
        let web = &status.services()[1];
        assert_eq!(web.outcome().detail(), Some("1.28.0"));
        assert_eq!(web.site().host(), "h");
        assert_eq!(web.image(), Some("nginx:1.27.0"));
    });
}

#[test]
fn a_bumping_look_lists_the_pull_request_it_opened_for_the_stack() {
    block_on(async {
        let root = checkout("bump");
        let policy = "[updates]\npolicy = \"minor\"\ncommit = \"merge\"\n";
        write(root.join("hosts/h/web/aegis.toml"), policy).unwrap();
        let repository = Repository::new(
            FsRepo::new(root.to_path_buf()),
            SerdeStackParser::offline(),
            SopsCheck,
        );
        let hub = Hub::new(&[]).unwrap();
        hub.tick(&Poller::new(Pinned, repository)).await;
        let ports = BumpPorts::new(Library, Pushed, Opened);
        let bumper = Bumper::new(ports, BranchName::new("main"));
        hub.bump_updates(&Upkeep::new(UpdateScan::new(Library), bumper))
            .await;
        let status = read(&serve(&hub).await).await;
        assert_eq!(status.bumps().len(), 1);
        let bump = &status.bumps()[0];
        assert_eq!((bump.host(), bump.stack()), ("h", "web"));
        assert_eq!(bump.kind(), BumpKind::Merging);
        assert_eq!(bump.detail(), "https://forge.test/pull/3");
    });
}

#[test]
fn a_detect_only_look_lists_the_pins_their_candidate_and_the_built_in_image() {
    block_on(async {
        let root = checkout("pins");
        let images = "[images]\ntailscale = \"tailscale/tailscale:v1.27.0\"\n\n[images.updates]\npolicy = \"minor\"\n";
        create_dir_all(root.join("aegis")).unwrap();
        write(root.join("aegis/aegis.toml"), images).unwrap();
        let repository = Repository::new(
            FsRepo::new(root.to_path_buf()),
            SerdeStackParser::offline(),
            SopsCheck,
        );
        let hub = Hub::new(&[]).unwrap();
        hub.tick(&Poller::new(Pinned, repository)).await;
        hub.check_updates(&UpdateScan::new(Library)).await;
        let status = read(&serve(&hub).await).await;
        let pins = status.pins();
        assert_eq!(pins.len(), 2);
        assert_eq!(*pins[0].site().home(), PinHome::Fleet);
        assert_eq!(pins[0].site().sidecar(), PinSidecar::Tailscale);
        assert_eq!(pins[0].policy(), "minor");
        assert_eq!(pins[0].outcome().kind(), UpdateKind::NewerTag);
        assert_eq!(pins[0].outcome().detail(), Some("1.28.0"));
        assert_eq!(pins[1].site().sidecar(), PinSidecar::Caddy);
        assert_eq!(pins[1].outcome().kind(), UpdateKind::BuiltIn);
        assert_eq!(pins[1].outcome().detail(), None);
    });
}

const AN_HOUR: Duration = Duration::from_secs(3600);

/// Look at the repository once, which loads the commit of the checkout.
#[cfg(test)]
async fn load(hub: &Hub, root: &TempRoot) {
    let repository = Repository::new(
        FsRepo::new(root.to_path_buf()),
        SerdeStackParser::offline(),
        SopsCheck,
    );
    hub.tick(&Poller::new(Pinned, repository)).await;
}

/// What `url` lists once a look has happened.
#[cfg(test)]
async fn first_listing(url: &str) -> UpdatesStatus {
    let mut status = read(url).await;
    while status == UpdatesStatus::not_yet() {
        tokio::time::sleep(Duration::from_millis(10)).await;
        status = read(url).await;
    }
    status
}

/// Load the checkout once `watch` is already running, and wait for what its first look lists.
#[cfg(test)]
async fn listed_after_loading(
    hub: &Hub,
    root: &TempRoot,
    watch: impl Future<Output = Infallible>,
) -> UpdatesStatus {
    let url = serve(hub).await;
    let loading = async {
        load(hub, root).await;
        first_listing(&url).await
    };
    let listed = async {
        tokio::select! {
            biased;
            never = watch => match never {},
            status = loading => status,
        }
    };
    tokio::time::timeout(Duration::from_secs(10), listed)
        .await
        .expect("the first look waited for the next interval")
}

#[test]
fn a_watch_started_before_the_first_commit_looks_as_soon_as_it_loads() {
    block_on(async {
        let root = checkout("watch");
        let hub = Hub::new(&[]).unwrap();
        let scan = UpdateScan::new(Library);
        let watch = hub.watch_updates(&scan, AN_HOUR);
        let status = listed_after_loading(&hub, &root, watch).await;
        assert_eq!(status.services().len(), 2);
    });
}

#[test]
fn a_bumping_watch_started_before_the_first_commit_looks_as_soon_as_it_loads() {
    block_on(async {
        let root = checkout("watch-bump");
        let hub = Hub::new(&[]).unwrap();
        let ports = BumpPorts::new(Library, Pushed, Opened);
        let bumper = Bumper::new(ports, BranchName::new("main"));
        let upkeep = Upkeep::new(UpdateScan::new(Library), bumper);
        let watch = hub.watch_bumping(&upkeep, AN_HOUR);
        let status = listed_after_loading(&hub, &root, watch).await;
        assert_eq!(status.services().len(), 2);
    });
}

/// The message of every event, in the order they were logged.
#[cfg(test)]
#[derive(Clone, Default)]
struct Messages(Arc<Mutex<Vec<String>>>);

#[cfg(test)]
impl Visit for Messages {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let message = (field.name() == "message").then(|| format!("{value:?}"));
        self.0.lock().unwrap().extend(message);
    }
}

#[cfg(test)]
impl<Sub: Subscriber> Layer<Sub> for Messages {
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, Sub>) {
        event.record(&mut self.clone());
    }
}

/// How often `work` logged that the update check waits for a commit.
#[cfg(test)]
fn waits_logged(work: impl Future<Output = ()>) -> usize {
    let messages = Messages::default();
    let subscriber = tracing_subscriber::registry().with(messages.clone());
    tracing::subscriber::with_default(subscriber, || block_on(work));
    let logged = messages.0.lock().unwrap();
    let waiting = "update check waiting for the first commit";
    logged.iter().filter(|each| *each == waiting).count()
}

#[test]
fn a_watch_that_has_to_wait_for_the_first_commit_says_so_once() {
    let waits = waits_logged(async {
        let root = checkout("waits");
        let hub = Hub::new(&[]).unwrap();
        let scan = UpdateScan::new(Library);
        let watch = hub.watch_updates(&scan, AN_HOUR);
        listed_after_loading(&hub, &root, watch).await;
    });
    assert_eq!(waits, 1);
}

#[test]
fn a_watch_started_after_the_first_commit_looks_at_once_and_does_not_say_it_waits() {
    let waits = waits_logged(async {
        let root = checkout("loaded");
        let hub = Hub::new(&[]).unwrap();
        load(&hub, &root).await;
        let scan = UpdateScan::new(Library);
        let watch = hub.watch_updates(&scan, AN_HOUR);
        listed_after_loading(&hub, &root, watch).await;
    });
    assert_eq!(waits, 0);
}
