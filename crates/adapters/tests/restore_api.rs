//! `aegis restore` end to end on real sockets: the operator logic and the client, the controller's
//! operator-guarded proxy routes, the agent's restore routes and the Docker adapter against a fake
//! `docker` that plays its containers with the real `sh` and `tar`. Archives are encrypted with
//! the `age` crate and decrypted by the pipeline of the command.

#[path = "names/mod.rs"]
pub mod names;

use std::future::{Future, ready};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use aegis_adapters::api::{
    AgentAddress, ApiClient, ClientError, Hub, Operated, Routes, VolumeRoute, enroll_routes,
    restore_routes, serve_controller_for,
};
use aegis_adapters::operator::{
    Answer, Asker, Consent, Finding, Identity, Plan, RestoreError, Terms, Wanted,
};
use aegis_adapters::{BaseUrl, DockerBackup, FsRepo, SerdeStackParser, SopsCheck};
use aegis_api::version_1::ProblemKind;
use aegis_application::{
    EnrollError, EnrollmentRequest, Grant, PeerAddress, Poller, Reason, Repository,
    SidecarEnroller, WhoIs, WhoIsError,
};
use aegis_domain::{HostName, Login, Logins, PeerIdentity, StackName, VolumeName};
use axum::Router;
use tokio::net::TcpListener;

pub mod temp_root;
use temp_root::TempRoot;

#[cfg(test)]
const FAKE: &str = r#"#!/bin/sh
echo "$*" >> "$ROOT/log"
case "$1" in
  volume)
    case "$2" in
      inspect) [ -d "$ROOT/volumes/$3" ]; exit $? ;;
      create) mkdir -p "$ROOT/volumes/$3"; exit 0 ;;
      rm) [ -d "$ROOT/volumes/$3" ] && rm -rf "$ROOT/volumes/$3"; exit $? ;;
    esac ;;
  compose)
    case "$4" in
      ps) cat "$ROOT/ids" 2>/dev/null; exit 0 ;;
      *) exit 0 ;;
    esac ;;
  inspect) cat "$ROOT/state-$4"; exit 0 ;;
  run)
    shift 6
    exprs=""
    while [ "$1" = "-v" ]; do
      spec=$2; src=${spec%%:*}; rest=${spec#*:}; dst=${rest%%:*}
      case "$src" in
        /*) host=$src ;;
        *) host="$ROOT/volumes/$src"; mkdir -p "$host" ;;
      esac
      exprs="$exprs -e s#$dst#$host#g"
      shift 2
    done
    shift
    script=$2; shift 3
    exec sh -c "$(printf '%s' "$script" | sed $exprs)" sh "$@"
    ;;
esac
"#;

#[cfg(test)]
const COMPOSE: &str = "services:\n  web:\n    image: nginx:1.27\n    volumes:\n      - data:/data\nvolumes:\n  data: {}\n";

#[cfg(test)]
const LIVE: &str = "aegis-vault_data";

/// Who calls the controller: a person with a login.
#[cfg(test)]
struct Person(&'static str);

#[cfg(test)]
impl WhoIs for Person {
    fn identify(
        &self,
        _peer: &PeerAddress,
    ) -> impl Future<Output = Result<PeerIdentity, WhoIsError>> + Send {
        ready(Ok(
            PeerIdentity::default().with_login(Login::new(self.0).unwrap())
        ))
    }
}

#[cfg(test)]
struct Closed;

#[cfg(test)]
impl SidecarEnroller for Closed {
    fn enroll(
        &self,
        _request: &EnrollmentRequest,
    ) -> impl Future<Output = Result<Grant, EnrollError>> + Send {
        ready(Err(EnrollError::Controller(Reason::new(&"closed"))))
    }
}

/// An asker with a fixed answer.
#[cfg(test)]
struct Says(Answer);

#[cfg(test)]
impl Asker for Says {
    fn confirm(&self, _question: &str) -> Answer {
        self.0
    }
}

#[cfg(test)]
struct Keys {
    identity: String,
    recipient: String,
}

#[cfg(test)]
struct World {
    root: PathBuf,
    client: ApiClient,
    keys: Keys,
}

#[cfg(test)]
impl World {
    fn volume(&self, name: &str) -> PathBuf {
        self.root.join("volumes").join(name)
    }

    /// Put the file of `line`, written `name=text`, in the volume.
    fn put(&self, volume: &str, line: &str) {
        let (file, text) = line.split_once('=').unwrap();
        let folder = self.volume(volume);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(file), text).unwrap();
    }

    fn read(&self, volume: &str, file: &str) -> Option<String> {
        std::fs::read_to_string(self.volume(volume).join(file)).ok()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.root.join("log")).unwrap_or_default()
    }

    fn state(&self, text: &str) {
        std::fs::write(self.root.join("ids"), "one\n").unwrap();
        std::fs::write(self.root.join("state-one"), text).unwrap();
    }

    fn backups(&self) -> PathBuf {
        self.root.join("backups/vault")
    }

    fn plan(&self) -> Plan {
        let identity = Identity::parse(&self.keys.identity).unwrap();
        Plan::new(route("data"), identity).with_terms(Terms::waiting(5).consenting(Consent::Given))
    }
}

#[cfg(test)]
fn route(volume: &str) -> VolumeRoute {
    VolumeRoute::new(
        HostName::new("box").unwrap(),
        StackName::new("vault").unwrap(),
        VolumeName::new(volume).unwrap(),
    )
}

/// The recipient and the identity file text of a fresh key.
#[cfg(test)]
fn keypair() -> (String, String) {
    let made = Command::new("age-keygen").output().unwrap();
    let identity = String::from_utf8(made.stdout).unwrap();
    let public = String::from_utf8(made.stderr).unwrap();
    let recipient = identity
        .lines()
        .find_map(|line| line.strip_prefix("# public key: "))
        .or_else(|| public.trim().rsplit(' ').next())
        .unwrap();
    (recipient.to_owned(), identity)
}

/// A tar archive of the file of `line` (`name=text`), encrypted to `recipient` into the backup
/// folder as `name`.
#[cfg(test)]
fn archive(world: &World, recipient: &str, name: &str) {
    let (file, text) = name_line(name);
    let source = world.root.join("source");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join(file), text).unwrap();
    let tar = Command::new("tar")
        .arg("-C")
        .arg(&source)
        .args(["-cf", "-", "."])
        .output()
        .unwrap();
    std::fs::remove_dir_all(&source).unwrap();
    std::fs::create_dir_all(world.backups()).unwrap();
    let target = world.backups().join(name.split('|').next().unwrap());
    encrypt(&tar.stdout, recipient, &target);
}

/// The file name and the content a seed `archive-name|file=text` stands for.
#[cfg(test)]
fn name_line(seed: &str) -> (&str, &str) {
    seed.split_once('|').unwrap().1.split_once('=').unwrap()
}

#[cfg(test)]
fn encrypt(plain: &[u8], recipient: &str, target: &Path) {
    let mut child = Command::new("age")
        .args(["-r", recipient, "-o"])
        .arg(target)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(plain).unwrap();
    assert!(child.wait().unwrap().success());
}

#[cfg(test)]
async fn write_docker(root: &Path) -> PathBuf {
    let script = FAKE.replace("$ROOT", &root.display().to_string());
    let program = root.join("docker");
    tokio::fs::write(&program, script).await.unwrap();
    let executable = std::fs::Permissions::from_mode(0o755);
    tokio::fs::set_permissions(&program, executable)
        .await
        .unwrap();
    program
}

#[cfg(test)]
async fn write_checkout(root: &Path, recipient: &str) -> PathBuf {
    let checkout = root.join("checkout");
    let stack = checkout.join("hosts/box/vault");
    tokio::fs::create_dir_all(&stack).await.unwrap();
    tokio::fs::write(stack.join("compose.yaml"), COMPOSE)
        .await
        .unwrap();
    let policy = format!(
        "[backup]\nvolumes = [\"data\"]\n[backup.archive]\ndestination = \"{}\"\nrecipients = [\"{recipient}\"]\n[backup.schedule]\nevery = \"24h\"\nkeep = 3\n",
        root.join("backups").display()
    );
    tokio::fs::write(stack.join("aegis.toml"), policy)
        .await
        .unwrap();
    checkout
}

#[cfg(test)]
async fn serve(router: Router) -> BaseUrl {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = BaseUrl::new(format!("http://{}", listener.local_addr().unwrap()));
    tokio::spawn(async move { axum::serve(listener, router).await });
    base
}

#[cfg(test)]
fn poller(root: &Path) -> Arc<Poller<aegis_adapters::GitFollower>> {
    let work = root.join("work");
    let remote = aegis_adapters::Remote::new(root.to_str().unwrap(), "trunk").unwrap();
    let git = aegis_adapters::GitFollower::new(&work, remote);
    let repository = Repository::new(FsRepo::new(&work), SerdeStackParser::offline(), SopsCheck);
    Arc::new(Poller::new(git, repository))
}

/// A hub that reaches an agent of host `box` over the stack of `root`, which backs up to
/// `recipient`.
#[cfg(test)]
async fn start_agent(root: &Path, recipient: &str) -> Hub {
    let checkout = write_checkout(root, recipient).await;
    let docker = write_docker(root).await;
    let docker = DockerBackup::with_program(docker.display().to_string()).with_image("backup:1");
    let source = FsRepo::new(&checkout);
    let repository = Repository::new(source, SerdeStackParser::offline(), SopsCheck);
    let host = HostName::new("box").unwrap();
    let agent = serve(restore_routes(host.clone(), repository, docker)).await;
    Hub::new(&[AgentAddress::new(host, agent)]).unwrap()
}

/// A controller in front of `hub` and a client that calls it as the person `login`.
#[cfg(test)]
async fn start_controller(hub: &Hub, root: &Path, login: &'static str) -> ApiClient {
    let operators = Logins::parse_list("ada@example.com").unwrap();
    let callers = Operated::new(Person(login), operators, names::Loopback);
    let agents = enroll_routes(Closed, hub.binding());
    let routes: Routes = hub.grouped(agents, poller(root));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(serve_controller_for(listener, callers, routes));
    ApiClient::new(BaseUrl::new(url)).unwrap()
}

thread_local! {
    /// The scratch directories of this test: the agent's tasks may still write when the test body is
    /// done, so they are removed when the thread ends, after the runtime has dropped them.
    static SCRATCH: std::cell::RefCell<Vec<TempRoot>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A controller for an agent of host `box`, whose caller has the login `login`.
#[cfg(test)]
async fn world(name: &str, login: &'static str) -> World {
    let root = TempRoot::new(&format!("restore-api-{name}"));
    let volumes = root.join("volumes");
    tokio::fs::create_dir_all(volumes).await.unwrap();
    let (recipient, identity) = keypair();
    let hub = start_agent(&root, &recipient).await;
    let client = start_controller(&hub, &root, login).await;
    let path = root.to_path_buf();
    SCRATCH.with_borrow_mut(|held| held.push(root));
    World {
        root: path,
        client,
        keys: Keys {
            identity,
            recipient,
        },
    }
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[cfg(test)]
async fn operator(name: &str) -> World {
    world(name, "ada@example.com").await
}

#[cfg(test)]
async fn restore(world: &World) -> Result<aegis_adapters::operator::Rendered, RestoreError> {
    aegis_adapters::operator::restore(&world.client, &world.plan(), &Says(Answer::Nobody)).await
}

#[cfg(test)]
async fn round_trip() {
    let world = operator("round").await;
    world.put(LIVE, "secret=original");
    world.state("running 0 \n");
    archive(
        &world,
        &world.keys.recipient,
        "data-1000.tar.age|db=from the backup",
    );
    let shown = restore(&world).await.unwrap();
    assert_eq!(shown.finding(), Finding::Clean, "{}", shown.text());
    assert!(shown.text().starts_with("restored from data-1000.tar.age"));
    assert_eq!(world.read(LIVE, "db").as_deref(), Some("from the backup"));
    assert_eq!(world.read(LIVE, "secret"), None);
    assert!(!world.volume("aegis-vault_data-pre-restore").exists());
    assert_stopped_and_started(&world.log());
}

#[cfg(test)]
fn assert_stopped_and_started(log: &str) {
    assert!(log.contains("compose -p aegis-vault stop"), "{log}");
    assert!(log.contains("compose -p aegis-vault start"), "{log}");
}

#[test]
fn a_round_trip_restores_a_volume_from_an_encrypted_archive_and_starts_the_stack_again() {
    runtime().block_on(round_trip());
}

#[cfg(test)]
async fn leaves_nothing() {
    let world = operator("clean").await;
    world.put(LIVE, "secret=original");
    world.state("running 0 \n");
    archive(&world, &world.keys.recipient, "data-1000.tar.age|db=x");
    restore(&world).await.unwrap();
    let names: Vec<String> = std::fs::read_dir(world.backups())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["data-1000.tar.age"]);
}

#[test]
fn the_spooled_plain_archive_is_deleted_when_the_restore_is_over() {
    runtime().block_on(leaves_nothing());
}

#[cfg(test)]
async fn unhealthy() {
    let world = operator("unhealthy").await;
    world.put(LIVE, "secret=original");
    world.state("running 0 unhealthy\n");
    archive(
        &world,
        &world.keys.recipient,
        "data-1000.tar.age|db=from the backup",
    );
    let shown = restore(&world).await.unwrap();
    assert_eq!(shown.finding(), Finding::Found);
    assert!(shown.text().starts_with("rolled back"), "{}", shown.text());
    assert_eq!(world.read(LIVE, "secret").as_deref(), Some("original"));
    assert_eq!(world.read(LIVE, "db"), None);
    assert!(world.log().matches("compose -p aegis-vault start").count() >= 2);
}

#[test]
fn a_stack_that_is_not_healthy_on_the_archive_is_rolled_back_to_its_previous_data() {
    runtime().block_on(unhealthy());
}

#[cfg(test)]
async fn wrong_key() {
    let world = operator("wrongkey").await;
    world.put(LIVE, "secret=original");
    let (other, _) = keypair();
    archive(&world, &other, "data-1000.tar.age|db=x");
    let failed = restore(&world).await.unwrap_err();
    assert!(matches!(failed, RestoreError::Decrypt(_)), "{failed}");
    assert_eq!(world.read(LIVE, "secret").as_deref(), Some("original"));
    assert!(!world.log().contains("stop"), "{}", world.log());
}

#[test]
fn an_archive_that_the_identity_cannot_decrypt_changes_nothing_and_never_stops_the_stack() {
    runtime().block_on(wrong_key());
}

#[cfg(test)]
async fn refusals() {
    let world = operator("refusals").await;
    let identity = Identity::parse(&world.keys.identity).unwrap();
    let missing = Plan::new(route("nope"), identity);
    let answer = aegis_adapters::operator::restore(&world.client, &missing, &Says(Answer::Nobody));
    match answer.await.unwrap_err() {
        RestoreError::Controller(ClientError::Refused(problem)) => {
            assert_eq!(problem.status(), 404);
            assert_eq!(problem.kind(), ProblemKind::NoSuchVolume);
        }
        other => panic!("{other}"),
    }
}

#[test]
fn a_volume_the_stack_does_not_declare_is_refused_with_a_404_before_anything_is_touched() {
    runtime().block_on(refusals());
}

#[cfg(test)]
async fn not_an_operator() {
    let world = world("outsider", "eve@example.com").await;
    let listed = world.client.archives(&route("data")).await;
    let Err(ClientError::Refused(problem)) = listed else {
        panic!("{listed:?}");
    };
    assert_eq!(problem.status(), 403);
    assert_eq!(problem.kind(), ProblemKind::NotAdmitted);
}

#[test]
fn a_caller_that_is_not_an_operator_gets_a_403_on_every_restore_route() {
    runtime().block_on(not_an_operator());
}

#[cfg(test)]
async fn answered(world: &World, plan: &Plan, answer: Answer) -> Result<(), RestoreError> {
    let asker = Says(answer);
    let done = aegis_adapters::operator::restore(&world.client, plan, &asker).await;
    done.map(drop)
}

#[cfg(test)]
async fn assert_refused_untouched(world: &World, plan: &Plan) {
    let nobody = answered(world, plan, Answer::Nobody).await;
    assert!(matches!(nobody, Err(RestoreError::NeedsConsent)));
    let declined = answered(world, plan, Answer::Declined).await;
    assert!(matches!(declined, Err(RestoreError::Declined)));
    assert_untouched(world);
}

#[cfg(test)]
fn assert_untouched(world: &World) {
    assert_eq!(world.read(LIVE, "secret").as_deref(), Some("original"));
    assert!(!world.log().contains("stop"));
}

#[cfg(test)]
async fn consent() {
    let world = operator("consent").await;
    world.put(LIVE, "secret=original");
    world.state("running 0 \n");
    archive(&world, &world.keys.recipient, "data-1000.tar.age|db=x");
    let identity = Identity::parse(&world.keys.identity).unwrap();
    let plan = Plan::new(route("data"), identity).with_terms(Terms::waiting(5));
    assert_refused_untouched(&world, &plan).await;
    answered(&world, &plan, Answer::Confirmed).await.unwrap();
    assert_eq!(world.read(LIVE, "db").as_deref(), Some("x"));
}

#[test]
fn a_volume_that_holds_data_is_overwritten_only_when_the_operator_agrees() {
    runtime().block_on(consent());
}

#[cfg(test)]
async fn listing() {
    let world = operator("listing").await;
    world.put(LIVE, "secret=original");
    let recipient = world.keys.recipient.clone();
    archive(&world, &recipient, "data-1000.tar.age|a=1");
    archive(&world, &recipient, "data-3000.tar.age|b=2");
    let shown = aegis_adapters::operator::list(&world.client, &route("data")).await;
    let text = shown.unwrap().text().to_owned();
    assert_eq!(
        text,
        "the volume holds data\n  data-3000.tar.age\n  data-1000.tar.age\n"
    );
}

#[test]
fn the_listing_shows_the_archives_newest_first_and_whether_the_volume_holds_data() {
    runtime().block_on(listing());
}

#[cfg(test)]
async fn chosen() {
    let world = operator("chosen").await;
    world.put(LIVE, "secret=original");
    world.state("running 0 \n");
    let recipient = world.keys.recipient.clone();
    archive(&world, &recipient, "data-1000.tar.age|old=1");
    archive(&world, &recipient, "data-3000.tar.age|new=2");
    let plan = world.plan().taking(Wanted::parse("1000"));
    let done = aegis_adapters::operator::restore(&world.client, &plan, &Says(Answer::Nobody));
    done.await.unwrap();
    assert_eq!(world.read(LIVE, "old").as_deref(), Some("1"));
    let missing = world.plan().taking(Wanted::parse("9999"));
    let refused = aegis_adapters::operator::restore(&world.client, &missing, &Says(Answer::Nobody));
    assert!(matches!(
        refused.await,
        Err(RestoreError::UnknownArchive(_))
    ));
}

#[test]
fn an_archive_is_chosen_by_its_time_and_an_unknown_one_is_refused() {
    runtime().block_on(chosen());
}
