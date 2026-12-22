//! Drift between the live containers of a stack and what its commit declares, found by looking at
//! Docker between reconciles.
//!
//! The comparison is pure: a port reads the containers, another keeps the configuration hashes the
//! last deploy left, and [`Probe`] tells which services differ.

use std::collections::BTreeSet;
use std::future::Future;

use aegis_domain::{ImageRef, ProjectName, ServiceName, ValueError};

use crate::deploy::{ComposeError, ComposeRunner, DeployRequest};
use crate::service_state::ServiceState;
use crate::source::Reason;

/// The configuration hash Compose puts on a container, so two containers of one service made from
/// one configuration share it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigHash(String);

impl ConfigHash {
    /// A hash that is a non-empty word without whitespace.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError::Empty`] when `text` is blank or has whitespace.
    pub fn new(text: &str) -> Result<Self, ValueError> {
        let plain = !text.is_empty() && !text.contains(char::is_whitespace);
        plain
            .then(|| Self(text.to_owned()))
            .ok_or(ValueError::Empty)
    }

    /// The hash as Compose prints it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How a service's live containers differ from what the commit declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Difference {
    /// The service was deployed and has no container now.
    Missing,
    /// A container of the service does not run.
    Stopped,
    /// A container of the project belongs to no declared service.
    Extra,
    /// The container runs another image or configuration than the last deploy made.
    Changed,
}

/// One service and how it differs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    service: ServiceName,
    difference: Difference,
}

impl Divergence {
    /// The `service` differs as `difference` says.
    #[must_use]
    pub const fn new(service: ServiceName, difference: Difference) -> Self {
        Self {
            service,
            difference,
        }
    }

    /// The service.
    #[must_use]
    pub const fn service(&self) -> &ServiceName {
        &self.service
    }

    /// How it differs.
    #[must_use]
    pub const fn difference(&self) -> Difference {
        self.difference
    }
}

/// Every difference found in one stack, in the order the services were examined.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Divergences(Vec<Divergence>);

impl Divergences {
    /// The differences in `found`.
    #[must_use]
    pub const fn new(found: Vec<Divergence>) -> Self {
        Self(found)
    }

    /// The differences.
    #[must_use]
    pub fn as_slice(&self) -> &[Divergence] {
        &self.0
    }

    /// Whether nothing differs.
    #[must_use]
    pub const fn is_clear(&self) -> bool {
        self.0.is_empty()
    }
}

/// One live container of a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    service: ServiceName,
    state: ServiceState,
    image: Option<ImageRef>,
    hash: Option<ConfigHash>,
}

impl Container {
    /// A container of `service` in `state`.
    #[must_use]
    pub const fn new(service: ServiceName, state: ServiceState) -> Self {
        Self {
            service,
            state,
            image: None,
            hash: None,
        }
    }

    /// The same container made from `image`.
    #[must_use]
    pub fn from_image(self, image: ImageRef) -> Self {
        Self {
            image: Some(image),
            ..self
        }
    }

    /// The same container that carries the configuration `hash`.
    #[must_use]
    pub fn hashed(self, hash: ConfigHash) -> Self {
        Self {
            hash: Some(hash),
            ..self
        }
    }

    /// The service the container belongs to.
    #[must_use]
    pub const fn service(&self) -> &ServiceName {
        &self.service
    }

    /// The configuration hash, when Compose set one.
    #[must_use]
    pub const fn hash(&self) -> Option<&ConfigHash> {
        self.hash.as_ref()
    }

    /// Whether the container is left without running, other than a job that ended cleanly.
    const fn is_stopped(&self) -> bool {
        match self.state {
            ServiceState::Running | ServiceState::Other => false,
            ServiceState::Exited(code) => !code.is_success(),
            ServiceState::Created
            | ServiceState::Dead
            | ServiceState::Restarting
            | ServiceState::Paused => true,
        }
    }

    /// Whether the container runs another image than `declared`.
    fn differs_in_image(&self, declared: &Declared) -> bool {
        match (&self.image, declared.fixed_image()) {
            (Some(live), Some(wanted)) => live != wanted,
            _ => false,
        }
    }
}

/// Every container of a project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Census(Vec<Container>);

impl Census {
    /// The containers in `found`.
    #[must_use]
    pub const fn new(found: Vec<Container>) -> Self {
        Self(found)
    }

    /// The containers of `service`.
    fn belonging_to<'census>(
        &'census self,
        service: &'census ServiceName,
    ) -> impl Iterator<Item = &'census Container> {
        self.0.iter().filter(move |each| each.service() == service)
    }

    /// The containers.
    #[must_use]
    pub fn as_slice(&self) -> &[Container] {
        &self.0
    }
}

/// A service the compose file declares, with the image it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared {
    service: ServiceName,
    image: Option<ImageRef>,
}

impl Declared {
    /// The declared `service`, with the `image` it names when it names one.
    #[must_use]
    pub const fn new(service: ServiceName, image: Option<ImageRef>) -> Self {
        Self { service, image }
    }

    /// The service.
    #[must_use]
    pub const fn service(&self) -> &ServiceName {
        &self.service
    }

    /// The image, unless it holds a variable that only the host's values settle.
    fn fixed_image(&self) -> Option<&ImageRef> {
        self.image
            .as_ref()
            .filter(|image| !image.as_str().contains('$'))
    }
}

/// The services a stack declares.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declarations(Vec<Declared>);

impl Declarations {
    /// The services in `declared`.
    #[must_use]
    pub const fn new(declared: Vec<Declared>) -> Self {
        Self(declared)
    }

    /// The services.
    #[must_use]
    pub fn as_slice(&self) -> &[Declared] {
        &self.0
    }

    fn names(&self, service: &ServiceName) -> bool {
        self.0.iter().any(|each| &each.service == service)
    }
}

/// The configuration hash of one service the last deploy left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    service: ServiceName,
    hash: ConfigHash,
}

impl Fingerprint {
    /// The deploy left `hash` on the containers of `service`.
    #[must_use]
    pub const fn new(service: ServiceName, hash: ConfigHash) -> Self {
        Self { service, hash }
    }

    /// The service.
    #[must_use]
    pub const fn service(&self) -> &ServiceName {
        &self.service
    }

    /// The hash.
    #[must_use]
    pub const fn hash(&self) -> &ConfigHash {
        &self.hash
    }
}

/// What the last deploy of a project left: the hash of each service.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fingerprints(Vec<Fingerprint>);

impl Fingerprints {
    /// The fingerprints in `recorded`.
    #[must_use]
    pub const fn new(recorded: Vec<Fingerprint>) -> Self {
        Self(recorded)
    }

    /// The fingerprints of the containers of `census`.
    #[must_use]
    pub fn of_census(census: &Census) -> Self {
        let hashed = census.as_slice().iter().filter_map(fingerprint_of);
        Self(hashed.collect())
    }

    /// The fingerprints.
    #[must_use]
    pub fn as_slice(&self) -> &[Fingerprint] {
        &self.0
    }

    fn hash_of(&self, service: &ServiceName) -> Option<&ConfigHash> {
        let found = self.0.iter().find(|each| each.service() == service);
        found.map(Fingerprint::hash)
    }
}

fn fingerprint_of(container: &Container) -> Option<Fingerprint> {
    let hash = container.hash()?.clone();
    Some(Fingerprint::new(container.service().clone(), hash))
}

/// Reads the containers of a project.
pub trait Inventory {
    /// Every container of `project`, running or not.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when Docker cannot be asked.
    fn census(&self, project: &ProjectName) -> impl Future<Output = Result<Census, Reason>> + Send;
}

/// Keeps what the last deploy of a project left.
pub trait Fingerprinting {
    /// The fingerprints recorded for `project`; none when nothing was recorded.
    fn recorded(&self, project: &ProjectName) -> impl Future<Output = Fingerprints> + Send;

    /// Record `fingerprints` as what the last deploy of `project` left.
    fn record(
        &self,
        project: &ProjectName,
        fingerprints: &Fingerprints,
    ) -> impl Future<Output = ()> + Send;
}

/// Finds how the live containers of a project differ from what its commit declares.
#[derive(Debug)]
pub struct Probe<Containers, Hashes> {
    containers: Containers,
    hashes: Hashes,
}

impl<Containers, Hashes> Probe<Containers, Hashes> {
    /// A probe that reads containers with `containers` and the last deploy's hashes with `hashes`.
    #[must_use]
    pub const fn new(containers: Containers, hashes: Hashes) -> Self {
        Self { containers, hashes }
    }
}

impl<Containers: Inventory + Sync, Hashes: Fingerprinting + Sync> Probe<Containers, Hashes> {
    /// How the containers of `project` differ from `declared`.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when Docker cannot be asked.
    pub async fn examine(
        &self,
        project: &ProjectName,
        declared: &Declarations,
    ) -> Result<Divergences, Reason> {
        let census = self.containers.census(project).await?;
        let recorded = self.hashes.recorded(project).await;
        Ok(compare(declared, &census, &recorded))
    }

    /// Record the hashes `project` runs with now. A project that cannot be read keeps its record.
    pub async fn remember(&self, project: &ProjectName) {
        remember(&self.containers, &self.hashes, project).await;
    }
}

async fn remember<Containers: Inventory + Sync, Hashes: Fingerprinting + Sync>(
    containers: &Containers,
    hashes: &Hashes,
    project: &ProjectName,
) {
    let Ok(census) = containers.census(project).await else {
        return;
    };
    hashes
        .record(project, &Fingerprints::of_census(&census))
        .await;
}

/// Runs `runner`, then records the configuration hash of every service the deploy left, so the
/// probe can tell a container someone recreated by hand from the one the deploy made.
#[derive(Debug)]
pub struct RecordingCompose<Runner, Containers, Hashes> {
    runner: Runner,
    probe: Probe<Containers, Hashes>,
}

impl<Runner, Containers, Hashes> RecordingCompose<Runner, Containers, Hashes> {
    /// A runner that deploys with `runner` and records what `probe` can read afterwards.
    #[must_use]
    pub const fn new(runner: Runner, probe: Probe<Containers, Hashes>) -> Self {
        Self { runner, probe }
    }
}

impl<Runner, Containers, Hashes> ComposeRunner for RecordingCompose<Runner, Containers, Hashes>
where
    Runner: ComposeRunner + Sync,
    Containers: Inventory + Sync,
    Hashes: Fingerprinting + Sync,
{
    async fn converge(&self, request: &DeployRequest) -> Result<(), ComposeError> {
        self.runner.converge(request).await?;
        self.probe.remember(request.target().project()).await;
        Ok(())
    }
}

/// How `census` differs from `declared`, given what the last deploy `recorded`.
#[must_use]
pub fn compare(declared: &Declarations, census: &Census, recorded: &Fingerprints) -> Divergences {
    let own = declared.0.iter();
    let each = own.filter_map(|service| service_difference(service, census, recorded));
    let mut found: Vec<Divergence> = each.collect();
    found.extend(extras(declared, census));
    Divergences::new(found)
}

fn service_difference(
    declared: &Declared,
    census: &Census,
    recorded: &Fingerprints,
) -> Option<Divergence> {
    let live: Vec<&Container> = census.belonging_to(&declared.service).collect();
    let kind = if live.is_empty() {
        let known = recorded.hash_of(&declared.service).is_some() || census.as_slice().is_empty();
        known.then_some(Difference::Missing)
    } else if live.iter().any(|container| container.is_stopped()) {
        Some(Difference::Stopped)
    } else {
        changed(declared, &live, recorded.hash_of(&declared.service)).then_some(Difference::Changed)
    };
    kind.map(|difference| Divergence::new(declared.service.clone(), difference))
}

fn changed(declared: &Declared, live: &[&Container], recorded: Option<&ConfigHash>) -> bool {
    let reconfigured = |container: &&Container| {
        let other_hash =
            recorded.is_some_and(|hash| container.hash().is_some_and(|got| got != hash));
        other_hash || container.differs_in_image(declared)
    };
    live.iter().any(reconfigured)
}

fn extras(declared: &Declarations, census: &Census) -> Vec<Divergence> {
    let services = census.as_slice().iter().map(Container::service);
    let strays: BTreeSet<&ServiceName> = services.filter(|name| !declared.names(name)).collect();
    let extra = |name: &ServiceName| Divergence::new(name.clone(), Difference::Extra);
    strays.into_iter().map(extra).collect()
}

#[cfg(test)]
mod tests {
    use crate::service_state::ExitCode;

    use super::*;

    fn name(text: &str) -> ServiceName {
        ServiceName::new(text).unwrap()
    }

    fn hash(text: &str) -> ConfigHash {
        ConfigHash::new(text).unwrap()
    }

    fn image(text: &str) -> ImageRef {
        ImageRef::new(text).unwrap()
    }

    fn running(service: &str, shown: &str) -> Container {
        Container::new(name(service), ServiceState::Running)
            .from_image(image("nginx:1"))
            .hashed(hash(shown))
    }

    fn declared() -> Declarations {
        Declarations::new(vec![
            Declared::new(name("web"), Some(image("nginx:1"))),
            Declared::new(name("db"), None),
        ])
    }

    fn recorded() -> Fingerprints {
        Fingerprints::new(vec![
            Fingerprint::new(name("web"), hash("aaa")),
            Fingerprint::new(name("db"), hash("bbb")),
        ])
    }

    fn found(census: Vec<Container>) -> Vec<Divergence> {
        let all = compare(&declared(), &Census::new(census), &recorded());
        all.as_slice().to_vec()
    }

    #[test]
    fn containers_that_run_as_deployed_do_not_differ() {
        let census = vec![running("web", "aaa"), running("db", "bbb")];
        assert_eq!(found(census), Vec::new());
    }

    #[test]
    fn a_deployed_service_without_a_container_is_missing() {
        let found = found(vec![running("web", "aaa")]);
        assert_eq!(
            found,
            vec![Divergence::new(name("db"), Difference::Missing)]
        );
    }

    #[test]
    fn a_service_never_deployed_is_not_missing_while_the_project_runs() {
        let none = Fingerprints::default();
        let census = Census::new(vec![running("web", "aaa")]);
        let all = compare(&declared(), &census, &none);
        assert!(all.is_clear());
    }

    #[test]
    fn a_project_with_no_container_at_all_is_missing_every_service() {
        let all = compare(&declared(), &Census::default(), &Fingerprints::default());
        assert_eq!(all.as_slice().len(), 2);
    }

    #[test]
    fn an_exited_container_is_stopped_unless_it_ended_cleanly() {
        let failed = Container::new(name("db"), ServiceState::Exited(ExitCode::new(137)));
        let clean = Container::new(name("db"), ServiceState::Exited(ExitCode::new(0)));
        let stopped = found(vec![running("web", "aaa"), failed]);
        assert_eq!(
            stopped,
            vec![Divergence::new(name("db"), Difference::Stopped)]
        );
        assert_eq!(found(vec![running("web", "aaa"), clean]), Vec::new());
    }

    #[test]
    fn another_image_or_hash_is_a_change() {
        let moved = Container::new(name("web"), ServiceState::Running)
            .from_image(image("nginx:2"))
            .hashed(hash("aaa"));
        let hashed = running("db", "zzz");
        let all = found(vec![moved, hashed]);
        let changes = [
            Divergence::new(name("web"), Difference::Changed),
            Divergence::new(name("db"), Difference::Changed),
        ];
        assert_eq!(all, changes);
    }

    #[test]
    fn a_container_of_no_declared_service_is_extra_once() {
        let stray = || running("debug", "ccc");
        let all = found(vec![
            running("web", "aaa"),
            running("db", "bbb"),
            stray(),
            stray(),
        ]);
        assert_eq!(all, vec![Divergence::new(name("debug"), Difference::Extra)]);
    }

    #[test]
    fn an_image_with_a_variable_is_not_compared() {
        let templated = Declarations::new(vec![Declared::new(
            name("web"),
            Some(image("nginx:${TAG}")),
        )]);
        let census = Census::new(vec![running("web", "aaa")]);
        let all = compare(&templated, &census, &Fingerprints::default());
        assert!(all.is_clear());
    }
}
