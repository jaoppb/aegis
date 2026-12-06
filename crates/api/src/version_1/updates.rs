//! The updates resource: what the controller found when it last looked at the registries for
//! newer images, read with `GET /v1/updates`.

use serde::{Deserialize, Serialize};

/// The route of the image updates the controller found, served to operators.
///
/// `GET` answers an [`UpdatesStatus`]: `200` always (before the first look it lists nothing and
/// has no age), `403` when the caller is not an operator and `503` when the whois lookup failed.
pub const UPDATES_PATH: &str = "/v1/updates";

/// What came of looking at one service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateKind {
    /// The policy is `manual`, so no registry was asked.
    Manual,
    /// The service is built from the repository.
    Built,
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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

/// The updates of the last look, and how long ago it was.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdatesStatus {
    seconds_ago: Option<u64>,
    services: Vec<ServiceUpdate>,
}

impl UpdatesStatus {
    /// The services found `seconds_ago` seconds ago.
    #[must_use]
    pub const fn new(seconds_ago: u64, services: Vec<ServiceUpdate>) -> Self {
        Self {
            seconds_ago: Some(seconds_ago),
            services,
        }
    }

    /// The status before the controller has looked at all.
    #[must_use]
    pub const fn not_yet() -> Self {
        Self {
            seconds_ago: None,
            services: Vec::new(),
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
}
