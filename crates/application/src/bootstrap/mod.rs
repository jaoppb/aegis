//! `aegis bootstrap`: the one-time installation of the agent and the controller on a host.
//!
//! This module holds the values the command takes, the ports it needs and the use case that
//! drives them; it does no IO.

use std::fmt;
use std::future::Future;

use futures_util::future::{join, join_all};

use aegis_domain::{
    HostName, HostPath, ImagePins, Logins, RepoPath, Secret, StackName, TailnetTags, ValueError,
};

mod account;
mod report;

pub use account::{
    ACCOUNT_NAME, AccountPolicy, AgentAccount, CONTAINER_HOME, CREATE_COMMAND, CreateUser, Fix,
    Fixes, Handover, HostAccount, HostIdentity, STATE_ROOT,
};
pub use report::{BootstrapReport, Joined, Outcomes, StackOutcome};

use crate::events::{BootstrapEvent, Event, Events, Quiet};
use crate::nodes::{NodeKeys, NodeSeat};
use crate::progress::{Progress, Silent, Step, announced};
use crate::render::{self, Content, PlannedFile, RenderedStack, Stacks};
use crate::sidecar::SidecarImages;
use crate::source::Reason;
use crate::tailnet::{AuthKey, TailnetError};

/// Define a validated text value: private field, validating constructor, `as_str`.
macro_rules! text_value {
    ($(#[$meta:meta])* $name:ident, $validate:path) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq)]
        pub struct $name(String);

        impl $name {
            /// Validate `value` and wrap it.
            ///
            /// # Errors
            ///
            /// Returns a [`ValueError`] when `value` is not valid for this type.
            pub fn new(value: impl Into<String>) -> Result<Self, ValueError> {
                let value = value.into();
                $validate(&value)?;
                Ok(Self(value))
            }

            /// The validated text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}

const fn is_age_char(candidate: char) -> bool {
    candidate.is_ascii_lowercase() || candidate.is_ascii_digit()
}

fn validate_recipient(value: &str) -> Result<(), ValueError> {
    let body = value.strip_prefix("age1").ok_or(ValueError::BadPrefix)?;
    if body.is_empty() {
        return Err(ValueError::Empty);
    }
    let forbidden = body.chars().find(|candidate| !is_age_char(*candidate));
    forbidden.map_or(Ok(()), |found| Err(ValueError::ForbiddenChar(found)))
}

const fn is_tag_char(candidate: char) -> bool {
    candidate.is_ascii_alphanumeric() || matches!(candidate, '_' | '.' | '-')
}

fn validate_image_tag(value: &str) -> Result<(), ValueError> {
    if value.is_empty() {
        return Err(ValueError::Empty);
    }
    let forbidden = value.chars().find(|candidate| !is_tag_char(*candidate));
    if let Some(found) = forbidden {
        return Err(ValueError::ForbiddenChar(found));
    }
    let first = value.chars().next().filter(|first| is_tag_char(*first));
    first
        .filter(|first| !matches!(first, '.' | '-'))
        .map_or(Err(ValueError::ForbiddenChar('-')), |_| Ok(()))
}

fn validate_repo_url(value: &str) -> Result<(), ValueError> {
    if value.is_empty() {
        return Err(ValueError::Empty);
    }
    if value.starts_with('-') {
        return Err(ValueError::ForbiddenChar('-'));
    }
    let forbidden = value
        .chars()
        .find(|candidate| candidate.is_whitespace() || candidate.is_control() || *candidate == '$');
    if let Some(found) = forbidden {
        return Err(ValueError::ForbiddenChar(found));
    }
    reject_password(value)
}

/// The authority of a URL (`user@host:port`), if it has a scheme.
fn authority_of(value: &str) -> Option<&str> {
    let (_, rest) = value.split_once("://")?;
    rest.split(['/', '?', '#']).next()
}

/// The schemes whose userinfo is a login name, not a secret: `ssh://git@host`.
const SSH_SCHEMES: [&str; 3] = ["ssh", "git+ssh", "ssh+git"];

/// Refuse credentials in a URL: a token or `user:password` before the `@` would be visible in the
/// process list and written to the checkout's git config. Only the user of an SSH URL is
/// allowed, scp-style remotes (`git@host:path`) have no scheme and carry no secret, and the
/// `helper::url` transport syntax is refused outright because it hides the real scheme.
fn reject_password(value: &str) -> Result<(), ValueError> {
    if value.contains("::") {
        return Err(ValueError::EmbeddedPassword);
    }
    let scheme = value.split_once("://").map_or("", |(scheme, _)| scheme);
    let userinfo = authority_of(value).and_then(|found| found.rsplit_once('@'));
    let secret = userinfo.is_some_and(|(user, _)| {
        let ssh = SSH_SCHEMES
            .iter()
            .any(|known| known.eq_ignore_ascii_case(scheme));
        user.contains(':') || !ssh
    });
    if secret {
        return Err(ValueError::EmbeddedPassword);
    }
    Ok(())
}

fn validate_controller_url(value: &str) -> Result<(), ValueError> {
    if !(value.starts_with("http://") || value.starts_with("https://")) {
        return Err(ValueError::BadScheme);
    }
    let forbidden = value.chars().find(|candidate| {
        candidate.is_whitespace()
            || candidate.is_control()
            || matches!(candidate, '"' | '\\' | '$' | '\'' | ',')
    });
    if let Some(found) = forbidden {
        return Err(ValueError::ForbiddenChar(found));
    }
    // The controller refuses an `@` anywhere in an agent URL, so a path or query one fails here
    // instead of stopping the controller at start.
    value
        .contains('@')
        .then_some(())
        .map_or(Ok(()), |()| Err(ValueError::EmbeddedPassword))
}

text_value!(
    /// The public half of the host's age key, which goes into `.sops.yaml`.
    AgeRecipient,
    validate_recipient
);
text_value!(
    /// The tag of the Aegis images to run, such as `0.1.0`.
    ImageTag,
    validate_image_tag
);
text_value!(
    /// The git remote of the repository. It never carries a password: use an SSH key or a git
    /// credential helper.
    RepoUrl,
    validate_repo_url
);
text_value!(
    /// The URL the agent reaches the controller at.
    ControllerUrl,
    validate_controller_url
);

text_value!(
    /// The URL the controller reaches one agent at, without credentials.
    AgentUrl,
    validate_controller_url
);

impl fmt::Debug for AgentUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "AgentUrl({})", self.0)
    }
}

/// One agent the controller tells to reconcile: the host it serves and where it listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentEndpoint {
    host: HostName,
    url: AgentUrl,
}

impl AgentEndpoint {
    /// The agent of `host`, reached at `url`.
    #[must_use]
    pub const fn new(host: HostName, url: AgentUrl) -> Self {
        Self { host, url }
    }

    /// The entry of `AEGIS_AGENTS` for this agent: `host=url`.
    #[must_use]
    pub fn entry(&self) -> String {
        format!("{}={}", self.host, self.url.as_str())
    }
}

/// The agents of a controller, in the order they are listed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentEndpoints(Vec<AgentEndpoint>);

impl AgentEndpoints {
    /// The agents of a comma-separated `host=url` list; blank items are skipped.
    ///
    /// # Errors
    ///
    /// Returns a [`ValueError`] when an item is not `host=url` with a valid host and URL.
    pub fn parse_list(list: &str) -> Result<Self, ValueError> {
        let items = list.split(',').map(str::trim);
        let present = items.filter(|item| !item.is_empty());
        let entries: Result<Vec<AgentEndpoint>, ValueError> =
            present.map(Self::parse_one).collect();
        entries.map(Self)
    }

    fn parse_one(item: &str) -> Result<AgentEndpoint, ValueError> {
        let (host, url) = item.split_once('=').ok_or(ValueError::Empty)?;
        Ok(AgentEndpoint::new(
            HostName::new(host.trim())?,
            AgentUrl::new(url.trim())?,
        ))
    }

    /// The endpoints, in order.
    pub fn iter(&self) -> std::slice::Iter<'_, AgentEndpoint> {
        self.0.iter()
    }
}

impl<'items> IntoIterator for &'items AgentEndpoints {
    type Item = &'items AgentEndpoint;
    type IntoIter = std::slice::Iter<'items, AgentEndpoint>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl fmt::Debug for RepoUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RepoUrl(<redacted>)")
    }
}

impl fmt::Debug for AgeRecipient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "AgeRecipient({})", self.0)
    }
}

impl fmt::Debug for ImageTag {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ImageTag({})", self.0)
    }
}

impl fmt::Debug for ControllerUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ControllerUrl({})", self.0)
    }
}

impl fmt::Display for AgeRecipient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl fmt::Display for ImageTag {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// The host's age key: where the private half lives and its public recipient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKey {
    recipient: AgeRecipient,
    path: HostPath,
}

impl HostKey {
    /// The key stored at `path` with `recipient`.
    #[must_use]
    pub const fn new(recipient: AgeRecipient, path: HostPath) -> Self {
        Self { recipient, path }
    }

    /// The public recipient.
    #[must_use]
    pub const fn recipient(&self) -> &AgeRecipient {
        &self.recipient
    }

    /// The file holding the private key.
    #[must_use]
    pub const fn path(&self) -> &HostPath {
        &self.path
    }
}

/// Where the repository and the controller are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sources {
    repo: RepoUrl,
    controller: ControllerUrl,
    checkout: HostPath,
    ssh_key_dir: Option<HostPath>,
}

impl Sources {
    /// The `repo` cloned into `checkout`, and the `controller` the agent reports to.
    #[must_use]
    pub const fn new(repo: RepoUrl, controller: ControllerUrl, checkout: HostPath) -> Self {
        Self {
            repo,
            controller,
            checkout,
            ssh_key_dir: None,
        }
    }

    /// The same sources, fetched over ssh with the keys in `directory`: the host directory that
    /// holds the deploy key, its `known_hosts` and an ssh `config` naming the key, mounted
    /// read-only as the `.ssh` of the containers that fetch the repository.
    #[must_use]
    pub fn with_ssh_key_dir(self, directory: HostPath) -> Self {
        Self {
            ssh_key_dir: Some(directory),
            ..self
        }
    }

    /// The host directory with the ssh keys, if the remote needs them.
    #[must_use]
    pub const fn ssh_key_dir(&self) -> Option<&HostPath> {
        self.ssh_key_dir.as_ref()
    }

    /// The git remote.
    #[must_use]
    pub const fn repo(&self) -> &RepoUrl {
        &self.repo
    }

    /// The controller URL.
    #[must_use]
    pub const fn controller(&self) -> &ControllerUrl {
        &self.controller
    }

    /// The absolute path of the checkout.
    #[must_use]
    pub const fn checkout(&self) -> &HostPath {
        &self.checkout
    }
}

/// Whether the controller is installed on this host too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControllerChoice {
    /// Only the agent.
    Skip,
    /// The controller as well, with its credentials and the tags its stacks' nodes may carry.
    Install(ControllerSetup),
}

/// What the controller needs besides its image: the OAuth credentials it mints keys with and the
/// ACL tags it lets a stack's node carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllerSetup {
    credentials: Secret,
    tags: TailnetTags,
    agents: AgentEndpoints,
    operators: Logins,
}

impl ControllerSetup {
    /// A controller with the dotenv text of its OAuth `credentials` (`AEGIS_TS_CLIENT_ID` and
    /// `AEGIS_TS_CLIENT_SECRET`), which is encrypted to the host key before it is written so it is
    /// never plaintext in git or on disk, and the `tags` stack nodes may carry
    /// (`AEGIS_ENROLL_TAGS`). The running container's environment still holds the decrypted values.
    #[must_use]
    pub fn new(credentials: Secret, tags: TailnetTags) -> Self {
        Self {
            credentials,
            tags,
            agents: AgentEndpoints::default(),
            operators: Logins::default(),
        }
    }

    /// The same controller that also reaches the agents of other hosts, besides the one bootstrap
    /// installs on this host.
    #[must_use]
    pub fn with_agents(self, agents: AgentEndpoints) -> Self {
        Self { agents, ..self }
    }

    /// The same controller that admits the people with these `operators` logins
    /// (`AEGIS_OPERATORS`), who use `aegis status`, `diff` and `sync`.
    #[must_use]
    pub fn with_operators(self, operators: Logins) -> Self {
        Self { operators, ..self }
    }

    /// The logins of `AEGIS_OPERATORS`.
    #[must_use]
    pub const fn operators(&self) -> &Logins {
        &self.operators
    }

    /// The agents of other hosts.
    #[must_use]
    pub const fn agents(&self) -> &AgentEndpoints {
        &self.agents
    }

    /// The dotenv text of the credentials.
    #[must_use]
    pub const fn credentials(&self) -> &Secret {
        &self.credentials
    }

    /// The value of `AEGIS_ENROLL_TAGS`: the allowed tags, comma-separated.
    #[must_use]
    pub fn enroll_tags(&self) -> String {
        self.tags.join()
    }
}

/// What `aegis bootstrap` is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrapPlan {
    host: HostName,
    sources: Sources,
    image: ImageTag,
    controller: ControllerChoice,
}

impl BootstrapPlan {
    /// Install `image` on `host`, with the `sources`; the agent only, until
    /// [`BootstrapPlan::with_controller`] says otherwise.
    #[must_use]
    pub const fn new(host: HostName, sources: Sources, image: ImageTag) -> Self {
        Self {
            host,
            sources,
            image,
            controller: ControllerChoice::Skip,
        }
    }

    /// The same plan with the `controller` choice.
    #[must_use]
    pub fn with_controller(self, controller: ControllerChoice) -> Self {
        Self { controller, ..self }
    }

    /// The host name.
    #[must_use]
    pub const fn host(&self) -> &HostName {
        &self.host
    }

    /// The repository, controller and checkout.
    #[must_use]
    pub const fn sources(&self) -> &Sources {
        &self.sources
    }

    /// The image tag.
    #[must_use]
    pub const fn image(&self) -> &ImageTag {
        &self.image
    }

    /// The controller choice.
    #[must_use]
    pub const fn controller(&self) -> &ControllerChoice {
        &self.controller
    }
}

/// The text of a file Bootstrap writes.
#[derive(Clone, PartialEq, Eq)]
pub struct FileText(String);

impl FileText {
    /// Wrap `text`.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for FileText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "FileText({} bytes)", self.0.len())
    }
}

/// What to do when the file is already there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Existing {
    /// Replace it with the new text.
    Replace,
    /// Leave it as it is.
    Keep,
}

/// A file of a stack, relative to the bootstrap directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedFile {
    path: RepoPath,
    text: FileText,
}

impl RenderedFile {
    /// The file at `path` holding `text`.
    #[must_use]
    pub const fn new(path: RepoPath, text: FileText) -> Self {
        Self { path, text }
    }

    /// Where the file goes.
    #[must_use]
    pub const fn path(&self) -> &RepoPath {
        &self.path
    }

    /// What it holds.
    #[must_use]
    pub const fn text(&self) -> &FileText {
        &self.text
    }
}

/// What writing a file did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// The file was created or its text changed.
    Changed,
    /// The file already held this text, or was kept.
    Unchanged,
}

impl Written {
    /// `Changed` when either side changed something.
    #[must_use]
    pub const fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unchanged, Self::Unchanged) => Self::Unchanged,
            _ => Self::Changed,
        }
    }
}

/// A step of the bootstrap failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BootstrapError {
    /// A value derived for a stack is invalid.
    #[error("invalid value: {0}")]
    Invalid(#[source] ValueError),
    /// The age key could not be read or generated.
    #[error("age key: {0}")]
    AgeKey(Reason),
    /// The repository could not be cloned or updated.
    #[error("checkout: {0}")]
    Checkout(Reason),
    /// The `aegis` user does not exist and was not to be created.
    #[error(
        "the user `aegis` does not exist; create it with `{CREATE_COMMAND}` or pass --create-user"
    )]
    NoAccount,
    /// The `aegis` user could not be read or created.
    #[error("the aegis user: {0}")]
    Account(Reason),
    /// The Docker socket belongs to no group the agent could join.
    #[error("the Docker socket: {0}")]
    DockerSocket(Reason),
    /// Files of an earlier install belong to another user than `aegis`.
    #[error(
        "not owned by the aegis user; run as root:{0}\nor rerun with --chown for what it may change"
    )]
    NotOwned(Fixes),
    /// The host could not be handed over to the `aegis` user.
    #[error("handing the host over to the aegis user: {0}")]
    Handover(Reason),
    /// The fleet file `aegis/aegis.toml` of the checkout could not be read.
    #[error("fleet file: {0}")]
    Fleet(Reason),
    /// A stack file could not be written.
    #[error("writing a stack file: {0}")]
    Write(Reason),
    /// The OAuth credentials could not be encrypted.
    #[error("encrypting the credentials: {0}")]
    Encrypt(Reason),
    /// The sidecar's state could not be read.
    #[error("reading the sidecar state: {0}")]
    State(Reason),
    /// Tailscale did not mint a key.
    #[error("minting a key: {0}")]
    Mint(#[source] TailnetError),
    /// Compose could not bring a stack up.
    #[error("starting a stack: {0}")]
    Run(Reason),
}

impl From<ValueError> for BootstrapError {
    fn from(error: ValueError) -> Self {
        Self::Invalid(error)
    }
}

/// The host's own files: the age key, the repository checkout and the stack files.
pub trait HostFiles {
    /// The host's age key, generated when there is none yet. A key that exists is never replaced.
    ///
    /// # Errors
    ///
    /// Returns [`BootstrapError::AgeKey`] when the key cannot be read or generated.
    fn ensure_age_key(&self) -> impl Future<Output = Result<HostKey, BootstrapError>> + Send;

    /// Clone the repository, or fetch it when it is already cloned. The checkout is read-only:
    /// nothing is ever pushed.
    ///
    /// # Errors
    ///
    /// Returns [`BootstrapError::Checkout`] when git fails.
    fn ensure_checkout(
        &self,
        repo: &RepoUrl,
    ) -> impl Future<Output = Result<(), BootstrapError>> + Send;

    /// The sidecar images the fleet file `aegis/aegis.toml` of the checkout pins, none when the
    /// checkout holds no such file.
    ///
    /// # Errors
    ///
    /// Returns [`BootstrapError::Fleet`] when the file cannot be read or is not valid.
    fn fleet_images(&self) -> impl Future<Output = Result<ImagePins, BootstrapError>> + Send;

    /// Write `file` below the bootstrap directory.
    ///
    /// # Errors
    ///
    /// Returns [`BootstrapError::Write`] when the file cannot be written.
    fn write(
        &self,
        file: &RenderedFile,
        existing: Existing,
    ) -> impl Future<Output = Result<Written, BootstrapError>> + Send;
}

/// Encrypts a secret to an age recipient.
pub trait SecretEncryptor {
    /// The SOPS-encrypted dotenv text of `plaintext`, readable only with the key of `recipient`.
    ///
    /// # Errors
    ///
    /// Returns [`BootstrapError::Encrypt`] when `sops` fails. The error never holds the plaintext.
    fn encrypt(
        &self,
        plaintext: &Secret,
        recipient: &AgeRecipient,
    ) -> impl Future<Output = Result<FileText, BootstrapError>> + Send;
}

/// Brings a stack of the bootstrap directory up.
pub trait StackRunner {
    /// Remove the containers of the stack `stack` that were created and never started, which a
    /// failed recreate leaves behind and whose names make the next `docker compose up` fail.
    /// Running, exited and paused containers are never touched.
    ///
    /// # Errors
    ///
    /// Returns [`BootstrapError::Run`] when the containers cannot be listed or removed; the
    /// error names the command that fixes it.
    fn clear_stale(
        &self,
        stack: &StackName,
    ) -> impl Future<Output = Result<(), BootstrapError>> + Send;

    /// `docker compose up -d` for the stack `stack`, with `key` as `TS_AUTHKEY` in the process
    /// environment of Compose when it is given.
    ///
    /// # Errors
    ///
    /// Returns [`BootstrapError::Run`] when Compose fails. The error never holds the key.
    fn start(
        &self,
        stack: &StackName,
        key: Option<&AuthKey>,
    ) -> impl Future<Output = Result<(), BootstrapError>> + Send;

    /// Whether every service of the stack `stack` is already running (and healthy, where it has a
    /// health check), so that bringing it up again would change nothing.
    ///
    /// # Errors
    ///
    /// Returns [`BootstrapError::Run`] when Compose cannot tell.
    fn is_running(
        &self,
        stack: &StackName,
    ) -> impl Future<Output = Result<bool, BootstrapError>> + Send;
}

/// The ports that touch the host's files: the stack files and the encryption of the credentials.
#[derive(Debug)]
pub struct HostSide<Files, Cipher> {
    files: Files,
    cipher: Cipher,
    policy: AccountPolicy,
}

impl<Files, Cipher> HostSide<Files, Cipher> {
    /// Write files through `files` and encrypt credentials with `cipher`.
    #[must_use]
    pub const fn new(files: Files, cipher: Cipher) -> Self {
        Self {
            files,
            cipher,
            policy: AccountPolicy::refusing(),
        }
    }
}

/// Who hears the bootstrap: the person watching its steps, and the log of its decisions.
#[derive(Debug)]
struct Voices<Reporter, Recorder> {
    progress: Reporter,
    events: Recorder,
}

impl<Reporter, Recorder: Events> Voices<Reporter, Recorder> {
    fn decided(&self, event: BootstrapEvent) {
        self.events.record(&Event::Bootstrap(event));
    }

    fn decided_each(&self, events: impl IntoIterator<Item = BootstrapEvent>) {
        tell_each(&self.events, events);
    }
}

fn tell_each<Recorder: Events>(
    recorder: &Recorder,
    events: impl IntoIterator<Item = BootstrapEvent>,
) {
    for event in events {
        recorder.record(&Event::Bootstrap(event));
    }
}

/// The use case: install the agent, and the controller when asked, from the images.
#[derive(Debug)]
pub struct Bootstrap<Files, Cipher, Keys, Runner, Reporter = Silent, Recorder = Quiet> {
    host: HostSide<Files, Cipher>,
    keys: Keys,
    runner: Runner,
    voices: Voices<Reporter, Recorder>,
}

impl<Files, Cipher, Keys, Runner> Bootstrap<Files, Cipher, Keys, Runner> {
    /// A bootstrap built on the given ports, which says nothing about its steps or decisions.
    #[must_use]
    pub const fn new(host: HostSide<Files, Cipher>, keys: Keys, runner: Runner) -> Self {
        Self {
            host,
            keys,
            runner,
            voices: Voices {
                progress: Silent,
                events: Quiet,
            },
        }
    }
}

impl<Files, Cipher, Keys, Runner, Recorder>
    Bootstrap<Files, Cipher, Keys, Runner, Silent, Recorder>
{
    /// Tell `progress` when each step begins and ends.
    #[must_use]
    pub fn with_progress<Reporter: Progress>(
        self,
        progress: Reporter,
    ) -> Bootstrap<Files, Cipher, Keys, Runner, Reporter, Recorder> {
        Bootstrap {
            host: self.host,
            keys: self.keys,
            runner: self.runner,
            voices: Voices {
                progress,
                events: self.voices.events,
            },
        }
    }
}

impl<Files, Cipher, Keys, Runner, Reporter, Recorder>
    Bootstrap<Files, Cipher, Keys, Runner, Reporter, Recorder>
{
    /// Report each decision of the bootstrap to `events`.
    #[must_use]
    pub fn with_events<Next: Events>(
        self,
        events: Next,
    ) -> Bootstrap<Files, Cipher, Keys, Runner, Reporter, Next> {
        Bootstrap {
            host: self.host,
            keys: self.keys,
            runner: self.runner,
            voices: Voices {
                progress: self.voices.progress,
                events,
            },
        }
    }
}

impl<Files, Cipher, Keys, Runner, Reporter, Recorder>
    Bootstrap<Files, Cipher, Keys, Runner, Reporter, Recorder>
where
    Files: HostFiles + HostAccount + Sync,
    Cipher: SecretEncryptor + Sync,
    Keys: NodeKeys + Sync,
    Runner: StackRunner + Sync,
    Reporter: Progress + Sync,
    Recorder: Events + Sync,
{
    /// Install what `plan` asks for. Running it again changes nothing that already exists: the age
    /// key, the sidecar's node and the encrypted credentials are reused.
    ///
    /// The sidecars run the images the fleet file `aegis/aegis.toml` of the checkout pins, read as
    /// the checkout stands when the bootstrap starts: a host that has no checkout yet renders the
    /// built-in images, so the fetch below never waits for the rendering.
    ///
    /// The slow, independent steps overlap: the checkout is fetched while every stack writes its
    /// files, reads its node and checks whether it is running. The stacks that need it are started
    /// afterwards, one at a time in stack order, and only once the checkout succeeded.
    ///
    /// # Errors
    ///
    /// Returns the [`BootstrapError`] of the first step that fails: the checkout's, then the
    /// first stack's in stack order. Every overlapping step runs to completion first.
    pub async fn run(&self, plan: &BootstrapPlan) -> Result<BootstrapReport, BootstrapError> {
        let account = self.settle_account().await?;
        let key = announced(
            &self.voices.progress,
            Step::AgeKey,
            self.host.files.ensure_age_key(),
        )
        .await?;
        let identity = HostIdentity::new(key.clone(), account);
        let images = SidecarImages::of(self.host.files.fleet_images().await?);
        let stacks = render::stacks(plan, &images, &identity)?;
        let fetching = self.host.files.ensure_checkout(plan.sources().repo());
        let checkout = announced(&self.voices.progress, Step::Checkout, fetching);
        let (fetched, prepared) = join(checkout, prepare_all(self, stacks, &key)).await;
        fetched?;
        let prepared = prepared?;
        self.host.files.hand_over(identity.account()).await?;
        let outcomes = start_all(self, prepared).await?;
        Ok(BootstrapReport::new(key.recipient().clone(), outcomes))
    }

    /// Write the files of `stack`, read its node and find out whether it needs starting.
    async fn prepare(
        &self,
        stack: &RenderedStack,
        key: &HostKey,
    ) -> Result<Prepared, BootstrapError> {
        let name = stack.name();
        let writing = write_files(&self.host, stack, key);
        let files = announced(&self.voices.progress, Step::Files(name.clone()), writing).await?;
        let seat = NodeSeat::new(
            stack.project().clone(),
            stack.role(),
            stack.images().clone(),
        );
        let minting = self.keys.key_for(&seat);
        let node = announced(&self.voices.progress, Step::NodeKey(name.clone()), minting).await?;
        let joined = node
            .as_ref()
            .map_or(Joined::ExistingNode, |_| Joined::NewNode);
        let outcome = StackOutcome::new(name.clone(), joined, files);
        self.decide_start(outcome, node).await
    }

    /// Report the prepared stack, and whether it is already running, so it needs no start.
    async fn decide_start(
        &self,
        outcome: StackOutcome,
        node: Option<AuthKey>,
    ) -> Result<Prepared, BootstrapError> {
        self.voices.decided(outcome.prepared());
        let settled = self.settled(&outcome).await?;
        let skipped = settled.then(|| outcome.stack().clone());
        let event = skipped.map(|stack| BootstrapEvent::StartSkipped { stack });
        self.voices.decided_each(event);
        Ok(Prepared::new(
            outcome,
            (!settled).then_some(Start::new(node)),
        ))
    }

    async fn start_if_needed(&self, item: &Prepared) -> Result<(), BootstrapError> {
        match &item.start {
            Some(start) => self.bring_up(item.outcome.stack(), start.0.as_ref()).await,
            None => Ok(()),
        }
    }

    async fn bring_up(
        &self,
        name: &StackName,
        key: Option<&AuthKey>,
    ) -> Result<(), BootstrapError> {
        self.runner.clear_stale(name).await?;
        let starting = self.runner.start(name, key);
        announced(&self.voices.progress, Step::Start(name.clone()), starting).await?;
        self.voices.decided(BootstrapEvent::Started {
            stack: name.clone(),
        });
        Ok(())
    }

    async fn running(
        &self,
        name: &StackName,
        checking: impl Future<Output = Result<bool, BootstrapError>> + Send,
    ) -> Result<bool, BootstrapError> {
        announced(&self.voices.progress, Step::Running(name.clone()), checking).await
    }

    async fn settled(&self, outcome: &StackOutcome) -> Result<bool, BootstrapError> {
        let name = outcome.stack();
        let checking = self.runner.is_running(name);
        match outcome.is_noop().then_some(()) {
            None => Ok(false),
            Some(()) => self.running(name, checking).await,
        }
    }
}

/// A stack with its files written, ready to be started when `start` says so.
struct Prepared {
    outcome: StackOutcome,
    start: Option<Start>,
}

impl Prepared {
    const fn new(outcome: StackOutcome, start: Option<Start>) -> Self {
        Self { outcome, start }
    }
}

/// The node key a stack that needs starting is started with, when it minted one.
struct Start(Option<AuthKey>);

impl Start {
    const fn new(key: Option<AuthKey>) -> Self {
        Self(key)
    }
}

/// Start the prepared stacks that need it, in order, and stop at the first failure.
async fn start_all<Files, Cipher, Keys, Runner, Reporter, Recorder>(
    bootstrap: &Bootstrap<Files, Cipher, Keys, Runner, Reporter, Recorder>,
    prepared: Vec<Prepared>,
) -> Result<Outcomes, BootstrapError>
where
    Files: HostFiles + HostAccount + Sync,
    Cipher: SecretEncryptor + Sync,
    Keys: NodeKeys + Sync,
    Runner: StackRunner + Sync,
    Reporter: Progress + Sync,
    Recorder: Events + Sync,
{
    let mut outcomes = Outcomes::default();
    for item in prepared {
        bootstrap.start_if_needed(&item).await?;
        outcomes.push(item.outcome);
    }
    Ok(outcomes)
}

/// Prepare every stack at once. All of them run to completion, and the first error in stack
/// order is the one returned.
async fn prepare_all<Files, Cipher, Keys, Runner, Reporter, Recorder>(
    bootstrap: &Bootstrap<Files, Cipher, Keys, Runner, Reporter, Recorder>,
    stacks: Stacks,
    key: &HostKey,
) -> Result<Vec<Prepared>, BootstrapError>
where
    Files: HostFiles + HostAccount + Sync,
    Cipher: SecretEncryptor + Sync,
    Keys: NodeKeys + Sync,
    Runner: StackRunner + Sync,
    Reporter: Progress + Sync,
    Recorder: Events + Sync,
{
    let stacks: Vec<RenderedStack> = stacks.into_iter().collect();
    let preparing = stacks.iter().map(|stack| bootstrap.prepare(stack, key));
    join_all(preparing).await.into_iter().collect()
}

async fn write_files<Files: HostFiles + Sync, Cipher: SecretEncryptor + Sync>(
    host: &HostSide<Files, Cipher>,
    stack: &RenderedStack,
    key: &HostKey,
) -> Result<Written, BootstrapError> {
    let mut result = Written::Unchanged;
    for file in stack.files() {
        let text = text_of(host, file, key).await?;
        let rendered = RenderedFile::new(file.path().clone(), text);
        let written = host.files.write(&rendered, file.existing()).await?;
        result = result.merge(written);
    }
    Ok(result)
}

async fn text_of<Files: Sync, Cipher: SecretEncryptor + Sync>(
    host: &HostSide<Files, Cipher>,
    file: &PlannedFile,
    key: &HostKey,
) -> Result<FileText, BootstrapError> {
    match file.content() {
        Content::Plain(text) => Ok(text.clone()),
        Content::Encrypted(secret) => host.cipher.encrypt(secret, key.recipient()).await,
    }
}
