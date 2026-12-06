//! Bumping newer images into pull requests through the publisher and forge ports, with in-memory
//! fakes.

use std::collections::BTreeMap;
use std::future::{Future, ready};
use std::sync::Mutex;

use aegis_application::{
    BranchName, BumpOutcome, BumpPorts, Bumper, Bumps, Change, Forge, ForgeError, GitError, Goal,
    Merging, Outcome, Proposal, Publisher, PullNode, PullNumber, PullRequest, PullUrl, Reason,
    Registry, RegistryError, UpdateScan,
};
use aegis_domain::{
    CommitMode, CommitSha, ComposeSource, ComposeSummary, DesiredState, Digest, Host, HostName,
    Hosts, ImageAddress, ImageRef, Rejections, Selection, Service, ServiceName, ServiceRule,
    ServiceRules, ServiceSource, Services, Stack, StackDefinition, StackIdentity, StackKind,
    StackName, StackPolicy, StackState, Stacks, TagName, TagNames, TailnetNodes, TailnetTags,
    UpdateLevel, UpdatePolicy, UpdateRule, Volumes,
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

const COMPOSE: &str =
    "services:\n  db:\n    image: postgres:16.1\n  cache:\n    image: redis:7@sha256:aa\n";

#[cfg(test)]
fn image_service(name: &str, image: &str) -> Service {
    let image = Some(ImageRef::new(image).unwrap());
    let source = ServiceSource::new(image, None);
    Service::new(ServiceName::new(name).unwrap(), source)
}

#[cfg(test)]
fn stack(name: &str, text: &str, update: UpdatePolicy) -> Stack {
    let services = vec![
        image_service("db", "postgres:16.1"),
        image_service("cache", "redis:7@sha256:aa"),
    ];
    let compose = ComposeSummary::new(Services::new(services), Volumes::default());
    let policy = StackPolicy::new(
        TailnetNodes::default(),
        TailnetTags::default(),
        StackState::Active,
    )
    .with_update(update);
    let definition = StackDefinition::new(policy, ComposeSource::new(text), compose);
    let identity = StackIdentity::new(StackName::new(name).unwrap(), StackKind::Host);
    Stack::new(identity, definition)
}

#[cfg(test)]
fn goal(stacks: Vec<Stack>) -> Goal {
    let host = Host::new(HostName::new("alpha").unwrap(), Stacks::new(stacks));
    let state = DesiredState::new(Hosts::new(vec![host]), Stacks::default());
    let commit = CommitSha::new("abcdef0").unwrap();
    Goal::new(commit, Outcome::new(state, Rejections::default()))
}

#[cfg(test)]
fn minor(commit: CommitMode) -> UpdatePolicy {
    let rule = UpdateRule::new(Selection::Level(UpdateLevel::Minor)).committing(commit);
    UpdatePolicy::new(rule)
}

#[cfg(test)]
fn registry() -> MemoryRegistry {
    let mut registry = MemoryRegistry::with("library/postgres", &["16.1", "16.4"], "sha256:pg");
    registry.tags.insert("library/redis".to_owned(), vec!["7"]);
    registry
        .digests
        .insert("library/redis".to_owned(), "sha256:bb");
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
async fn run(goal: &Goal, pushes: &Pushes, pulls: &Pulls) -> Bumps {
    let findings = UpdateScan::new(registry())
        .scan(goal.outcome().state())
        .await;
    let ports = BumpPorts::new(registry(), pushes, pulls);
    let base = BranchName::new("main");
    Bumper::new(ports, base).bump(goal, &findings).await
}

#[cfg(test)]
fn outcomes(bumps: &Bumps) -> Vec<BumpOutcome> {
    bumps.iter().map(|bump| bump.outcome().clone()).collect()
}

#[cfg(test)]
fn url() -> PullUrl {
    PullUrl::new("https://forge.test/pulls/7")
}

#[test]
fn a_newer_tag_and_a_moved_digest_become_one_pull_request_for_the_stack() {
    block_on(async {
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let target = goal(vec![stack("web", COMPOSE, minor(CommitMode::PullRequest))]);
        let bumps = run(&target, &pushes, &pulls).await;
        assert_eq!(outcomes(&bumps), vec![BumpOutcome::Proposed(url())]);
        let changes = pushes.changes.lock().unwrap().clone();
        assert_eq!(changes.len(), 1);
        let change = &changes[0];
        assert_eq!(change.branch().as_str(), "aegis/bump/alpha/web");
        assert_eq!(change.base().as_str(), "abcdef0");
        assert_eq!(
            change.replacement().path().as_str(),
            "hosts/alpha/web/compose.yaml"
        );
        let text = change.replacement().content().as_str();
        assert!(text.contains("image: postgres:16.4\n"));
        assert!(text.contains("image: redis:7@sha256:bb\n"));
        let opened = pulls.opened.lock().unwrap().clone();
        assert_eq!(opened[0].head().as_str(), "aegis/bump/alpha/web");
        assert_eq!(opened[0].base().as_str(), "main");
    });
}

#[test]
fn merge_mode_asks_the_pull_request_to_merge_itself() {
    block_on(async {
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let target = goal(vec![stack("web", COMPOSE, minor(CommitMode::Merge))]);
        let bumps = run(&target, &pushes, &pulls).await;
        assert_eq!(outcomes(&bumps), vec![BumpOutcome::Waiting(url())]);
        let merged = Pulls {
            merging: Ok(Merging::Merged),
            ..Pulls::waiting()
        };
        let bumps = run(&target, &Pushes::default(), &merged).await;
        assert_eq!(outcomes(&bumps), vec![BumpOutcome::Merged(url())]);
    });
}

#[test]
fn a_service_that_wants_a_person_to_merge_keeps_the_whole_stack_in_pull_request_mode() {
    block_on(async {
        let own = UpdateRule::new(Selection::Level(UpdateLevel::Minor));
        let services = ServiceRules::new(vec![ServiceRule::new(
            ServiceName::new("cache").unwrap(),
            own,
        )]);
        let policy = minor(CommitMode::Merge).with_services(services);
        let target = goal(vec![stack("web", COMPOSE, policy)]);
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let bumps = run(&target, &pushes, &pulls).await;
        assert_eq!(outcomes(&bumps), vec![BumpOutcome::Proposed(url())]);
    });
}

#[test]
fn a_merge_that_cannot_be_set_leaves_the_pull_request_open_and_says_why() {
    block_on(async {
        let pulls = Pulls {
            merging: Err(ForgeError::Denied),
            ..Pulls::waiting()
        };
        let target = goal(vec![stack("web", COMPOSE, minor(CommitMode::Merge))]);
        let bumps = run(&target, &Pushes::default(), &pulls).await;
        let found = outcomes(&bumps);
        assert_eq!(found.len(), 1);
        assert!(matches!(&found[0], BumpOutcome::Failed(reason)
            if reason.to_string().contains("https://forge.test/pulls/7")));
    });
}

#[test]
fn manual_and_current_stacks_open_nothing() {
    block_on(async {
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let manual = stack("web", COMPOSE, UpdatePolicy::default());
        let bumps = run(&goal(vec![manual]), &pushes, &pulls).await;
        assert!(bumps.is_empty());
        assert!(pushes.changes.lock().unwrap().is_empty());
        assert!(pulls.opened.lock().unwrap().is_empty());
    });
}

#[test]
fn one_stack_that_cannot_be_rewritten_does_not_stop_the_others() {
    block_on(async {
        let flow = "services: {db: {image: postgres:16.1}}\n";
        let broken = stack("broken", flow, minor(CommitMode::PullRequest));
        let sound = stack("sound", COMPOSE, minor(CommitMode::PullRequest));
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let bumps = run(&goal(vec![broken, sound]), &pushes, &pulls).await;
        let found = outcomes(&bumps);
        assert!(matches!(found[0], BumpOutcome::Failed(_)));
        assert_eq!(found[1], BumpOutcome::Proposed(url()));
        assert_eq!(pushes.changes.lock().unwrap().len(), 1);
    });
}

#[test]
fn a_service_that_cannot_be_rewritten_is_noted_and_the_others_still_go() {
    block_on(async {
        let text = "services:\n  db:\n    image: &pg postgres:16.1\n  cache:\n    image: redis:7@sha256:aa\n";
        let target = goal(vec![stack("web", text, minor(CommitMode::PullRequest))]);
        let (pushes, pulls) = (Pushes::default(), Pulls::waiting());
        let bumps = run(&target, &pushes, &pulls).await;
        assert_eq!(outcomes(&bumps), vec![BumpOutcome::Proposed(url())]);
        let opened = pulls.opened.lock().unwrap().clone();
        let note = opened[0].description().as_str();
        assert!(note.contains("`db` was left as it is"));
        assert!(note.contains("`cache`"));
    });
}

#[test]
fn a_refused_push_is_a_failure_of_that_stack_and_opens_no_pull_request() {
    block_on(async {
        let pushes = Pushes {
            push: Push::Refuse,
            ..Pushes::default()
        };
        let pulls = Pulls::waiting();
        let target = goal(vec![stack("web", COMPOSE, minor(CommitMode::PullRequest))]);
        let bumps = run(&target, &pushes, &pulls).await;
        assert!(matches!(outcomes(&bumps)[0], BumpOutcome::Failed(_)));
        assert!(pulls.opened.lock().unwrap().is_empty());
    });
}
