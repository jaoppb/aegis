//! The reconcile use case: move the checkout to a commit, load and validate the host's stacks, and
//! bring each valid one up. A failing stack never blocks the others.

use std::fmt;
use std::future::Future;

use aegis_domain::{
    Ceiling, CommitSha, Deployment, Detail, Host, HostName, HostPaths, NodeLabel, Origin,
    ProjectName, ProjectNames, Rejection, RepoPath, Report, ReservedStacks, Stack, StackName,
    StackReport, StackReports, StackState, Tombstone, TombstoneError, ValueError, mounted_paths,
};

use crate::deploy::{
    BuiltServices, Checkout, ComposeRunner, DeployRequest, Extras, GitError, Target,
};
use crate::events::{Count, Event, Events, PurgeKind, Quiet, ReconcileEvent, SweepSkip};
use crate::loader::load_desired_state;
use crate::outcome::Outcome;
use crate::parse::StackParser;
use crate::placement::node_is_held;
use crate::privilege::enforce_ceiling;
use crate::purge::{Removal, Retain};
use crate::sidecar::Exposure;
use crate::source::RepoSource;
use crate::validate::{EncryptionCheck, validate_desired_state};

/// The reconcile could not start: the checkout is not at the commit, so nothing is known about the
/// stacks.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReconcileError {
    /// The checkout could not be moved to the commit.
    #[error("{0}")]
    Checkout(#[source] GitError),
}

/// The repository checkout as the loader and the validator read it.
pub struct Repository {
    source: Box<dyn RepoSource + Send + Sync>,
    parser: Box<dyn StackParser + Send + Sync>,
    check: Box<dyn EncryptionCheck + Send + Sync>,
    ceiling: Option<Ceiling>,
}

impl fmt::Debug for Repository {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Repository")
    }
}

impl Repository {
    /// A repository read through `source`, `parser` and `check`.
    #[must_use]
    pub fn new<Source, Parser, Check>(source: Source, parser: Parser, check: Check) -> Self
    where
        Source: RepoSource + Send + Sync + 'static,
        Parser: StackParser + Send + Sync + 'static,
        Check: EncryptionCheck + Send + Sync + 'static,
    {
        Self {
            source: Box::new(source),
            parser: Box::new(parser),
            check: Box::new(check),
            ceiling: None,
        }
    }

    /// The same repository that rejects a stack declaring more devices or capabilities than
    /// `ceiling` allows. Without one the declarations are not capped (#178).
    #[must_use]
    pub fn with_ceiling(self, ceiling: Ceiling) -> Self {
        Self {
            ceiling: Some(ceiling),
            ..self
        }
    }

    /// Load the stacks of the repository and validate them: the stacks that will be deployed, and
    /// the ones that were rejected with every violation each one has.
    #[must_use]
    pub fn load(&self) -> Outcome {
        let loaded = load_desired_state(&*self.source, &*self.parser);
        let validated = validate_desired_state(&loaded, &*self.source, &*self.check);
        match &self.ceiling {
            Some(ceiling) => enforce_ceiling(&validated, ceiling),
            None => validated,
        }
    }
}

/// The ports a reconcile works through.
#[derive(Debug)]
pub struct ReconcilePorts<Git, Docker, Recorder = Quiet> {
    git: Git,
    compose: Docker,
    repository: Repository,
    events: Recorder,
}

impl<Git, Docker> ReconcilePorts<Git, Docker> {
    /// The ports: `git` moves the checkout, `compose` runs stacks, `repository` reads them. The
    /// decisions of the reconcile go unreported until [`ReconcilePorts::with_events`].
    #[must_use]
    pub const fn new(git: Git, compose: Docker, repository: Repository) -> Self {
        Self {
            git,
            compose,
            repository,
            events: Quiet,
        }
    }
}

impl<Git, Docker, Recorder> ReconcilePorts<Git, Docker, Recorder> {
    /// The same ports that report each decision of the reconcile to `events`.
    #[must_use]
    pub fn with_events<Next: Events>(self, events: Next) -> ReconcilePorts<Git, Docker, Next> {
        ReconcilePorts {
            git: self.git,
            compose: self.compose,
            repository: self.repository,
            events,
        }
    }
}

/// Converges one host to a commit.
pub trait Reconcile {
    /// Move to `commit` and deploy the host's valid stacks.
    ///
    /// # Errors
    ///
    /// Returns a [`ReconcileError`] when the checkout cannot be moved to `commit`.
    fn reconcile(
        &self,
        commit: CommitSha,
    ) -> impl Future<Output = Result<Report, ReconcileError>> + Send;

    /// Move to `commit` and deploy only the stack `stack` of the host, leaving the others and
    /// the orphan sweep alone. The report lists that stack alone.
    ///
    /// # Errors
    ///
    /// Returns a [`ReconcileError`] when the checkout cannot be moved to `commit`.
    fn reconcile_only(
        &self,
        commit: CommitSha,
        stack: StackName,
    ) -> impl Future<Output = Result<Report, ReconcileError>> + Send;
}

/// Reconciles the stacks of one host.
#[derive(Debug)]
pub struct Reconciler<Git, Docker, Removing = Retain, Recorder = Quiet> {
    host: HostName,
    ports: ReconcilePorts<Git, Docker, Recorder>,
    reserved: ReservedStacks,
    removal: Removing,
}

impl<Git, Docker, Recorder> Reconciler<Git, Docker, Retain, Recorder> {
    /// A reconciler for `host` working through `ports`. It keeps removed stacks running as they
    /// are and refuses tombstones until [`Reconciler::with_removal`] gives it removal.
    #[must_use]
    pub const fn new(host: HostName, ports: ReconcilePorts<Git, Docker, Recorder>) -> Self {
        Self {
            host,
            ports,
            reserved: ReservedStacks::new(Vec::new()),
            removal: Retain,
        }
    }
}

impl<Git, Docker, Removing, Recorder> Reconciler<Git, Docker, Removing, Recorder> {
    /// The same reconciler that takes removed stacks down and carries out tombstones with
    /// `removal`.
    #[must_use]
    pub fn with_removal<Next: Removal>(
        self,
        removal: Next,
    ) -> Reconciler<Git, Docker, Next, Recorder> {
        Reconciler {
            host: self.host,
            ports: self.ports,
            reserved: self.reserved,
            removal,
        }
    }

    /// The same reconciler that also deploys the `reserved` stacks of the `aegis/` directory. A
    /// host deploys none of them unless it opts in.
    #[must_use]
    pub fn with_reserved(self, reserved: ReservedStacks) -> Self {
        Self { reserved, ..self }
    }

    const fn scope<'scope>(&'scope self, only: Option<&'scope StackName>) -> Scope<'scope> {
        Scope {
            host: &self.host,
            reserved: &self.reserved,
            only,
        }
    }
}

impl<Git, Docker, Removing, Recorder> Reconcile for Reconciler<Git, Docker, Removing, Recorder>
where
    Git: Checkout + Sync,
    Docker: ComposeRunner + Sync,
    Removing: Removal + Sync,
    Recorder: Events + Sync,
{
    async fn reconcile(&self, commit: CommitSha) -> Result<Report, ReconcileError> {
        self.converge(commit, None).await
    }

    async fn reconcile_only(
        &self,
        commit: CommitSha,
        stack: StackName,
    ) -> Result<Report, ReconcileError> {
        self.converge(commit, Some(&stack)).await
    }
}

impl<Git, Docker, Removing, Recorder> Reconciler<Git, Docker, Removing, Recorder>
where
    Git: Checkout + Sync,
    Docker: ComposeRunner + Sync,
    Removing: Removal + Sync,
    Recorder: Events + Sync,
{
    /// Move to `commit`, then deploy the stacks of the scope: all of them, or only `only`.
    async fn converge(
        &self,
        commit: CommitSha,
        only: Option<&StackName>,
    ) -> Result<Report, ReconcileError> {
        let git = self.ports.git.sync(&commit);
        git.await.map_err(ReconcileError::Checkout)?;
        let outcome = self.ports.repository.load();
        let scope = self.scope(only);
        let units = units(&outcome, &scope);
        let run = Run {
            compose: &self.ports.compose,
            events: &self.ports.events,
            commit: &commit,
        };
        let (agent, others): (Vec<_>, Vec<_>) = units.into_iter().partition(Unit::is_agent);
        let mut stacks = deploy_all(&run, &others).await;
        stacks.extend(invalid(&outcome, &scope, &self.ports.events));
        stacks.extend(self.removals(&outcome, &scope).await);
        stacks.extend(deploy_all(&run, &agent).await);
        let origin = Origin::new(self.host.clone(), commit);
        Ok(Report::new(origin, stacks.into_iter().collect()))
    }

    /// The tombstones carried out, then the projects the repository no longer declares taken
    /// down. Nothing is taken down when the repository could not be read completely, and a sync
    /// of one stack takes nothing down but that stack's own tombstone.
    async fn removals(&self, outcome: &Outcome, scope: &Scope<'_>) -> Vec<StackReport> {
        let pass = Pass {
            removal: &self.removal,
            outcome,
            scope,
            events: &self.ports.events,
        };
        let mut reports = purge_all(&pass).await;
        reports.extend(sweep(&pass).await);
        reports
    }
}

/// One reconcile's removal: what removes, what the repository says, which host it is and who hears
/// the decisions.
struct Pass<'pass, Removing, Recorder> {
    removal: &'pass Removing,
    outcome: &'pass Outcome,
    scope: &'pass Scope<'pass>,
    events: &'pass Recorder,
}

impl<Removing, Recorder: Events> Pass<'_, Removing, Recorder> {
    fn report(&self, event: ReconcileEvent) {
        self.events.record(&Event::Reconcile(event));
    }
}

async fn purge_all<Removing: Removal + Sync, Recorder: Events + Sync>(
    pass: &Pass<'_, Removing, Recorder>,
) -> Vec<StackReport> {
    let mut reports = Vec::new();
    for attempt in tombstones(pass.outcome, pass.scope) {
        reports.push(purge_one(pass, attempt).await);
    }
    reports
}

async fn purge_one<Removing: Removal + Sync, Recorder: Events + Sync>(
    pass: &Pass<'_, Removing, Recorder>,
    attempt: Result<Tombstone, Refused>,
) -> StackReport {
    match attempt {
        Ok(tombstone) => carry_out(pass, tombstone).await,
        Err(refused) => {
            pass.report(ReconcileEvent::PurgeRefused {
                directory: refused.directory.clone(),
                reason: refused.reason.clone(),
            });
            refused.report()
        }
    }
}

async fn carry_out<Removing: Removal + Sync, Recorder: Events + Sync>(
    pass: &Pass<'_, Removing, Recorder>,
    tombstone: Tombstone,
) -> StackReport {
    let directory = tombstone.directory().clone();
    if paths_unverifiable(pass.outcome, &tombstone, pass.scope) {
        let reason = "stacks of this host are rejected, so their paths are unknown";
        pass.report(ReconcileEvent::PurgeDeferred {
            directory: directory.clone(),
        });
        return StackReport::new(directory, Deployment::Failed(Detail::new(reason)));
    }
    let taken = taken_by_others(pass.outcome, &tombstone);
    let tombstone = keeping_held_nodes(pass, tombstone);
    let deployment = pass.removal.purge(&tombstone, &taken).await;
    let outcome = purge_kind(&deployment);
    pass.report(ReconcileEvent::Purged {
        directory: directory.clone(),
        outcome,
    });
    StackReport::new(directory, deployment)
}

const fn purge_kind(deployment: &Deployment) -> PurgeKind {
    match deployment {
        Deployment::Purged => PurgeKind::Purged,
        _ => PurgeKind::Failed,
    }
}

async fn sweep<Removing: Removal + Sync, Recorder: Events + Sync>(
    pass: &Pass<'_, Removing, Recorder>,
) -> StackReports {
    if pass.scope.only.is_some() {
        pass.report(ReconcileEvent::SweepSkipped {
            cause: SweepSkip::Scoped,
        });
        return StackReports::default();
    }
    if !sweep_is_safe(pass.outcome, pass.scope) {
        pass.report(ReconcileEvent::SweepSkipped {
            cause: SweepSkip::UnsafeRejection,
        });
        return StackReports::default();
    }
    let declared = declared_projects(pass.outcome, pass.scope);
    let swept = pass.removal.orphans(&declared).await;
    pass.report(ReconcileEvent::Swept {
        projects: Count::new(swept.len()),
    });
    swept
}

/// Whether a rejected stack of the host, or of Aegis's reserved directory, might share a path
/// with the tombstone: its mounts are unknown, so deleting host paths is not safe until it is
/// fixed.
fn paths_unverifiable(outcome: &Outcome, tombstone: &Tombstone, scope: &Scope<'_>) -> bool {
    let own = RepoPath::hosts_root().listed(scope.host.as_str());
    let reserved = RepoPath::reserved_root();
    let unknown = |rejection: &Rejection| {
        let directory = rejection.directory();
        directory.is_within(&own)
            || directory.is_within(&reserved)
            || *directory == RepoPath::hosts_root()
    };
    !tombstone.paths().is_empty() && outcome.rejected().iter().any(unknown)
}

/// The tombstone without the nodes that must stay (see [`node_is_held`]), each reported.
fn keeping_held_nodes<Removing, Recorder: Events>(
    pass: &Pass<'_, Removing, Recorder>,
    tombstone: Tombstone,
) -> Tombstone {
    let held: Vec<NodeLabel> = tombstone
        .nodes()
        .iter()
        .filter(|node| node_is_held(pass.outcome, node))
        .cloned()
        .collect();
    for node in &held {
        pass.report(ReconcileEvent::NodeHeld {
            directory: tombstone.directory().clone(),
            node: node.clone(),
        });
    }
    held.iter().fold(tombstone, Tombstone::keeping_node)
}

/// A purged stack that cannot be purged, and the directory it lives in.
struct Refused {
    directory: RepoPath,
    reason: aegis_domain::TombstoneError,
}

impl Refused {
    fn report(self) -> StackReport {
        let detail = Detail::new(&self.reason.to_string());
        StackReport::new(self.directory, Deployment::Failed(detail))
    }
}

/// The purged stacks of the host, each with its directory.
fn tombstones(outcome: &Outcome, scope: &Scope<'_>) -> Vec<Result<Tombstone, Refused>> {
    let hosts = outcome.state().hosts().iter();
    let own = hosts.filter(|candidate| candidate.name() == scope.host);
    let listed = own.flat_map(unit_stacks);
    let wanted = listed.filter(|unit| scope.includes(unit.stack.name()));
    let purged = wanted.filter(|unit| unit.stack.policy().state() == StackState::Purged);
    let reserved = reserved_projects(outcome);
    let unknown = outcome
        .rejected()
        .iter()
        .any(|each| *each.directory() == RepoPath::reserved_root());
    let known = (!unknown).then_some(reserved.as_slice());
    purged.map(|unit| attempt(&unit, known)).collect()
}

/// The tombstone of a purged `unit`, refused when its project is one of Aegis's own (a user stack
/// named like a reserved stack shares its project, and purging it would delete the reserved
/// stack's data) or when they are unknown (`reserved` is `None`).
fn attempt(unit: &Unit<'_>, reserved: Option<&[ProjectName]>) -> Result<Tombstone, Refused> {
    let refused = |reason| Refused {
        directory: unit.directory.clone(),
        reason,
    };
    let Some(known) = reserved else {
        return Err(refused(TombstoneError::ReservedUnknown));
    };
    let project = ProjectName::for_stack(unit.stack.name()).ok();
    if project.is_some_and(|name| known.contains(&name)) {
        return Err(refused(TombstoneError::SharesReservedProject));
    }
    Tombstone::for_stack(unit.directory.clone(), unit.stack).map_err(refused)
}

/// The projects of Aegis's own stacks, loaded or rejected, whether or not this host runs them.
fn reserved_projects(outcome: &Outcome) -> Vec<ProjectName> {
    let loaded = outcome.state().reserved().iter();
    let names = loaded.filter_map(|stack| ProjectName::for_stack(stack.name()).ok());
    let root = RepoPath::reserved_root();
    let broken = outcome.rejected().iter();
    let within = broken.filter(|each| each.directory().is_within(&root));
    let stacks = within.filter_map(|each| StackName::new(last_segment(each.directory())).ok());
    names
        .chain(stacks.filter_map(|name| ProjectName::for_stack(&name).ok()))
        .collect()
}

/// Every absolute path another stack of the repository mounts: any stack in another directory,
/// whatever its name.
fn taken_by_others(outcome: &Outcome, tombstone: &Tombstone) -> HostPaths {
    let state = outcome.state();
    let hosts = state.hosts().iter().flat_map(unit_stacks);
    let parent = RepoPath::reserved_root();
    let reserved = state.reserved().iter().map(|stack| Unit {
        directory: parent.listed(stack.name().as_str()),
        stack,
    });
    let others = hosts
        .chain(reserved)
        .filter(|unit| unit.directory != *tombstone.directory());
    let paths = others.flat_map(|unit| mounted_paths(unit.stack).into_iter());
    HostPaths::new(paths.collect())
}

/// The projects the repository still declares: every loaded stack, every rejected stack
/// directory, and every reserved stack.
fn declared_projects(outcome: &Outcome, scope: &Scope<'_>) -> ProjectNames {
    let state = outcome.state();
    let own = state
        .hosts()
        .iter()
        .filter(|host| host.name() == scope.host);
    let hosted = own.flat_map(|host| host.stacks().iter());
    let loaded = hosted.chain(state.reserved().iter());
    let names = loaded.filter_map(|stack| ProjectName::for_stack(stack.name()).ok());
    let rejected = outcome
        .rejected()
        .iter()
        .filter_map(|each| StackName::new(last_segment(each.directory())).ok())
        .filter_map(|name| ProjectName::for_stack(&name).ok());
    ProjectNames::new(names.chain(rejected).collect())
}

fn last_segment(directory: &RepoPath) -> &str {
    directory.as_str().rsplit('/').next().unwrap_or_default()
}

/// Whether the repository was read completely enough to tell what it no longer declares: no
/// rejection may be about a whole directory of stacks.
fn sweep_is_safe(outcome: &Outcome, scope: &Scope<'_>) -> bool {
    let own = RepoPath::hosts_root().listed(scope.host.as_str());
    let roots = [RepoPath::hosts_root(), RepoPath::reserved_root(), own];
    let broad = |rejection: &Rejection| roots.contains(rejection.directory());
    !outcome.rejected().iter().any(broad)
}

/// A stack to deploy and the directory it lives in.
struct Unit<'stack> {
    directory: RepoPath,
    stack: &'stack Stack,
}

impl Unit<'_> {
    /// Whether this is the reserved stack of the agent. Its deploy hands off to a helper that
    /// recreates the agent, so it runs after everything else of a reconcile.
    fn is_agent(&self) -> bool {
        self.directory == RepoPath::reserved_root().listed("agent")
    }
}

/// Which stacks a host deploys: its own, and the reserved ones it opted in to.
struct Scope<'scope> {
    host: &'scope HostName,
    reserved: &'scope ReservedStacks,
    only: Option<&'scope StackName>,
}

impl Scope<'_> {
    /// Whether the directory of a rejection is in this reconcile: all are, unless one stack was
    /// asked for and the directory is not that stack's.
    fn names(&self, directory: &RepoPath) -> bool {
        self.only
            .is_none_or(|only| last_segment(directory) == only.as_str())
    }

    /// Whether the stack `name` is in this reconcile: all of them are, unless one was asked for.
    fn includes(&self, name: &StackName) -> bool {
        self.only.is_none_or(|only| only == name)
    }

    fn wants_reserved(&self, stack: &Stack) -> bool {
        self.reserved.iter().any(|name| name == stack.name())
    }
}

fn units<'outcome>(outcome: &'outcome Outcome, scope: &Scope<'_>) -> Vec<Unit<'outcome>> {
    let hosts = outcome.state().hosts().iter();
    let own = hosts.filter(|candidate| candidate.name() == scope.host);
    let hosted = own.flat_map(unit_stacks);
    let reserved = outcome.state().reserved().iter();
    let opted = reserved.filter(|stack| scope.wants_reserved(stack));
    let parent = RepoPath::reserved_root();
    let kept = opted.map(move |stack| Unit {
        directory: parent.listed(stack.name().as_str()),
        stack,
    });
    hosted
        .chain(kept)
        .filter(|unit| unit.stack.policy().state() == StackState::Active)
        .filter(|unit| scope.includes(unit.stack.name()))
        .collect()
}

fn unit_stacks(host: &Host) -> impl Iterator<Item = Unit<'_>> {
    let parent = RepoPath::hosts_root().listed(host.name().as_str());
    host.stacks().iter().map(move |stack| Unit {
        directory: parent.listed(stack.name().as_str()),
        stack,
    })
}

/// One reconcile's deploys: what runs the stacks, who hears the decisions and the commit.
struct Run<'run, Docker, Recorder> {
    compose: &'run Docker,
    events: &'run Recorder,
    commit: &'run CommitSha,
}

async fn deploy_all<Docker: ComposeRunner + Sync, Recorder: Events + Sync>(
    run: &Run<'_, Docker, Recorder>,
    units: &[Unit<'_>],
) -> Vec<StackReport> {
    let mut reports = Vec::new();
    for unit in units {
        reports.push(deploy(run, unit).await);
    }
    reports
}

async fn deploy<Docker: ComposeRunner + Sync, Recorder: Events + Sync>(
    run: &Run<'_, Docker, Recorder>,
    unit: &Unit<'_>,
) -> StackReport {
    let deployment = match request_for(unit, run.commit) {
        Ok(request) => run_stack(run.compose, &request).await,
        Err(error) => Deployment::Failed(Detail::new(&error.to_string())),
    };
    let directory = unit.directory.clone();
    let event = match deployment {
        Deployment::Running => ReconcileEvent::Deployed { directory },
        _ => ReconcileEvent::DeployFailed { directory },
    };
    run.events.record(&Event::Reconcile(event));
    StackReport::new(unit.directory.clone(), deployment)
}

async fn run_stack<Docker: ComposeRunner + Sync>(
    compose: &Docker,
    request: &DeployRequest,
) -> Deployment {
    match compose.converge(request).await {
        Ok(()) => Deployment::Running,
        Err(error) => Deployment::Failed(Detail::new(&error.to_string())),
    }
}

fn request_for(unit: &Unit<'_>, commit: &CommitSha) -> Result<DeployRequest, ValueError> {
    let project = ProjectName::for_stack(unit.stack.name())?;
    let target = Target::new(project, unit.directory.clone())
        .with_exposure(Exposure::for_policy(unit.stack.policy()));
    let sources = Extras::default().with_sources(unit.stack.compose().clone());
    let request = DeployRequest::new(target, commit.clone(), built_by(unit.stack));
    Ok(request.with_extras(sources))
}

fn built_by(stack: &Stack) -> BuiltServices {
    let services = stack.compose().services().iter();
    let built = services.filter(|service| service.source().build().is_some());
    built.map(|service| service.name().clone()).collect()
}

/// The rejected stacks of `host`, reported as invalid.
fn invalid<Recorder: Events>(
    outcome: &Outcome,
    scope: &Scope<'_>,
    events: &Recorder,
) -> StackReports {
    let own = outcome
        .rejected()
        .iter()
        .filter(|rejection| belongs(rejection, scope))
        .filter(|rejection| scope.names(rejection.directory()));
    own.map(|rejection| {
        let violations = rejection.violations().clone();
        events.record(&Event::Reconcile(ReconcileEvent::Rejected {
            directory: rejection.directory().clone(),
            violations: Count::new(violations.len()),
        }));
        StackReport::new(
            rejection.directory().clone(),
            Deployment::Invalid(violations),
        )
    })
    .collect()
}

/// Whether `rejection` is about the host directory, one of its stacks or an opted-in reserved
/// stack.
fn belongs(rejection: &Rejection, scope: &Scope<'_>) -> bool {
    let directory = rejection.directory();
    let own = RepoPath::hosts_root().listed(scope.host.as_str());
    let reserved = RepoPath::reserved_root();
    let opted = scope
        .reserved
        .iter()
        .any(|name| *directory == reserved.listed(name.as_str()));
    directory.is_within(&own) || opted
}
