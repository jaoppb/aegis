//! `aegis install`: the one-time installation of the agent and the controller on a host.
//!
//! This module holds the values the command takes, the ports it needs and the use case that
//! drives them; it does no IO.

use std::fmt;
use std::future::Future;

use aegis_domain::{
    HostName, HostPath, ImagePins, Logins, RepoPath, Secret, StackName, TailnetTags, ValueError,
};

mod account;
mod daemon;
mod report;
mod run;

pub use account::{
    ACCOUNT_NAME, AccountPolicy, AgentAccount, CONTAINER_HOME, CREATE_COMMAND, CreateUser, Fix,
    Fixes, Handover, HostAccount, HostIdentity, STATE_ROOT,
};
pub use daemon::{HostVariables, RootlessDaemon};
pub use report::{InstallReport, Joined, Outcomes, StackOutcome};
pub use run::Install;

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

/// The hosts whose plain `http` never leaves the machine.
const LOOPBACK_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];

/// Whether `value` is an `http` URL of a loopback host: the host is followed by nothing, a port
/// or a path.
fn is_loopback_http(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("http://") else {
        return false;
    };
    LOOPBACK_HOSTS.iter().any(|host| {
        rest.strip_prefix(host)
            .is_some_and(|after| after.is_empty() || after.starts_with([':', '/']))
    })
}

/// A URL of the controller: `https`, since the controller serves TLS with the tailnet
/// certificate of its full `MagicDNS` name and a plain request only gets a redirect. `http` is
/// accepted for a loopback host only, which a port forward or a test uses.
fn validate_controller_url(value: &str) -> Result<(), ValueError> {
    if !value.starts_with("https://") && !is_loopback_http(value) {
        return Err(ValueError::NotHttps);
    }
    validate_url_text(value)
}

/// A URL of an agent: `https`, since agents serve TLS with the tailnet certificate of their full
/// `MagicDNS` name and a plain request only gets a redirect. `http` is accepted for a loopback
/// host only, which a port forward or a test uses.
fn validate_agent_url(value: &str) -> Result<(), ValueError> {
    if !value.starts_with("https://") && !is_loopback_http(value) {
        return Err(ValueError::AgentNotHttps);
    }
    validate_url_text(value)
}

fn validate_url_text(value: &str) -> Result<(), ValueError> {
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
    validate_agent_url
);

/// The tailnet domain (`<tailnet>.ts.net`) of a `https://<node>.<tailnet>.ts.net[:port][/path]`
/// URL.
fn tailnet_of(url: &str) -> Result<&str, ValueError> {
    let rest = url.strip_prefix("https://").ok_or(ValueError::NoTailnet)?;
    let end = rest.find([':', '/']).unwrap_or(rest.len());
    let host = rest.get(..end).unwrap_or_default();
    let (node, tailnet) = host.split_once('.').ok_or(ValueError::NoTailnet)?;
    let named = tailnet
        .strip_suffix(".ts.net")
        .is_some_and(|name| !name.is_empty());
    (!node.is_empty() && named)
        .then_some(tailnet)
        .ok_or(ValueError::NoTailnet)
}

impl ControllerUrl {
    /// The tailnet domain, such as `tail1234.ts.net`, that the full `MagicDNS` name of this URL
    /// belongs to: every node of the tailnet, the agents included, is named under it.
    ///
    /// # Errors
    ///
    /// [`ValueError::NoTailnet`] when the host is not a `<node>.<tailnet>.ts.net` name.
    pub fn tailnet(&self) -> Result<&str, ValueError> {
        tailnet_of(&self.0)
    }
}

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
    places: Places,
    ssh_key_dir: Option<HostPath>,
}

/// The two directories of the agent on the host: the checkout it deploys from and the state it
/// keeps outside it, which holds its rollback markers.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Places {
    checkout: HostPath,
    state: HostPath,
}

/// The agent's state directory when `--state` does not say.
const DEFAULT_STATE: &str = "/var/lib/aegis/state";

impl Sources {
    /// The `repo` cloned into `checkout`, and the `controller` the agent reports to.
    /// The state directory is `/var/lib/aegis/state` until [`Sources::with_state`] says otherwise.
    #[must_use]
    pub fn new(repo: RepoUrl, controller: ControllerUrl, checkout: HostPath) -> Self {
        let state = HostPath::new(DEFAULT_STATE).unwrap_or_else(|_| checkout.clone());
        Self {
            repo,
            controller,
            places: Places { checkout, state },
            ssh_key_dir: None,
        }
    }

    /// The same sources whose agent keeps its state, such as its rollback markers, in `state`.
    #[must_use]
    pub fn with_state(self, state: HostPath) -> Self {
        let checkout = self.places.checkout.clone();
        Self {
            places: Places { checkout, state },
            ..self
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
        &self.places.checkout
    }

    /// The absolute path of the agent's state directory.
    #[must_use]
    pub const fn state(&self) -> &HostPath {
        &self.places.state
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

    /// The same controller with other OAuth `credentials`.
    #[must_use]
    pub fn with_credentials(self, credentials: Secret) -> Self {
        Self {
            credentials,
            ..self
        }
    }

    /// The same controller that also reaches the agents of other hosts, besides the one install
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

/// What `aegis install` is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPlan {
    host: HostName,
    sources: Sources,
    image: ImageTag,
    controller: ControllerChoice,
}

impl InstallPlan {
    /// Install `image` on `host`, with the `sources`; the agent only, until
    /// [`InstallPlan::with_controller`] says otherwise.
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

/// The text of a file Install writes.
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

/// A file of a stack, relative to the install directory.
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

/// A step of the install failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InstallError {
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

impl From<ValueError> for InstallError {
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
    /// Returns [`InstallError::AgeKey`] when the key cannot be read or generated.
    fn ensure_age_key(&self) -> impl Future<Output = Result<HostKey, InstallError>> + Send;

    /// Clone the repository, or fetch it when it is already cloned. The checkout is read-only:
    /// nothing is ever pushed.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::Checkout`] when git fails.
    fn ensure_checkout(
        &self,
        repo: &RepoUrl,
    ) -> impl Future<Output = Result<(), InstallError>> + Send;

    /// The sidecar images the fleet file `aegis/aegis.toml` of the checkout pins, none when the
    /// checkout holds no such file.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::Fleet`] when the file cannot be read or is not valid.
    fn fleet_images(&self) -> impl Future<Output = Result<ImagePins, InstallError>> + Send;

    /// Write `file` below the install directory.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::Write`] when the file cannot be written.
    fn write(
        &self,
        file: &RenderedFile,
        existing: Existing,
    ) -> impl Future<Output = Result<Written, InstallError>> + Send;
}

/// Encrypts a secret to an age recipient.
pub trait SecretEncryptor {
    /// The SOPS-encrypted dotenv text of `plaintext`, readable only with the key of `recipient`.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::Encrypt`] when `sops` fails. The error never holds the plaintext.
    fn encrypt(
        &self,
        plaintext: &Secret,
        recipient: &AgeRecipient,
    ) -> impl Future<Output = Result<FileText, InstallError>> + Send;
}

/// Brings a stack of the install directory up.
pub trait StackRunner {
    /// Remove the containers of the stack `stack` that were created and never started, which a
    /// failed recreate leaves behind and whose names make the next `docker compose up` fail.
    /// Running, exited and paused containers are never touched.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::Run`] when the containers cannot be listed or removed; the
    /// error names the command that fixes it.
    fn clear_stale(
        &self,
        stack: &StackName,
    ) -> impl Future<Output = Result<(), InstallError>> + Send;

    /// `docker compose up -d` for the stack `stack`, with `key` as `TS_AUTHKEY` in the process
    /// environment of Compose when it is given.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::Run`] when Compose fails. The error never holds the key.
    fn start(
        &self,
        stack: &StackName,
        key: Option<&AuthKey>,
    ) -> impl Future<Output = Result<(), InstallError>> + Send;

    /// Whether every service of the stack `stack` is already running (and healthy, where it has a
    /// health check), so that bringing it up again would change nothing.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::Run`] when Compose cannot tell.
    fn is_running(
        &self,
        stack: &StackName,
    ) -> impl Future<Output = Result<bool, InstallError>> + Send;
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
