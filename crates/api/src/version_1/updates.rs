//! The updates resource: what the controller found when it last looked at the registries for
//! newer images, read with `GET /v1/updates`.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The route of the image updates the controller found, served to operators.
///
/// `GET` answers an [`UpdatesStatus`]: `200` always (before the first look it lists nothing and
/// has no age), `403` when the caller is not an operator and `503` when the whois lookup failed.
pub const UPDATES_PATH: &str = "/v1/updates";

/// What came of looking at one service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpdateKind {
    /// The policy is `manual`, so no registry was asked.
    Manual,
    /// The service is built from the repository.
    Built,
    /// A sidecar image no file pins: the one Aegis ships with, never checked and never bumped.
    BuiltIn,
    /// The image cannot be checked; the detail says why.
    Skipped,
    /// Nothing newer exists.
    UpToDate,
    /// A newer tag exists; the detail is the tag.
    NewerTag,
    /// The tag points at another digest than the pinned one; the detail is the new digest.
    DigestChanged,
    /// The image pins no digest; the detail is what its tag points at now.
    Unpinned,
    /// The registry could not answer; the detail says why.
    Failed,
}

/// Which service of which stack of which host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UpdateSite {
    host: String,
    stack: String,
    service: String,
}

impl UpdateSite {
    /// The `service` of `stack` on `host`.
    #[must_use]
    pub fn new<Text: Into<String>>(host: Text, stack: Text, service: Text) -> Self {
        Self {
            host: host.into(),
            stack: stack.into(),
            service: service.into(),
        }
    }

    /// The host.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The stack.
    #[must_use]
    pub fn stack(&self) -> &str {
        &self.stack
    }

    /// The service.
    #[must_use]
    pub fn service(&self) -> &str {
        &self.service
    }
}

/// The verdict on one service and its detail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UpdateOutcome {
    kind: UpdateKind,
    detail: Option<String>,
}

impl UpdateOutcome {
    /// An outcome of `kind` with no detail.
    #[must_use]
    pub const fn new(kind: UpdateKind) -> Self {
        Self { kind, detail: None }
    }

    /// The same outcome with `detail`.
    #[must_use]
    pub fn with_detail<Text: Into<String>>(self, detail: Text) -> Self {
        Self {
            detail: Some(detail.into()),
            ..self
        }
    }

    /// What was found.
    #[must_use]
    pub const fn kind(&self) -> UpdateKind {
        self.kind
    }

    /// The tag, digest or reason the kind comes with.
    #[must_use]
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }
}

/// What the controller found for one service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ServiceUpdate {
    site: UpdateSite,
    image: Option<String>,
    outcome: UpdateOutcome,
}

impl ServiceUpdate {
    /// The `outcome` for the service at `site` that names `image`, when it names one.
    #[must_use]
    pub const fn new(site: UpdateSite, image: Option<String>, outcome: UpdateOutcome) -> Self {
        Self {
            site,
            image,
            outcome,
        }
    }

    /// Where the service is.
    #[must_use]
    pub const fn site(&self) -> &UpdateSite {
        &self.site
    }

    /// The image reference the service names.
    #[must_use]
    pub fn image(&self) -> Option<&str> {
        self.image.as_deref()
    }

    /// What was found.
    #[must_use]
    pub const fn outcome(&self) -> &UpdateOutcome {
        &self.outcome
    }
}

/// The file that holds a sidecar pin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PinHome {
    /// The fleet file `aegis/aegis.toml`.
    Fleet,
    /// The `aegis.toml` of a stack of a host.
    Stack {
        /// The host.
        host: String,
        /// The stack.
        stack: String,
    },
}

/// A sidecar Aegis adds to a stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PinSidecar {
    /// The tailscale node.
    Tailscale,
    /// The reverse proxy.
    Caddy,
}

/// Which sidecar, pinned in which file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PinSite {
    home: PinHome,
    sidecar: PinSidecar,
}

impl PinSite {
    /// The pin of `sidecar` in `home`.
    #[must_use]
    pub const fn new(home: PinHome, sidecar: PinSidecar) -> Self {
        Self { home, sidecar }
    }

    /// The file that holds the pin.
    #[must_use]
    pub const fn home(&self) -> &PinHome {
        &self.home
    }

    /// The sidecar.
    #[must_use]
    pub const fn sidecar(&self) -> PinSidecar {
        self.sidecar
    }
}

/// What the controller found for one sidecar image: the current pin, the newest candidate (the
/// `detail` of a `newer_tag` or `digest_changed` outcome) and the policy that governs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PinUpdate {
    site: PinSite,
    image: String,
    policy: String,
    outcome: UpdateOutcome,
}

impl PinUpdate {
    /// The `outcome` for the pin at `site` that names `image`, under the policy `manual` until
    /// [`PinUpdate::with_policy`] says another.
    #[must_use]
    pub fn new<Text: Into<String>>(site: PinSite, image: Text, outcome: UpdateOutcome) -> Self {
        Self {
            site,
            image: image.into(),
            policy: "manual".to_owned(),
            outcome,
        }
    }

    /// The same pin kept current under `policy`.
    #[must_use]
    pub fn with_policy<Text: Into<String>>(self, policy: Text) -> Self {
        Self {
            policy: policy.into(),
            ..self
        }
    }

    /// Which sidecar, pinned where.
    #[must_use]
    pub const fn site(&self) -> &PinSite {
        &self.site
    }

    /// The image the pin names (the built-in image for a `built_in` outcome).
    #[must_use]
    pub fn image(&self) -> &str {
        &self.image
    }

    /// The policy that governs the pin: `manual`, `patch`, `minor`, `major` or `range <range>`.
    #[must_use]
    pub fn policy(&self) -> &str {
        &self.policy
    }

    /// What was found.
    #[must_use]
    pub const fn outcome(&self) -> &UpdateOutcome {
        &self.outcome
    }
}

/// What came of putting the newer images of one stack into git.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BumpKind {
    /// A pull request is open and waits for a person; the detail is its address.
    Proposed,
    /// A pull request is open and merges itself once the repository's checks pass; the detail is
    /// its address.
    Merging,
    /// A pull request was opened and merged at once; the detail is its address.
    Merged,
    /// The bump did not reach git; the detail says why.
    CommitFailed,
}

/// The bump of one stack of one host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct StackBumped {
    host: String,
    stack: String,
    kind: BumpKind,
    detail: String,
}

impl StackBumped {
    /// The bump of `stack` on `host` that came to `kind`, with no detail yet.
    #[must_use]
    pub fn new<Text: Into<String>>(host: Text, stack: Text, kind: BumpKind) -> Self {
        Self {
            host: host.into(),
            stack: stack.into(),
            kind,
            detail: String::new(),
        }
    }

    /// The same bump with `detail`: the address of the pull request or the reason of a failure.
    #[must_use]
    pub fn with_detail<Text: Into<String>>(self, detail: Text) -> Self {
        Self {
            detail: detail.into(),
            ..self
        }
    }

    /// The host.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The stack.
    #[must_use]
    pub fn stack(&self) -> &str {
        &self.stack
    }

    /// What came of it.
    #[must_use]
    pub const fn kind(&self) -> BumpKind {
        self.kind
    }

    /// The address of the pull request, or the reason of a failure.
    #[must_use]
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

/// The updates of the last look, how long ago it was and what was put into git.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UpdatesStatus {
    seconds_ago: Option<u64>,
    services: Vec<ServiceUpdate>,
    #[serde(default)]
    bumps: Vec<StackBumped>,
    #[serde(default)]
    pins: Vec<PinUpdate>,
}

impl UpdatesStatus {
    /// The services found `seconds_ago` seconds ago.
    #[must_use]
    pub const fn new(seconds_ago: u64, services: Vec<ServiceUpdate>) -> Self {
        Self {
            seconds_ago: Some(seconds_ago),
            services,
            bumps: Vec::new(),
            pins: Vec::new(),
        }
    }

    /// The same status with what was found for the sidecar images.
    #[must_use]
    pub fn with_pins(self, pins: Vec<PinUpdate>) -> Self {
        Self { pins, ..self }
    }

    /// The same status with the stacks whose newer images were put into git.
    #[must_use]
    pub fn with_bumps(self, bumps: Vec<StackBumped>) -> Self {
        Self { bumps, ..self }
    }

    /// The status before the controller has looked at all.
    #[must_use]
    pub const fn not_yet() -> Self {
        Self {
            seconds_ago: None,
            services: Vec::new(),
            bumps: Vec::new(),
            pins: Vec::new(),
        }
    }

    /// How many seconds ago the controller looked, or `None` when it has not yet.
    #[must_use]
    pub const fn seconds_ago(&self) -> Option<u64> {
        self.seconds_ago
    }

    /// What was found, in host, stack and service order.
    #[must_use]
    pub fn services(&self) -> &[ServiceUpdate] {
        &self.services
    }

    /// What was put into git, in host and stack order.
    #[must_use]
    pub fn bumps(&self) -> &[StackBumped] {
        &self.bumps
    }

    /// What was found for the sidecar images: the fleet file first, then host and stack order. An
    /// older controller sends none.
    #[must_use]
    pub fn pins(&self) -> &[PinUpdate] {
        &self.pins
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_without_pins_from_an_older_controller_reads_as_having_none() {
        let older = r#"{"seconds_ago":1,"services":[]}"#;
        let status: UpdatesStatus = serde_json::from_str(older).unwrap();
        assert_eq!(status.pins(), []);
    }

    #[test]
    fn fields_a_newer_controller_adds_to_the_updates_are_ignored() {
        let newer = r#"{"seconds_ago":1,"extra":1,"services":[{"site":{"host":"h","stack":"web","service":"app","extra":1},"image":"nginx:1","extra":1,"outcome":{"kind":"up_to_date","detail":null,"extra":1}}],"pins":[{"site":{"home":{"stack":{"host":"h","stack":"web","extra":1}},"sidecar":"caddy","extra":1},"image":"caddy:2","policy":"manual","outcome":{"kind":"built_in","detail":null},"extra":1}]}"#;
        let status: UpdatesStatus = serde_json::from_str(newer).unwrap();
        assert_eq!(status.services().len(), 1);
        assert_eq!(status.pins().len(), 1);
    }

    #[test]
    fn a_pin_home_this_client_does_not_know_is_still_refused() {
        let newer = r#"{"home":"elsewhere","sidecar":"caddy"}"#;
        assert!(serde_json::from_str::<PinSite>(newer).is_err());
    }

    #[test]
    fn a_pin_round_trips_with_its_home_policy_and_outcome() {
        let home = PinHome::Stack {
            host: "h".to_owned(),
            stack: "web".to_owned(),
        };
        let outcome = UpdateOutcome::new(UpdateKind::NewerTag).with_detail("v2");
        let pin = PinUpdate::new(
            PinSite::new(home, PinSidecar::Caddy),
            "caddy:2.0.0",
            outcome,
        )
        .with_policy("minor");
        let status = UpdatesStatus::new(1, vec![]).with_pins(vec![pin]);
        let text = serde_json::to_string(&status).unwrap();
        assert!(text.contains(r#""home":{"stack":{"host":"h","stack":"web"}}"#));
        assert_eq!(
            serde_json::from_str::<UpdatesStatus>(&text).unwrap(),
            status
        );
    }
}
