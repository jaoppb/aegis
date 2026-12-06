//! Update detection through the registry port, with an in-memory registry.

use std::collections::BTreeMap;
use std::future::{Future, ready};

use aegis_application::{Registry, RegistryError, UpdateScan, Verdict};
use aegis_domain::{
    Build, ComposeSource, ComposeSummary, DeclaredPath, DesiredState, Digest, Host, HostName,
    Hosts, ImageAddress, ImageRef, Selection, Service, ServiceName, ServiceRule, ServiceRules,
    ServiceSource, Services, Stack, StackDefinition, StackIdentity, StackKind, StackName,
    StackPolicy, StackState, Stacks, TagName, TagNames, TailnetNodes, TailnetTags, Unchecked,
    UpdateLevel, UpdatePolicy, UpdateRule, Volumes,
};

#[derive(Default)]
struct MemoryRegistry {
    tags: BTreeMap<String, Vec<&'static str>>,
    digests: BTreeMap<String, &'static str>,
}

impl MemoryRegistry {
    fn with(repository: &str, tags: &[&'static str], digest: &'static str) -> Self {
        let mut registry = Self::default();
        registry.tags.insert(repository.to_owned(), tags.to_vec());
        registry.digests.insert(repository.to_owned(), digest);
        registry
    }
}

#[cfg(test)]
impl MemoryRegistry {
    fn listed(&self, address: &ImageAddress) -> Result<TagNames, RegistryError> {
        let listed = self.tags.get(address.repository().as_str());
        let listed = listed.ok_or(RegistryError::Missing)?;
        let tags = listed.iter().map(|tag| TagName::new(*tag));
        let tags: Result<Vec<_>, _> = tags.collect();
        tags.map(TagNames::new)
            .map_err(|_| RegistryError::Unexpected)
    }

    fn pointed(&self, address: &ImageAddress) -> Result<Digest, RegistryError> {
        let found = self.digests.get(address.repository().as_str());
        let found = found.ok_or(RegistryError::Missing)?;
        Digest::new(*found).map_err(|_| RegistryError::Unexpected)
    }
}

#[cfg(test)]
impl Registry for MemoryRegistry {
    fn tags(
        &self,
        address: &ImageAddress,
    ) -> impl Future<Output = Result<TagNames, RegistryError>> + Send {
        ready(self.listed(address))
    }

    fn digest(
        &self,
        address: &ImageAddress,
        _tag: &TagName,
    ) -> impl Future<Output = Result<Digest, RegistryError>> + Send {
        ready(self.pointed(address))
    }
}

#[cfg(test)]
fn service(name: &str, image: &str) -> Service {
    let image = Some(ImageRef::new(image).unwrap());
    Service::new(
        ServiceName::new(name).unwrap(),
        ServiceSource::new(image, None),
    )
}

#[cfg(test)]
fn built(name: &str, image: &str) -> Service {
    let image = Some(ImageRef::new(image).unwrap());
    let build = Build::new(DeclaredPath::new(".").unwrap(), None);
    let source = ServiceSource::new(image, Some(build));
    Service::new(ServiceName::new(name).unwrap(), source)
}

#[cfg(test)]
fn state(update: UpdatePolicy, services: Vec<Service>) -> DesiredState {
    let compose = ComposeSummary::new(Services::new(services), Volumes::default());
    let policy = StackPolicy::new(
        TailnetNodes::default(),
        TailnetTags::default(),
        StackState::Active,
    )
    .with_update(update);
    let definition = StackDefinition::new(policy, ComposeSource::new("x"), compose);
    let identity = StackIdentity::new(StackName::new("web").unwrap(), StackKind::Host);
    let stacks = Stacks::new(vec![Stack::new(identity, definition)]);
    let host = Host::new(HostName::new("alpha").unwrap(), stacks);
    DesiredState::new(Hosts::new(vec![host]), Stacks::default())
}

#[cfg(test)]
fn minor() -> UpdatePolicy {
    UpdatePolicy::new(UpdateRule::new(Selection::Level(UpdateLevel::Minor)))
}

#[cfg(test)]
async fn verdicts(registry: MemoryRegistry, desired: &DesiredState) -> Vec<Verdict> {
    let found = UpdateScan::new(registry).scan(desired).await;
    found
        .iter()
        .map(|finding| finding.verdict().clone())
        .collect()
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
fn a_newer_tag_under_the_policy_is_found() {
    block_on(async {
        let registry =
            MemoryRegistry::with("library/postgres", &["16.1", "16.4", "17.0"], "sha256:aa");
        let desired = state(minor(), vec![service("db", "postgres:16.1")]);
        let found = verdicts(registry, &desired).await;
        assert_eq!(
            found,
            vec![Verdict::NewerTag(TagName::new("16.4").unwrap())]
        );
    });
}

#[test]
fn an_unpinned_image_with_nothing_newer_reports_its_digest() {
    block_on(async {
        let registry = MemoryRegistry::with("library/postgres", &["16.1"], "sha256:aa");
        let desired = state(minor(), vec![service("db", "postgres:16.1")]);
        let found = verdicts(registry, &desired).await;
        assert_eq!(
            found,
            vec![Verdict::Unpinned(Digest::new("sha256:aa").unwrap())]
        );
    });
}

#[test]
fn a_pinned_digest_that_moved_is_a_change_and_one_that_did_not_is_current() {
    block_on(async {
        let registry = MemoryRegistry::with("library/redis", &["7"], "sha256:bb");
        let moved = state(minor(), vec![service("cache", "redis:7@sha256:aa")]);
        let found = verdicts(registry, &moved).await;
        assert_eq!(
            found,
            vec![Verdict::DigestChanged(Digest::new("sha256:bb").unwrap())]
        );
        let registry = MemoryRegistry::with("library/redis", &["7"], "sha256:aa");
        let same = state(minor(), vec![service("cache", "redis:7@sha256:aa")]);
        assert_eq!(verdicts(registry, &same).await, vec![Verdict::UpToDate]);
    });
}

#[test]
fn a_built_service_and_a_manual_one_ask_no_registry() {
    block_on(async {
        let services = vec![built("app", "app:1"), service("db", "db:1")];
        let own = ServiceRule::new(ServiceName::new("db").unwrap(), UpdateRule::default());
        let policy = minor().with_services(ServiceRules::new(vec![own]));
        let found = verdicts(MemoryRegistry::default(), &state(policy, services)).await;
        assert_eq!(found, vec![Verdict::Built, Verdict::Manual]);
    });
}

#[test]
fn a_failing_service_does_not_stop_the_others() {
    block_on(async {
        let registry = MemoryRegistry::with("library/redis", &["7"], "sha256:aa");
        let services = vec![
            service("private", "ghcr.io/org/app:1"),
            service("var", "redis:${TAG}"),
            service("cache", "redis:7"),
        ];
        let found = verdicts(registry, &state(minor(), services)).await;
        assert_eq!(
            found,
            vec![
                Verdict::Failed(RegistryError::Missing),
                Verdict::Skipped(Unchecked::Interpolated),
                Verdict::Unpinned(Digest::new("sha256:aa").unwrap()),
            ]
        );
    });
}
