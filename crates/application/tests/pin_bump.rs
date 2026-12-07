//! Keeping the pinned sidecar images current: detection through the registry port and the bump
//! into pull requests through the publisher and forge ports, with in-memory fakes.

use std::collections::BTreeMap;
use std::future::{Future, ready};
use std::sync::Mutex;

use aegis_application::{
    BranchName, BumpOutcome, BumpPorts, Bumper, Change, Forge, ForgeError, GitError, Goal, Merging,
    Outcome, PinBumps, PinHome, Proposal, Publisher, PullNode, PullNumber, PullRequest, PullUrl,
    Reason, Registry, RegistryError, UpdateScan, Verdict,
};
use aegis_domain::{
    CommitMode, CommitSha, ComposeSource, ComposeSummary, DesiredState, Digest, Host, HostName,
    Hosts, ImageAddress, ImagePins, ImageRef, Rejections, Selection, Service, ServiceName,
    ServiceSource, Services, Stack, StackDefinition, StackIdentity, StackKind, StackName,
    StackPolicy, StackState, Stacks, TagName, TagNames, TailnetNodes, TailnetTags, UpdateLevel,
    UpdateRule, Volumes,
};

#[cfg(test)]
#[derive(Default)]
struct MemoryRegistry {
    tags: BTreeMap<String, Vec<&'static str>>,
    digests: BTreeMap<String, &'static str>,
}

#[cfg(test)]
impl MemoryRegistry {
    fn with(repository: &str, tags: &[&'static str], digest: &'static str) -> Self {
        let mut registry = Self::default();
        registry.tags.insert(repository.to_owned(), tags.to_vec());
        registry.digests.insert(repository.to_owned(), digest);
        registry
    }
}

#[cfg(test)]
fn names_of(names: &[&'static str]) -> TagNames {
    names
        .iter()
        .map(|name| TagName::new(*name).unwrap())
        .collect()
}

#[cfg(test)]
impl Registry for MemoryRegistry {
    fn tags(
        &self,
        address: &ImageAddress,
    ) -> impl Future<Output = Result<TagNames, RegistryError>> + Send {
        let listed = self.tags.get(address.repository().as_str());
        let listed = listed.ok_or(RegistryError::Missing);
        ready(listed.map(|names| names_of(names)))
    }

    fn digest(
        &self,
        address: &ImageAddress,
        _tag: &TagName,
    ) -> impl Future<Output = Result<Digest, RegistryError>> + Send {
        let found = self.digests.get(address.repository().as_str());
        let found = found.ok_or(RegistryError::Missing);
        ready(found.map(|text| Digest::new(*text).unwrap()))
    }
}

#[cfg(test)]
#[derive(Default)]
enum Push {
    #[default]
    Accept,
    Refuse,
}

#[cfg(test)]
#[derive(Default)]
struct Pushes {
    changes: Mutex<Vec<Change>>,
    push: Push,
}

#[cfg(test)]
impl Pushes {
    fn accepting(&self) -> Result<(), GitError> {
        match self.push {
            Push::Accept => Ok(()),
            Push::Refuse => Err(GitError::new(Reason::new(&"push refused"))),
        }
    }
}

#[cfg(test)]
impl Publisher for &Pushes {
    fn publish(&self, change: &Change) -> impl Future<Output = Result<(), GitError>> + Send {
        let kept = self.accepting();
        ready(kept.inspect(|()| self.changes.lock().unwrap().push(change.clone())))
    }
}

#[cfg(test)]
struct Pulls {
    opened: Mutex<Vec<Proposal>>,
    merging: Result<Merging, ForgeError>,
}

#[cfg(test)]
impl Pulls {
    fn waiting() -> Self {
        Self {
            opened: Mutex::default(),
            merging: Ok(Merging::Waiting),
        }
    }
}

#[cfg(test)]
impl Forge for &Pulls {
    fn propose(
        &self,
        proposal: &Proposal,
    ) -> impl Future<Output = Result<PullRequest, ForgeError>> + Send {
        self.opened.lock().unwrap().push(proposal.clone());
        let url = PullUrl::new("https://forge.test/pulls/7");
        ready(Ok(PullRequest::new(
            url,
            PullNode::new("PR_7"),
            PullNumber::new(7),
        )))
    }

    fn merge_when_ready(
        &self,
        _request: &PullRequest,
    ) -> impl Future<Output = Result<Merging, ForgeError>> + Send {
        ready(self.merging.clone())
    }
}

const FLEET_FILE: &str = "# the fleet\n[images]\ntailscale = \"tailscale/tailscale:v1.90.0\" # pinned\ncaddy = \"caddy:2.11.0\"\n\n[images.updates]\npolicy = \"minor\"\n";
const STACK_FILE: &str =
    "[images]\ncaddy = \"caddy:2.10.0\"\n\n[images.updates]\npolicy = \"patch\"\n";
const AGENT: &str = "services:\n  tailscale:\n    image: tailscale/tailscale:v1.90.0\n  agent:\n    image: ghcr.io/jaoppb/aegis-agent:0.2.0\n";
const CONTROLLER: &str = "services:\n  tailscale:\n    image: tailscale/tailscale:v1.88.0\n";

#[cfg(test)]
fn image(text: &str) -> ImageRef {
    ImageRef::new(text).unwrap()
}

#[cfg(test)]
fn rule(level: UpdateLevel, commit: CommitMode) -> UpdateRule {
    UpdateRule::new(Selection::Level(level)).committing(commit)
}

#[cfg(test)]
fn pins(tailscale: &str, caddy: &str, updates: UpdateRule) -> ImagePins {
    ImagePins::pinning(Some(image(tailscale)), Some(image(caddy))).with_updates(updates)
}

#[cfg(test)]
fn compose_stack(name: &str, kind: StackKind, text: &str) -> Stack {
    let image = |reference: &str| {
        let image = Some(ImageRef::new(reference).unwrap());
        Service::new(
            ServiceName::new("tailscale").unwrap(),
            ServiceSource::new(image, None),
        )
    };
    let services = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("image: "))
        .take(1)
        .map(image)
        .collect();
    let compose = ComposeSummary::new(Services::new(services), Volumes::default());
    let definition = StackDefinition::new(plain_policy(), ComposeSource::new(text), compose);
    let identity = StackIdentity::new(StackName::new(name).unwrap(), kind);
    Stack::new(identity, definition)
}

#[cfg(test)]
fn plain_policy() -> StackPolicy {
    StackPolicy::new(
        TailnetNodes::default(),
        TailnetTags::default(),
        StackState::Active,
    )
}

#[cfg(test)]
fn web_with_file(pinned: ImagePins, file: &str) -> Stack {
    let policy = plain_policy().with_images(pinned);
    let compose = ComposeSummary::new(Services::default(), Volumes::default());
    let definition = StackDefinition::new(policy, ComposeSource::new("services: {}\n"), compose)
        .with_policy_source(ComposeSource::new(file));
    let identity = StackIdentity::new(StackName::new("web").unwrap(), StackKind::Host);
    Stack::new(identity, definition)
}

#[cfg(test)]
fn goal(fleet: ImagePins, fleet_file: &str, stacks: Vec<Stack>) -> Goal {
    let host = Host::new(HostName::new("alpha").unwrap(), Stacks::new(stacks));
    let own = vec![
        compose_stack("agent", StackKind::Reserved, AGENT),
        compose_stack("controller", StackKind::Reserved, CONTROLLER),
    ];
    let state = DesiredState::new(Hosts::new(vec![host]), Stacks::new(own))
        .with_fleet_images(fleet)
        .with_fleet_source(ComposeSource::new(fleet_file));
    let commit = CommitSha::new("abcdef0").unwrap();
    Goal::new(commit, Outcome::new(state, Rejections::default()))
}

#[cfg(test)]
fn registry() -> MemoryRegistry {
    let mut registry = MemoryRegistry::with(
        "tailscale/tailscale",
        &["v1.90.0", "v1.90.3", "v1.92.0", "v2.0.0"],
        "sha256:ts",
    );
    registry.tags.insert(
        "library/caddy".to_owned(),
        vec!["2.10.0", "2.10.4", "2.11.0"],
    );
    registry
        .digests
        .insert("library/caddy".to_owned(), "sha256:cd");
    registry
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
async fn run(goal: &Goal, pushes: &Pushes, pulls: &Pulls) -> PinBumps {
    let findings = UpdateScan::new(registry())
        .scan_pins(goal.outcome().state())
        .await;
    let ports = BumpPorts::new(registry(), pushes, pulls);
    let base = BranchName::new("main");
    Bumper::new(ports, base).bump_pins(goal, &findings).await
}

#[cfg(test)]
fn fleet_goal(updates: UpdateRule) -> Goal {
    let fleet = pins("tailscale/tailscale:v1.90.0", "caddy:2.11.0", updates);
    goal(fleet, FLEET_FILE, vec![])
}

#[cfg(test)]
fn contents(change: &Change) -> BTreeMap<String, String> {
    let files = change.replacements().iter();
    files
        .map(|file| (file.path().to_string(), file.content().as_str().to_owned()))
        .collect()
}

#[test]
fn the_default_manual_policy_asks_no_registry_and_bumps_nothing() {
    block_on(async {
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let target = fleet_goal(UpdateRule::default());
        let findings = UpdateScan::new(registry())
            .scan_pins(target.outcome().state())
            .await;
        assert!(
            findings
                .iter()
                .all(|found| *found.verdict() == Verdict::Manual)
        );
        let bumps = run(&target, &pushes, &pulls).await;
        assert!(bumps.is_empty());
        assert!(pushes.changes.lock().unwrap().is_empty());
        assert!(pulls.opened.lock().unwrap().is_empty());
    });
}

#[test]
fn an_outdated_fleet_pin_is_bumped_in_git_with_the_own_stacks_following() {
    block_on(async {
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let target = fleet_goal(rule(UpdateLevel::Minor, CommitMode::PullRequest));
        let bumps = run(&target, &pushes, &pulls).await;
        let first = bumps.iter().next().unwrap();
        assert_eq!(*first.home(), PinHome::Fleet);
        assert_eq!(bumps.iter().count(), 1);
        assert!(matches!(first.outcome(), BumpOutcome::Proposed(_)));
        let changes = pushes.changes.lock().unwrap().clone();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].branch().as_str(), "aegis/bump/images/fleet");
        let files = contents(&changes[0]);
        let fleet = &files["aegis/aegis.toml"];
        assert!(fleet.contains("tailscale = \"tailscale/tailscale:v1.92.0\" # pinned\n"));
        assert!(fleet.contains("caddy = \"caddy:2.11.0\"\n"));
        assert!(fleet.starts_with("# the fleet\n"));
        assert!(files["aegis/agent/compose.yaml"].contains("image: tailscale/tailscale:v1.92.0\n"));
        assert!(files["aegis/agent/compose.yaml"].contains("aegis-agent:0.2.0"));
        assert!(files["aegis/controller/compose.yaml"].contains("tailscale/tailscale:v1.92.0\n"));
        assert_eq!(files.len(), 3);
        let opened = pulls.opened.lock().unwrap().clone();
        assert_eq!(opened[0].head().as_str(), "aegis/bump/images/fleet");
    });
}

#[test]
fn a_stack_pin_is_bumped_by_its_own_rule_and_never_touches_the_fleet() {
    block_on(async {
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let own = ImagePins::pinning(None, Some(image("caddy:2.10.0")))
            .with_updates(rule(UpdateLevel::Patch, CommitMode::PullRequest));
        let fleet = pins(
            "tailscale/tailscale:v1.90.0",
            "caddy:2.11.0",
            UpdateRule::default(),
        );
        let target = goal(fleet, FLEET_FILE, vec![web_with_file(own, STACK_FILE)]);
        let bumps = run(&target, &pushes, &pulls).await;
        assert_eq!(bumps.iter().count(), 1);
        let changes = pushes.changes.lock().unwrap().clone();
        assert_eq!(changes[0].branch().as_str(), "aegis/bump/images/alpha/web");
        let files = contents(&changes[0]);
        assert_eq!(files.len(), 1);
        assert!(files["hosts/alpha/web/aegis.toml"].contains("caddy = \"caddy:2.10.4\"\n"));
        assert!(
            files["hosts/alpha/web/aegis.toml"].contains("[images.updates]\npolicy = \"patch\"")
        );
    });
}

#[test]
fn a_fleet_rule_is_not_inherited_by_a_stack_that_pins_on_its_own() {
    block_on(async {
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let own = ImagePins::pinning(None, Some(image("caddy:2.10.0")));
        let fleet = pins(
            "tailscale/tailscale:v1.92.0",
            "caddy:2.11.0",
            rule(UpdateLevel::Major, CommitMode::PullRequest),
        );
        let target = goal(fleet, FLEET_FILE, vec![web_with_file(own, STACK_FILE)]);
        let bumps = run(&target, &pushes, &pulls).await;
        let homes: Vec<_> = bumps.iter().map(|bump| bump.home().clone()).collect();
        assert_eq!(homes, vec![PinHome::Fleet]);
    });
}

#[test]
fn a_rule_without_a_pin_in_its_file_looks_at_nothing() {
    block_on(async {
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let nothing = ImagePins::none().with_updates(rule(UpdateLevel::Major, CommitMode::Merge));
        let target = goal(nothing, FLEET_FILE, vec![]);
        let findings = UpdateScan::new(registry())
            .scan_pins(target.outcome().state())
            .await;
        assert!(
            findings
                .iter()
                .all(|found| *found.verdict() == Verdict::BuiltIn)
        );
        assert!(run(&target, &pushes, &pulls).await.is_empty());
    });
}

#[test]
fn a_sidecar_the_fleet_leaves_unpinned_is_listed_as_the_built_in_image_and_never_bumped() {
    block_on(async {
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let only_caddy = ImagePins::pinning(None, Some(image("caddy:2.10.0")))
            .with_updates(rule(UpdateLevel::Major, CommitMode::PullRequest));
        let target = goal(only_caddy, FLEET_FILE, vec![]);
        let findings = UpdateScan::new(registry())
            .scan_pins(target.outcome().state())
            .await;
        let rows: Vec<_> = findings.iter().collect();
        assert_eq!(rows.len(), 2);
        assert!(matches!(rows[0].verdict(), Verdict::NewerTag(_)));
        assert_eq!(rows[0].policy().policy(), "major");
        assert_eq!(*rows[1].verdict(), Verdict::BuiltIn);
        assert_eq!(rows[1].image().as_str(), "tailscale/tailscale:v1.104.7");
        let bumps = run(&target, &pushes, &pulls).await;
        assert_eq!(bumps.iter().count(), 1);
    });
}

#[test]
fn a_merge_rule_has_the_pull_request_merge_itself() {
    block_on(async {
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let target = fleet_goal(rule(UpdateLevel::Minor, CommitMode::Merge));
        let bumps = run(&target, &pushes, &pulls).await;
        let first = bumps.iter().next().unwrap();
        assert!(matches!(first.outcome(), BumpOutcome::Waiting(_)));
    });
}

#[test]
fn a_pin_the_registry_cannot_answer_for_is_never_written() {
    block_on(async {
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let fleet = pins(
            "example.org/other/thing:1.0.0",
            "example.org/other/else:1.0.0",
            rule(UpdateLevel::Minor, CommitMode::PullRequest),
        );
        let target = goal(fleet, FLEET_FILE, vec![]);
        assert!(run(&target, &pushes, &pulls).await.is_empty());
        assert!(pushes.changes.lock().unwrap().is_empty());
    });
}

#[test]
fn a_refused_push_is_reported_for_that_file_alone() {
    block_on(async {
        let pushes = Pushes {
            push: Push::Refuse,
            ..Pushes::default()
        };
        let pulls = Pulls::waiting();
        let target = fleet_goal(rule(UpdateLevel::Minor, CommitMode::PullRequest));
        let bumps = run(&target, &pushes, &pulls).await;
        let first = bumps.iter().next().unwrap();
        assert!(matches!(first.outcome(), BumpOutcome::Failed(_)));
        assert!(pulls.opened.lock().unwrap().is_empty());
    });
}
