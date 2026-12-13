//! Turns the newer images a scan found into pull requests that rewrite the pinned image in git.

use aegis_domain::{
    CommitMode, CommitSha, ComposeSource, DesiredState, Digest, HostName, Image, ImageRef,
    RepoPath, Stack, StackKind, StackName, TagName, Unchecked, ValueError, retarget,
};

use crate::deploy::GitError;
use crate::edit::{EditError, ImageEdit};
use crate::fleet::Goal;
use crate::forge::{
    BranchName, Change, CommitMessage, Description, Forge, ForgeError, Merging, Proposal,
    Publisher, PullRequest, PullUrl, Replacement, Title,
};
use crate::pin_edit::PinEditError;
use crate::source::Reason;
use crate::updates::{Finding, Findings, Registry, RegistryError, Verdict};

/// The directory of the compose file of every stack is `hosts/<host>/<stack>/`.
const COMPOSE_FILE: &str = "compose.yaml";

/// What came of bumping the images of one stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BumpOutcome {
    /// A pull request is open and waits for a person to merge it.
    Proposed(PullUrl),
    /// A pull request is open and merges itself once the repository's checks pass.
    Waiting(PullUrl),
    /// A pull request was opened and merged at once.
    Merged(PullUrl),
    /// The bump did not reach git, for this reason.
    Failed(Reason),
}

/// The bump of one stack of one host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackBump {
    host: HostName,
    stack: StackName,
    outcome: BumpOutcome,
}

impl StackBump {
    /// What came of bumping `stack` of `host`.
    #[must_use]
    pub const fn new(host: HostName, stack: StackName, outcome: BumpOutcome) -> Self {
        Self {
            host,
            stack,
            outcome,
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

    /// What came of it.
    #[must_use]
    pub const fn outcome(&self) -> &BumpOutcome {
        &self.outcome
    }
}

/// The bumps of one run, in host and stack order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bumps(Vec<StackBump>);

impl Bumps {
    /// Wrap `bumps`, keeping their order.
    #[must_use]
    pub const fn new(bumps: Vec<StackBump>) -> Self {
        Self(bumps)
    }

    /// The bumps in order.
    pub fn iter(&self) -> std::slice::Iter<'_, StackBump> {
        self.0.iter()
    }

    /// The number of bumps.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether nothing was bumped.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'bumps> IntoIterator for &'bumps Bumps {
    type Item = &'bumps StackBump;
    type IntoIter = std::slice::Iter<'bumps, StackBump>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Why the images of a stack could not be bumped.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
enum BumpError {
    #[error("{0}")]
    Registry(RegistryError),
    #[error("the service names no image that can be checked: {0}")]
    Unchecked(Unchecked),
    #[error("{0}")]
    Edit(EditError),
    #[error("{0}")]
    Pin(PinEditError),
    #[error("no service of the stack could be rewritten: {0}")]
    Nothing(Reason),
    #[error("a new image reference is not valid")]
    Value(ValueError),
    #[error("{0}")]
    Git(GitError),
    #[error("{0}")]
    Forge(ForgeError),
}

mod pin;

pub use pin::{PinBump, PinBumps};

/// What a bump needs from outside.
#[derive(Debug)]
pub struct BumpPorts<Reg, Publish, Frg> {
    registry: Reg,
    publisher: Publish,
    forge: Frg,
}

impl<Reg, Publish, Frg> BumpPorts<Reg, Publish, Frg> {
    /// The registry to read digests from, the publisher that pushes branches and the forge that
    /// opens pull requests.
    #[must_use]
    pub const fn new(registry: Reg, publisher: Publish, forge: Frg) -> Self {
        Self {
            registry,
            publisher,
            forge,
        }
    }
}

/// Puts the newer images of a scan into pull requests against a branch.
#[derive(Debug)]
pub struct Bumper<Reg, Publish, Frg> {
    ports: BumpPorts<Reg, Publish, Frg>,
    base: BranchName,
}

impl<Reg, Publish, Frg> Bumper<Reg, Publish, Frg> {
    /// A bumper that opens its pull requests against `base`.
    #[must_use]
    pub const fn new(ports: BumpPorts<Reg, Publish, Frg>, base: BranchName) -> Self {
        Self { ports, base }
    }
}

/// A stack and the host it runs on.
#[derive(Clone, Copy)]
struct Placed<'state> {
    host: &'state HostName,
    stack: &'state Stack,
}

/// A stack of a host with the findings that call for a bump.
struct Group<'state> {
    placed: Placed<'state>,
    found: Picked<'state>,
}

/// The findings of one stack that name a newer tag or a new digest.
struct Picked<'state>(Vec<&'state Finding>);

/// The tag an image moves to and the digest it then pins.
struct Pin {
    tag: TagName,
    digest: Option<Digest>,
}

/// An edit of one service and how its rule wants the bump committed.
struct Step {
    edit: ImageEdit,
    mode: CommitMode,
}

/// The lines of a description, one for each service.
#[derive(Debug, Default)]
struct Lines(Vec<String>);

/// The rewrite of a compose file so far.
struct Draft {
    text: ComposeSource,
    applied: Lines,
    skipped: Lines,
    mode: CommitMode,
}

/// The mode of a stack: it merges itself only when every service it bumps says so.
const fn narrowed(stack: CommitMode, service: CommitMode) -> CommitMode {
    match service {
        CommitMode::PullRequest => CommitMode::PullRequest,
        CommitMode::Merge => stack,
    }
}

impl Draft {
    fn new(text: &ComposeSource) -> Self {
        Self {
            text: text.clone(),
            applied: Lines::default(),
            skipped: Lines::default(),
            mode: CommitMode::Merge,
        }
    }

    /// Keep the edit of `outcome`, or note why the service of `finding` was left as it is.
    fn record(&mut self, finding: &Finding, outcome: Result<Step, BumpError>) {
        let applied = outcome.and_then(|step| self.accept(&step));
        let name = finding.site().service();
        let note = |error: BumpError| format!("- `{name}` was left as it is: {error}");
        let noted = applied.err().map(note);
        self.skipped.0.extend(noted);
    }

    fn accept(&mut self, step: &Step) -> Result<(), BumpError> {
        self.text = step.edit.apply(&self.text).map_err(BumpError::Edit)?;
        self.applied.0.push(step.edit.summary());
        self.mode = narrowed(self.mode, step.mode);
        Ok(())
    }

    /// The draft, unless no service could be rewritten.
    fn applied(self) -> Result<Self, BumpError> {
        let nothing = BumpError::Nothing(Reason::new(&self.lines()));
        (!self.applied.0.is_empty()).then_some(self).ok_or(nothing)
    }

    fn lines(&self) -> String {
        let all = self.applied.0.iter().chain(self.skipped.0.iter());
        all.map(String::as_str).collect::<Vec<_>>().join("\n")
    }
}

/// Whether `finding` is one of `stack` of `host` that calls for a bump.
fn belongs(finding: &Finding, placed: Placed<'_>) -> bool {
    let site = finding.site();
    let called = matches!(
        finding.verdict(),
        Verdict::NewerTag(_) | Verdict::DigestChanged(_)
    );
    site.host() == placed.host && site.stack() == placed.stack.name() && called
}

impl<'state> Group<'state> {
    fn from_placed(placed: Placed<'state>, findings: &'state Findings) -> Self {
        let found = findings.iter().filter(|finding| belongs(finding, placed));
        Self {
            placed,
            found: Picked(found.collect()),
        }
    }

    const fn is_empty(&self) -> bool {
        self.found.0.is_empty()
    }

    fn branch(&self) -> BranchName {
        let Placed { host, stack } = self.placed;
        BranchName::new(format!("aegis/bump/{host}/{}", stack.name()))
    }

    fn path(&self) -> Result<RepoPath, ValueError> {
        let root = RepoPath::hosts_root().join(self.placed.host.as_str())?;
        let directory = root.join(self.placed.stack.name().as_str())?;
        Ok(directory.listed(COMPOSE_FILE))
    }

    fn title(&self) -> Title {
        let Placed { host, stack } = self.placed;
        Title::new(format!("Bump images of {} on {host}", stack.name()))
    }
}

/// The stacks of the user that have a newer image among `findings`.
fn groups_of<'state>(
    state: &'state DesiredState,
    findings: &'state Findings,
) -> Vec<Group<'state>> {
    let hosts = state.hosts().iter();
    let stacks = hosts.flat_map(|host| {
        let name = host.name();
        host.stacks()
            .iter()
            .map(move |stack| Placed { host: name, stack })
    });
    let own = stacks.filter(|placed| placed.stack.kind() == StackKind::Host);
    let groups = own.map(|placed| Group::from_placed(placed, findings));
    groups.filter(|group| !group.is_empty()).collect()
}

/// Bump every group, one after the other.
async fn settle_all<Reg, Publish, Frg>(
    bumper: &Bumper<Reg, Publish, Frg>,
    commit: &CommitSha,
    groups: &[Group<'_>],
) -> Bumps
where
    Reg: Registry + Sync,
    Publish: Publisher + Sync,
    Frg: Forge + Sync,
{
    let mut done = Vec::new();
    for group in groups {
        done.push(bumper.settle(commit, group).await);
    }
    Bumps::new(done)
}

/// Edit every service of the group, one after the other.
async fn rewrite_all<Reg, Publish, Frg>(
    bumper: &Bumper<Reg, Publish, Frg>,
    group: &Group<'_>,
) -> Draft
where
    Reg: Registry + Sync,
    Publish: Publisher + Sync,
    Frg: Forge + Sync,
{
    let mut draft = Draft::new(group.placed.stack.compose_source());
    for finding in &group.found.0 {
        let step = bumper.step(group, finding).await;
        draft.record(finding, step);
    }
    draft
}

fn merge_failed(url: &PullUrl, error: &ForgeError) -> BumpOutcome {
    let said = format!("{url} stays open, it could not be set to merge: {error}");
    BumpOutcome::Failed(Reason::new(&said))
}

const fn merged(url: PullUrl, merging: Merging) -> BumpOutcome {
    match merging {
        Merging::Waiting => BumpOutcome::Waiting(url),
        Merging::Merged => BumpOutcome::Merged(url),
    }
}

impl<Reg, Publish, Frg> Bumper<Reg, Publish, Frg>
where
    Reg: Registry + Sync,
    Publish: Publisher + Sync,
    Frg: Forge + Sync,
{
    /// Open or update one pull request for every stack of `goal` that has a newer image among
    /// `findings`. A failure of one stack never stops the others.
    pub async fn bump(&self, goal: &Goal, findings: &Findings) -> Bumps {
        let groups = groups_of(goal.outcome().state(), findings);
        settle_all(self, goal.commit(), &groups).await
    }

    async fn settle(&self, commit: &CommitSha, group: &Group<'_>) -> StackBump {
        let reached = self.reach(commit, group).await;
        let outcome = reached.unwrap_or_else(|error| BumpOutcome::Failed(Reason::new(&error)));
        let Placed { host, stack } = group.placed;
        StackBump::new(host.clone(), stack.name().clone(), outcome)
    }

    async fn reach(&self, commit: &CommitSha, group: &Group<'_>) -> Result<BumpOutcome, BumpError> {
        let draft = rewrite_all(self, group).await.applied()?;
        let change = change_of(commit, group, &draft).map_err(BumpError::Value)?;
        let published = self.ports.publisher.publish(&change).await;
        published.map_err(BumpError::Git)?;
        let proposal = self.proposal(group, &draft);
        let request = self.ports.forge.propose(&proposal).await;
        let request = request.map_err(BumpError::Forge)?;
        Ok(self.conclude(draft.mode, request).await)
    }

    fn proposal(&self, group: &Group<'_>, draft: &Draft) -> Proposal {
        let proposal = Proposal::new(group.branch(), self.base.clone(), group.title());
        proposal.with_description(Description::new(draft.lines()))
    }

    async fn conclude(&self, mode: CommitMode, request: PullRequest) -> BumpOutcome {
        match mode {
            CommitMode::PullRequest => BumpOutcome::Proposed(request.url().clone()),
            CommitMode::Merge => self.merge(&request).await,
        }
    }

    async fn merge(&self, request: &PullRequest) -> BumpOutcome {
        let url = request.url().clone();
        let merging = self.ports.forge.merge_when_ready(request).await;
        merging.map_or_else(
            |error| merge_failed(&url, &error),
            |done| merged(url.clone(), done),
        )
    }

    /// The edit of the service of `finding` and the mode its rule asks for.
    async fn step(&self, group: &Group<'_>, finding: &Finding) -> Result<Step, BumpError> {
        let service = finding.site().service();
        let rule = group.placed.stack.policy().update().rule_for(service);
        let edit = self.edit_of(finding).await?;
        Ok(Step {
            edit,
            mode: rule.commit(),
        })
    }

    async fn edit_of(&self, finding: &Finding) -> Result<ImageEdit, BumpError> {
        let reference = finding
            .image()
            .ok_or(BumpError::Unchecked(Unchecked::Malformed))?;
        let onto = self.onto_of(reference, finding.verdict()).await?;
        let service = finding.site().service().clone();
        Ok(ImageEdit::new(service, reference.clone(), onto))
    }

    /// The image `reference` becomes under `verdict`.
    async fn onto_of(
        &self,
        reference: &ImageRef,
        verdict: &Verdict,
    ) -> Result<ImageRef, BumpError> {
        let image = Image::parse(reference).map_err(BumpError::Unchecked)?;
        let pin = self.pin_of(&image, verdict).await?;
        let moved = retarget(reference, &pin.tag, pin.digest.as_ref());
        moved.map_err(BumpError::Value)
    }

    async fn pin_of(&self, image: &Image, verdict: &Verdict) -> Result<Pin, BumpError> {
        match verdict {
            Verdict::NewerTag(tag) => self.pin_of_tag(image, tag).await,
            Verdict::DigestChanged(digest) => Ok(Pin {
                tag: image.tag().clone(),
                digest: Some(digest.clone()),
            }),
            _ => Ok(Pin {
                tag: image.tag().clone(),
                digest: image.digest().cloned(),
            }),
        }
    }

    /// The new tag, with the digest it points at when the image pins one.
    async fn pin_of_tag(&self, image: &Image, tag: &TagName) -> Result<Pin, BumpError> {
        let digest = match image.digest() {
            Some(_) => Some(self.ports.registry.digest(image.address(), tag).await),
            None => None,
        };
        Ok(Pin {
            tag: tag.clone(),
            digest: digest.transpose().map_err(BumpError::Registry)?,
        })
    }
}

fn change_of(commit: &CommitSha, group: &Group<'_>, draft: &Draft) -> Result<Change, ValueError> {
    let replacement = Replacement::new(group.path()?, draft.text.clone());
    let message = format!("{}\n\n{}\n", group.title(), draft.lines());
    let change = Change::new(commit.clone(), group.branch(), replacement);
    Ok(change.with_message(CommitMessage::new(message)))
}
