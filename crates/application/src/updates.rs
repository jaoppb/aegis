//! Detects newer image tags and digests for the services of the desired state.

use std::future::Future;

use aegis_domain::{
    DesiredState, Digest, Host, HostName, Image, ImageAddress, ImageRef, Service, ServiceName,
    ServiceSource, Stack, StackKind, StackName, TagName, TagNames, Unchecked, UpdateRule,
};

/// Why a registry could not answer about an image.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegistryError {
    /// The registry could not be reached or took too long.
    #[error("the registry is unreachable")]
    Unreachable,
    /// The registry wants credentials for the image, or refused the request.
    #[error("the registry refused the request; a private image needs credentials")]
    Denied,
    /// The registry does not have the image or the tag.
    #[error("the registry does not have the image")]
    Missing,
    /// The registry answered something that is not a registry answer.
    #[error("the registry answered something unexpected")]
    Unexpected,
}

/// What the update detection asks of a container registry.
pub trait Registry {
    /// The tags `address` has.
    fn tags(
        &self,
        address: &ImageAddress,
    ) -> impl Future<Output = Result<TagNames, RegistryError>> + Send;

    /// The digest of the manifest `tag` of `address` points at now.
    fn digest(
        &self,
        address: &ImageAddress,
        tag: &TagName,
    ) -> impl Future<Output = Result<Digest, RegistryError>> + Send;
}

/// What came of looking at one service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The policy of the service is `manual`, so no registry was asked.
    Manual,
    /// The service is built from the repository, so it has no registry image to update.
    Built,
    /// The sidecar image is the one Aegis ships with: no file pins it, so it is never checked
    /// and never bumped.
    BuiltIn,
    /// The image cannot be checked, for this reason.
    Skipped(Unchecked),
    /// The registry has nothing newer.
    UpToDate,
    /// The registry has this newer tag under the policy.
    NewerTag(TagName),
    /// The tag now points at another digest than the one the image pins.
    DigestChanged(Digest),
    /// The image pins no digest; this is what its tag points at now.
    Unpinned(Digest),
    /// The registry could not answer.
    Failed(RegistryError),
}

/// A service of a stack of a host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    host: HostName,
    stack: StackName,
    service: ServiceName,
}

impl Site {
    /// The `service` of `stack` on `host`.
    #[must_use]
    pub const fn new(host: HostName, stack: StackName, service: ServiceName) -> Self {
        Self {
            host,
            stack,
            service,
        }
    }

    /// The host.
    #[must_use]
    pub const fn host(&self) -> &HostName {
        &self.host
    }

    /// The stack.
    #[must_use]
    pub const fn stack(&self) -> &StackName {
        &self.stack
    }

    /// The service.
    #[must_use]
    pub const fn service(&self) -> &ServiceName {
        &self.service
    }
}

/// What detection found for one service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    site: Site,
    image: Option<ImageRef>,
    verdict: Verdict,
}

impl Finding {
    /// The site, the image the service names (if any) and the verdict.
    #[must_use]
    pub const fn new(site: Site, image: Option<ImageRef>, verdict: Verdict) -> Self {
        Self {
            site,
            image,
            verdict,
        }
    }

    /// Where the service is.
    #[must_use]
    pub const fn site(&self) -> &Site {
        &self.site
    }

    /// The image reference the service names.
    #[must_use]
    pub const fn image(&self) -> Option<&ImageRef> {
        self.image.as_ref()
    }

    /// What was found.
    #[must_use]
    pub const fn verdict(&self) -> &Verdict {
        &self.verdict
    }
}

/// The findings of one run, in host, stack and service order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Findings(Vec<Finding>);

impl Findings {
    /// Wrap `found`, keeping its order.
    #[must_use]
    pub const fn new(found: Vec<Finding>) -> Self {
        Self(found)
    }

    /// The findings in order.
    pub fn iter(&self) -> std::slice::Iter<'_, Finding> {
        self.0.iter()
    }

    /// The number of findings.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether nothing was found.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'findings> IntoIterator for &'findings Findings {
    type Item = &'findings Finding;
    type IntoIter = std::slice::Iter<'findings, Finding>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A service to look at: where it is, what its policy says and where its image comes from.
struct Target<'state> {
    site: Site,
    rule: &'state UpdateRule,
    source: &'state ServiceSource,
}

/// Looks at the services of a desired state through a registry.
#[derive(Debug)]
pub struct UpdateScan<Reg> {
    registry: Reg,
}

impl<Reg> UpdateScan<Reg> {
    /// A scan that asks `registry`.
    #[must_use]
    pub const fn new(registry: Reg) -> Self {
        Self { registry }
    }

    pub(crate) const fn registry(&self) -> &Reg {
        &self.registry
    }
}

impl<Reg: Registry + Sync> UpdateScan<Reg> {
    /// Look at every service of every stack of every host of `state`. A stack that is purged or
    /// belongs to Aegis itself is left out; a failure of one service never stops the others.
    pub async fn scan(&self, state: &DesiredState) -> Findings {
        inspect_all(&self.registry, targets(state)).await
    }
}

/// A stack and the host it runs on.
#[derive(Clone, Copy)]
struct Placed<'state> {
    host: &'state HostName,
    stack: &'state Stack,
}

impl<'state> Target<'state> {
    fn from_placed(placed: Placed<'state>, service: &'state Service) -> Self {
        let site = Site::new(
            placed.host.clone(),
            placed.stack.name().clone(),
            service.name().clone(),
        );
        Self {
            site,
            rule: placed.stack.policy().update().rule_for(service.name()),
            source: service.source(),
        }
    }

    const fn has_source(&self) -> bool {
        self.source.image().is_some() || self.source.build().is_some()
    }
}

fn stacks_of(host: &Host) -> impl Iterator<Item = Placed<'_>> {
    let name = host.name();
    host.stacks()
        .iter()
        .map(move |stack| Placed { host: name, stack })
}

fn services_of(placed: Placed<'_>) -> impl Iterator<Item = Target<'_>> {
    let services = placed.stack.compose().services().iter();
    services.map(move |service| Target::from_placed(placed, service))
}

fn targets(state: &DesiredState) -> Vec<Target<'_>> {
    let placed = state.hosts().iter().flat_map(stacks_of);
    let own = placed.filter(|each| each.stack.kind() == StackKind::Host);
    own.flat_map(services_of)
        .filter(Target::has_source)
        .collect()
}

async fn inspect_all<Reg: Registry + Sync>(registry: &Reg, targets: Vec<Target<'_>>) -> Findings {
    let mut found = Vec::new();
    for target in targets {
        let verdict = verdict_of(registry, &target).await;
        let image = target.source.image().cloned();
        found.push(Finding::new(target.site, image, verdict));
    }
    Findings::new(found)
}

async fn verdict_of<Reg: Registry + Sync>(registry: &Reg, target: &Target<'_>) -> Verdict {
    if target.source.build().is_some() {
        return Verdict::Built;
    }
    let Some(reference) = target.source.image() else {
        return Verdict::Manual;
    };
    image_verdict(registry, target.rule, reference).await
}

/// What the registry says about `reference` under `rule`: nothing is asked when the rule is
/// manual.
pub(crate) async fn image_verdict<Reg: Registry + Sync>(
    registry: &Reg,
    rule: &UpdateRule,
    reference: &ImageRef,
) -> Verdict {
    if rule.is_manual() {
        return Verdict::Manual;
    }
    match Image::parse(reference) {
        Ok(image) => check(registry, rule, &image).await,
        Err(reason) => Verdict::Skipped(reason),
    }
}

async fn check<Reg: Registry + Sync>(registry: &Reg, rule: &UpdateRule, image: &Image) -> Verdict {
    let tags = match registry.tags(image.address()).await {
        Ok(tags) => tags,
        Err(error) => return Verdict::Failed(error),
    };
    match rule.newest(image.tag(), &tags) {
        Some(newer) => Verdict::NewerTag(newer.clone()),
        None => same_tag(registry, image).await,
    }
}

async fn same_tag<Reg: Registry + Sync>(registry: &Reg, image: &Image) -> Verdict {
    let now = match registry.digest(image.address(), image.tag()).await {
        Ok(digest) => digest,
        Err(error) => return Verdict::Failed(error),
    };
    match image.digest() {
        None => Verdict::Unpinned(now),
        Some(pinned) if *pinned == now => Verdict::UpToDate,
        Some(_) => Verdict::DigestChanged(now),
    }
}
