//! Tailnet enrolment: the ports for minting node keys and deleting nodes, and the rule that a key
//! is minted only for a sidecar that has no state yet.

use std::fmt;
use std::future::Future;

use aegis_domain::{AegisRole, HostName, TailnetTag, TailnetTags, ValueError};

use crate::source::Reason;

/// A Tailscale auth key. It is a secret: it has no `Display`, and its `Debug` hides the value.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthKey(String);

impl AuthKey {
    /// Wrap the key text Tailscale returned.
    #[must_use]
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    /// The key text, for the one place that hands it to a sidecar.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AuthKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AuthKey(<redacted>)")
    }
}

/// The identifier Tailscale gives a device. It is restricted to letters, digits and `-`, so it can
/// never alter the path of an API call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceId(String);

const fn is_id_char(candidate: char) -> bool {
    candidate.is_ascii_alphanumeric() || candidate == '-'
}

fn validate_id(value: &str) -> Result<(), ValueError> {
    if value.is_empty() {
        return Err(ValueError::Empty);
    }
    let forbidden = value.chars().find(|candidate| !is_id_char(*candidate));
    forbidden.map_or(Ok(()), |found| Err(ValueError::ForbiddenChar(found)))
}

impl DeviceId {
    /// Validate `value` and wrap it.
    ///
    /// # Errors
    ///
    /// Returns a [`ValueError`] when `value` is empty or holds a character other than an ASCII
    /// letter, a digit or `-`.
    pub fn new(value: impl Into<String>) -> Result<Self, ValueError> {
        let value = value.into();
        validate_id(&value)?;
        Ok(Self(value))
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A device to delete: named by its Tailscale ID, or by the hostname of its node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceRef {
    /// The device with this ID.
    Identifier(DeviceId),
    /// The one device with this hostname.
    Hostname(HostName),
}

/// Why a call to the Tailscale API failed, as a closed kind. It is read from the HTTP status and
/// the step of the call, never carried as the text Tailscale answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TailnetCause {
    /// The OAuth client may not put the requested tag on a node: check `tagOwners`.
    #[error("the OAuth client may not use that tag")]
    TagDenied,
    /// The OAuth client lacks a scope the call needs.
    #[error("the OAuth client lacks a scope the call needs")]
    ScopeMissing,
    /// The OAuth credentials were rejected or have expired.
    #[error("the OAuth credentials were rejected")]
    CredentialsRejected,
    /// Tailscale's own rate limit was reached.
    #[error("Tailscale's rate limit was reached")]
    RateLimited,
    /// Tailscale could not be reached or failed.
    #[error("Tailscale is unavailable")]
    Unavailable,
    /// Tailscale refused the call for a reason that fits none of the above.
    #[error("Tailscale refused the call")]
    Other,
}

/// A call to the Tailscale API did not succeed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TailnetError {
    /// Tailscale refused the call for a cause that is known. Nothing it said is kept.
    #[error("tailscale call failed: {0}")]
    Refused(TailnetCause),
    /// The base URL would send the OAuth secret over an unprotected connection.
    #[error("the API URL must be https or loopback")]
    InsecureBase,
    /// No device matches.
    #[error("no such device")]
    NoSuchDevice,
    /// A hostname matches more than one device, so nothing was deleted.
    #[error("the hostname matches several devices")]
    AmbiguousHostname,
    /// Tailscale refused the request, for example because the OAuth client lacks a scope.
    #[error("tailscale refused the request: {0}")]
    Rejected(Reason),
    /// The call could not be made or its answer could not be read.
    #[error("tailscale call failed: {0}")]
    Unavailable(Reason),
}

impl TailnetError {
    /// The cause of the failure as a closed kind; [`TailnetCause::Other`] when it fits none.
    #[must_use]
    pub const fn cause(&self) -> TailnetCause {
        match self {
            Self::Refused(cause) => *cause,
            Self::Unavailable(_) => TailnetCause::Unavailable,
            Self::InsecureBase
            | Self::NoSuchDevice
            | Self::AmbiguousHostname
            | Self::Rejected(_) => TailnetCause::Other,
        }
    }
}

/// The Tailscale API: mints single-use, pre-authorized, non-ephemeral, tagged auth keys.
pub trait KeyMinter {
    /// A new auth key that tags its node with `tags`.
    ///
    /// # Errors
    ///
    /// Returns a [`TailnetError`] when Tailscale refuses (it refuses an empty `tags`) or cannot be
    /// reached. The minter does not judge which tags are acceptable: [`Enrollment`] does.
    fn mint(
        &self,
        tags: &TailnetTags,
    ) -> impl Future<Output = Result<AuthKey, TailnetError>> + Send;
}

/// The Tailscale API: removes nodes from the tailnet.
pub trait NodeRemover {
    /// Delete the device `node`.
    ///
    /// # Errors
    ///
    /// Returns [`TailnetError::NoSuchDevice`] when nothing matches,
    /// [`TailnetError::AmbiguousHostname`] when a hostname matches several devices, and another
    /// [`TailnetError`] when Tailscale refuses or cannot be reached.
    fn remove(&self, node: &DeviceRef) -> impl Future<Output = Result<(), TailnetError>> + Send;
}

/// Whether a sidecar's state volume holds a node identity yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateVolume {
    /// Nothing is stored: the node has never joined the tailnet.
    Empty,
    /// A node identity is stored, so a restart reuses it.
    Populated,
}

/// What [`Enrollment::enroll`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Enrolled {
    /// The sidecar had no state, so this key was minted for it.
    Minted(AuthKey),
    /// The sidecar already has state: no key was minted and Tailscale was not called.
    AlreadyEnrolled,
}

/// Why the tags a stack asks for cannot be put on a node.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TagError {
    /// No tag was given, and Tailscale needs a tag to own the node.
    #[error("a node needs at least one tag")]
    Empty,
    /// The tag is one of Aegis's own role tags, which the API authorizer trusts.
    #[error("{0} is reserved for Aegis itself")]
    Reserved(TailnetTag),
    /// The operator did not allow this tag for stack nodes.
    #[error("{0} is not allowed for stack nodes")]
    NotAllowed(TailnetTag),
}

fn check_tags(tags: &TailnetTags) -> Result<(), TagError> {
    if tags.is_empty() {
        return Err(TagError::Empty);
    }
    let claimed = tags.iter().find(|tag| AegisRole::is_role_tag(tag));
    claimed.map_or(Ok(()), |tag| Err(TagError::Reserved(tag.clone())))
}

/// Enrolment did not complete.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EnrollError {
    /// The node's tags are not acceptable, so nothing was read or minted.
    #[error("cannot tag the node: {0}")]
    Tags(#[source] TagError),
    /// Minting the key failed.
    #[error("cannot mint a key: {0}")]
    Mint(#[source] TailnetError),
    /// The name of the tailnet could not be discovered.
    #[error("cannot discover the tailnet: {0}")]
    Tailnet(#[source] TailnetError),
    /// The controller could not be asked, or refused, so nothing was enrolled.
    #[error("the controller failed: {0}")]
    Controller(Reason),
}

/// Mints a key for a node only while its sidecar has no state, so restarts never create nodes.
#[derive(Debug)]
pub struct Enrollment<Minter> {
    minter: Minter,
}

impl<Minter> Enrollment<Minter> {
    /// An enrolment that mints keys with `minter`.
    #[must_use]
    pub const fn new(minter: Minter) -> Self {
        Self { minter }
    }
}

impl<Minter: KeyMinter + Sync> Enrollment<Minter> {
    /// Mint a key tagged `tags` for a node whose sidecar state volume is `state`, unless it
    /// already has state.
    ///
    /// # Errors
    ///
    /// Returns [`EnrollError::Tags`] when `tags` is empty or names an Aegis role tag (a stack
    /// must not enrol a node as the controller or an agent), and [`EnrollError::Mint`] when the
    /// key cannot be minted.
    pub async fn enroll(
        &self,
        tags: &TailnetTags,
        state: StateVolume,
    ) -> Result<Enrolled, EnrollError> {
        check_tags(tags).map_err(EnrollError::Tags)?;
        self.enroll_tagged(tags, state)
            .await
            .map_err(EnrollError::Mint)
    }

    /// The same enrolment without the tag check, for the nodes of Aegis itself, whose role tags
    /// a stack may not claim. There is still one minting path: only a sidecar with no state mints.
    pub(crate) async fn enroll_tagged(
        &self,
        tags: &TailnetTags,
        state: StateVolume,
    ) -> Result<Enrolled, TailnetError> {
        match state {
            StateVolume::Populated => Ok(Enrolled::AlreadyEnrolled),
            StateVolume::Empty => self.mint_key(tags).await,
        }
    }

    async fn mint_key(&self, tags: &TailnetTags) -> Result<Enrolled, TailnetError> {
        let key = self.minter.mint(tags).await?;
        Ok(Enrolled::Minted(key))
    }
}
