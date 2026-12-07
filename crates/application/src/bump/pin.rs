//! Turns the newer sidecar images a scan found into pull requests that rewrite the pin in the
//! `aegis.toml` that holds it.
//!
//! A bump of a pin of the fleet file also moves the `tailscale` sidecar of Aegis's own stacks
//! (`aegis/agent`, `aegis/controller`), which bootstrap renders with a literal image: merging the
//! pull request then deploys them, and the deploy of the agent's own stack goes through the
//! self-upgrade handoff.

use aegis_domain::{
    CommitMode, CommitSha, ComposeSource, DesiredState, ImageRef, RepoPath, Sidecar, Stack,
};

use super::{BumpError, BumpOutcome, Bumper, Lines};
use crate::edit::ImageEdit;
use crate::fleet::Goal;
use crate::forge::{
    BranchName, Change, CommitMessage, Description, Forge, Proposal, Publisher, Replacement, Title,
};
use crate::pin_edit::PinEdit;
use crate::pin_updates::{PinFinding, PinFindings, PinHome};
use crate::source::Reason;
use crate::updates::{Registry, Verdict};

/// The name of the sidecar service in the compose files of Aegis's own stacks.
const SIDECAR_SERVICE: &str = "tailscale";

/// What came of bumping the pins of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinBump {
    home: PinHome,
    outcome: BumpOutcome,
}

impl PinBump {
    /// What came of bumping the pins `home` holds.
    #[must_use]
    pub const fn new(home: PinHome, outcome: BumpOutcome) -> Self {
        Self { home, outcome }
    }

    /// The file whose pins were bumped.
    #[must_use]
    pub const fn home(&self) -> &PinHome {
        &self.home
    }

    /// What came of it.
    #[must_use]
    pub const fn outcome(&self) -> &BumpOutcome {
        &self.outcome
    }
}

/// The pin bumps of one run, the fleet file first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinBumps(Vec<PinBump>);

impl PinBumps {
    /// The bumps in order.
    pub fn iter(&self) -> std::slice::Iter<'_, PinBump> {
        self.0.iter()
    }

    /// Whether nothing was bumped.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'bumps> IntoIterator for &'bumps PinBumps {
    type Item = &'bumps PinBump;
    type IntoIter = std::slice::Iter<'bumps, PinBump>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The findings of one file that call for a bump.
struct Found<'state>(Vec<&'state PinFinding>);

/// The findings of one file that call for a bump, and the file.
struct Group<'state> {
    home: &'state PinHome,
    found: Found<'state>,
}

const fn calls_for_bump(finding: &PinFinding) -> bool {
    matches!(
        finding.verdict(),
        Verdict::NewerTag(_) | Verdict::DigestChanged(_)
    )
}

fn groups_of(findings: &PinFindings) -> Vec<Group<'_>> {
    let mut groups: Vec<Group<'_>> = Vec::new();
    for finding in findings.iter().filter(|each| calls_for_bump(each)) {
        match groups.iter_mut().find(|group| group.home == finding.home()) {
            Some(group) => group.found.0.push(finding),
            None => groups.push(Group {
                home: finding.home(),
                found: Found(vec![finding]),
            }),
        }
    }
    groups
}

/// The file a group rewrites, its text and how its rule wants the bump committed.
struct Holder<'state> {
    home: &'state PinHome,
    path: RepoPath,
    text: &'state ComposeSource,
    mode: CommitMode,
}

/// A stack of a host and its directory in the repository.
struct Placed<'state> {
    stack: &'state Stack,
    directory: RepoPath,
}

fn stack_of<'state>(state: &'state DesiredState, home: &PinHome) -> Option<Placed<'state>> {
    let PinHome::Stack(site) = home else {
        return None;
    };
    let host = state
        .hosts()
        .iter()
        .find(|each| each.name() == site.host())?;
    let stack = host
        .stacks()
        .iter()
        .find(|each| each.name() == site.stack())?;
    let directory = RepoPath::hosts_root().join(site.host().as_str()).ok()?;
    let directory = directory.join(stack.name().as_str()).ok()?;
    Some(Placed { stack, directory })
}

fn holder_of<'state>(
    state: &'state DesiredState,
    home: &'state PinHome,
) -> Result<Holder<'state>, BumpError> {
    let held = match home {
        PinHome::Fleet => fleet_holder(state, home),
        PinHome::Stack(_) => stack_holder(state, home),
    };
    let missing = || {
        let said = "the file that holds the pin is not in the checked commit";
        BumpError::Nothing(Reason::new(&said))
    };
    held.ok_or_else(missing)
}

fn fleet_holder<'state>(
    state: &'state DesiredState,
    home: &'state PinHome,
) -> Option<Holder<'state>> {
    Some(Holder {
        home,
        path: RepoPath::reserved_root().listed("aegis.toml"),
        text: state.fleet_source()?,
        mode: state.fleet_images().updates().commit(),
    })
}

fn stack_holder<'state>(
    state: &'state DesiredState,
    home: &'state PinHome,
) -> Option<Holder<'state>> {
    let placed = stack_of(state, home)?;
    Some(Holder {
        home,
        path: placed.directory.listed("aegis.toml"),
        text: placed.stack.policy_source()?,
        mode: placed.stack.policy().pinned().updates().commit(),
    })
}

fn branch_of(home: &PinHome) -> BranchName {
    match home {
        PinHome::Fleet => BranchName::new("aegis/bump/images/fleet"),
        PinHome::Stack(site) => BranchName::new(format!(
            "aegis/bump/images/{}/{}",
            site.host(),
            site.stack()
        )),
    }
}

fn title_of(home: &PinHome) -> Title {
    match home {
        PinHome::Fleet => Title::new("Bump the sidecar images of the fleet"),
        PinHome::Stack(site) => Title::new(format!(
            "Bump the sidecar images of {} on {}",
            site.stack(),
            site.host()
        )),
    }
}

/// The rewrite of the files of one group so far.
struct Draft {
    text: ComposeSource,
    moved: Option<ImageRef>,
    own: Files,
    notes: Notes,
}

/// The files of Aegis's own stacks that follow the fleet's pin.
#[derive(Default)]
struct Files(Vec<Replacement>);

/// What was rewritten and what was left as it was.
#[derive(Default)]
struct Notes {
    applied: Lines,
    skipped: Lines,
}

impl Draft {
    fn new(text: &ComposeSource) -> Self {
        Self {
            text: text.clone(),
            moved: None,
            own: Files::default(),
            notes: Notes::default(),
        }
    }

    fn note(&mut self, name: &str, result: Result<(), BumpError>) {
        let line = |error: BumpError| format!("- `{name}` was left as it is: {error}");
        self.notes.skipped.0.extend(result.err().map(line));
    }

    fn accept(&mut self, finding: &PinFinding, edit: &PinEdit) -> Result<(), BumpError> {
        self.text = edit.apply(&self.text).map_err(BumpError::Pin)?;
        self.notes.applied.0.push(edit.summary());
        let tailscale = finding.sidecar() == Sidecar::Tailscale;
        let moved = tailscale.then(|| edit.onto().clone());
        self.moved = moved.or_else(|| self.moved.take());
        Ok(())
    }

    /// Keep the rewrite of `stack` of Aegis's own, or note why it was left as it is.
    fn absorb(&mut self, stack: &Stack, rewritten: Result<Replacement, BumpError>) {
        let name = format!("aegis/{}", stack.name());
        let kept = rewritten.map(|file| self.own.0.push(file));
        self.note(&name, kept);
    }

    /// The draft, unless no pin could be rewritten.
    fn applied(self) -> Result<Self, BumpError> {
        let nothing = BumpError::Nothing(Reason::new(&self.lines()));
        (!self.notes.applied.0.is_empty())
            .then_some(self)
            .ok_or(nothing)
    }

    fn lines(&self) -> String {
        let notes = &self.notes;
        let all = notes.applied.0.iter().chain(notes.skipped.0.iter());
        all.map(String::as_str).collect::<Vec<_>>().join("\n")
    }
}

/// Move the `tailscale` sidecar of every stack of Aegis's own onto the image the fleet pin moved
/// to.
fn follow(draft: &mut Draft, state: &DesiredState) {
    let Some(onto) = draft.moved.clone() else {
        return;
    };
    let edits = state.reserved().iter().filter_map(|stack| {
        let rewritten = sidecar_edit(stack, &onto)?;
        Some((stack, rewritten))
    });
    for (stack, rewritten) in edits {
        draft.absorb(stack, rewritten);
    }
}

/// The rewrite of the compose file of `stack` that puts its `tailscale` sidecar on `onto`, or
/// `None` when the stack runs no such sidecar of an image or already runs `onto`.
fn sidecar_edit(stack: &Stack, onto: &ImageRef) -> Option<Result<Replacement, BumpError>> {
    let services = stack.compose().services();
    let mut named = services
        .iter()
        .filter(|each| each.name().as_str() == SIDECAR_SERVICE);
    let sidecar = named.next()?;
    let from = sidecar.source().image()?;
    if from == onto {
        return None;
    }
    let edit = ImageEdit::new(sidecar.name().clone(), from.clone(), onto.clone());
    let path = RepoPath::reserved_root().join(stack.name().as_str()).ok()?;
    let rewritten = edit.apply(stack.compose_source());
    let file = rewritten.map(|text| Replacement::new(path.listed("compose.yaml"), text));
    Some(file.map_err(BumpError::Edit))
}

impl<Reg, Publish, Frg> Bumper<Reg, Publish, Frg>
where
    Reg: Registry + Sync,
    Publish: Publisher + Sync,
    Frg: Forge + Sync,
{
    /// Open or update one pull request for every file of `goal` that holds a pin with a newer
    /// image among `findings`. A failure for one file never stops the others.
    pub async fn bump_pins(&self, goal: &Goal, findings: &PinFindings) -> PinBumps {
        settle_all_pins(self, goal, &groups_of(findings)).await
    }

    async fn settle_pins(&self, goal: &Goal, group: &Group<'_>) -> PinBump {
        let reached = self.reach_pins(goal, group).await;
        let outcome = reached.unwrap_or_else(|error| BumpOutcome::Failed(Reason::new(&error)));
        PinBump::new(group.home.clone(), outcome)
    }

    async fn reach_pins(&self, goal: &Goal, group: &Group<'_>) -> Result<BumpOutcome, BumpError> {
        let state = goal.outcome().state();
        let holder = holder_of(state, group.home)?;
        let mut draft = Draft::new(holder.text);
        fill_pins(self, group, &mut draft).await;
        match group.home {
            PinHome::Fleet => follow(&mut draft, state),
            PinHome::Stack(_) => (),
        }
        let draft = draft.applied()?;
        let change = pin_change(goal.commit(), &holder, &draft);
        let published = self.ports.publisher.publish(&change).await;
        published.map_err(BumpError::Git)?;
        let base = self.base.clone();
        let proposal = Proposal::new(branch_of(group.home), base, title_of(group.home));
        let proposal = proposal.with_description(Description::new(draft.lines()));
        let request = self.ports.forge.propose(&proposal).await;
        let request = request.map_err(BumpError::Forge)?;
        Ok(self.conclude(holder.mode, request).await)
    }

    async fn record_pin(&self, draft: &mut Draft, finding: &PinFinding) {
        let step = self.pin_edit_of(finding).await;
        let applied = step.and_then(|edit| draft.accept(finding, &edit));
        draft.note(finding.sidecar().key(), applied);
    }

    async fn pin_edit_of(&self, finding: &PinFinding) -> Result<PinEdit, BumpError> {
        let onto = self.onto_of(finding.image(), finding.verdict()).await?;
        Ok(PinEdit::new(
            finding.sidecar(),
            finding.image().clone(),
            onto,
        ))
    }
}

/// Bump every group, one after the other.
async fn settle_all_pins<Reg, Publish, Frg>(
    bumper: &Bumper<Reg, Publish, Frg>,
    goal: &Goal,
    groups: &[Group<'_>],
) -> PinBumps
where
    Reg: Registry + Sync,
    Publish: Publisher + Sync,
    Frg: Forge + Sync,
{
    let mut done = Vec::new();
    for group in groups {
        done.push(bumper.settle_pins(goal, group).await);
    }
    PinBumps(done)
}

/// Edit every pin of the group, one after the other.
async fn fill_pins<Reg, Publish, Frg>(
    bumper: &Bumper<Reg, Publish, Frg>,
    group: &Group<'_>,
    draft: &mut Draft,
) where
    Reg: Registry + Sync,
    Publish: Publisher + Sync,
    Frg: Forge + Sync,
{
    for finding in &group.found.0 {
        bumper.record_pin(draft, finding).await;
    }
}

fn pin_change(commit: &CommitSha, holder: &Holder<'_>, draft: &Draft) -> Change {
    let replacement = Replacement::new(holder.path.clone(), draft.text.clone());
    let message = format!("{}\n\n{}\n", title_of(holder.home), draft.lines());
    let change = Change::new(commit.clone(), branch_of(holder.home), replacement);
    let change = draft
        .own
        .0
        .iter()
        .fold(change, |all, file| all.with_replacement(file.clone()));
    change.with_message(CommitMessage::new(message))
}
