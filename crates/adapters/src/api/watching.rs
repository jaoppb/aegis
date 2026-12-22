//! What the agent does between reconciles to notice a stack changed outside Aegis: it looks at the
//! live containers of every stack its last reconcile brought up and compares them with what the
//! commit declares.

use std::collections::BTreeMap;
use std::time::Duration;

use aegis_api::version_1::{ServiceDrift, ServiceDriftKind, StackState, StackStatus, StatusReport};
use aegis_application::{
    Declarations, Declared, Difference, Divergences, Exposure, KeyUse, Outcome, Probe, Repository,
    SidecarSpec, TaggedNode,
};
use aegis_domain::{HostName, ProjectName, RepoPath, Stack, TailnetName, ValueError};
use tokio::sync::Mutex;

use crate::{DockerCensus, FingerprintFiles};

/// The probe of the agent: Docker lists the containers, the state directory keeps the hashes.
pub(super) type Looking = Probe<DockerCensus, FingerprintFiles>;

/// How often the agent probes when `AEGIS_DRIFT_INTERVAL` does not say.
pub(super) const DEFAULT_INTERVAL: Duration = Duration::from_mins(1);

/// What the last probe found, by stack directory; a stack that differs nowhere is absent.
type Seen = BTreeMap<String, Vec<ServiceDrift>>;

/// The probe, the repository it reads the declared services from, and what it found last.
pub(super) struct Watch {
    host: HostName,
    repository: Repository,
    probe: Looking,
    seen: Mutex<Seen>,
}

impl Watch {
    pub(super) fn new(host: HostName, repository: Repository, probe: Looking) -> Self {
        Self {
            host,
            repository,
            probe,
            seen: Mutex::new(Seen::new()),
        }
    }

    /// `report` with what the last probe found in each stack.
    pub(super) async fn apply(&self, report: StatusReport) -> StatusReport {
        let seen = self.seen.lock().await;
        let stacks = report.stacks().iter().map(|stack| shown(stack, &seen));
        let stacks = stacks.collect();
        drop(seen);
        report.with_stacks(stacks)
    }

    /// Probe the running stacks of `report`. `true` when what the probe found is not what it found
    /// the time before.
    pub(super) async fn look(&self, report: &StatusReport) -> bool {
        let before = self.seen.lock().await.clone();
        let round = Round {
            outcome: self.repository.load(),
            before,
        };
        let now = probed(self, report, &round).await;
        let changed = now != round.before;
        *self.seen.lock().await = now;
        changed
    }

    /// What differs in `stack`, as a map of one entry, or of none when nothing does.
    async fn entry(&self, stack: &StackStatus, round: &Round) -> Seen {
        let found = self.examine(stack, round).await;
        let found = found.filter(|found| !found.is_empty());
        let named = found.map(|found| Seen::from([(stack.directory().to_owned(), found)]));
        named.unwrap_or_default()
    }

    /// What differs in `stack`, or what was found before when Docker could not be asked.
    async fn examine(&self, stack: &StackStatus, round: &Round) -> Option<Vec<ServiceDrift>> {
        let running = (stack.state() == StackState::Running).then_some(stack)?;
        let declared = self.declared(&round.outcome, running.directory())?;
        let project = ProjectName::for_stack(declared.name()).ok()?;
        let wanted = declarations(declared).ok()?;
        let looked = self.probe.examine(&project, &wanted).await;
        looked.map_or_else(|_| round.kept(stack), |found| Some(drifts(&found)))
    }

    /// The stack declared in `directory`, of this host or reserved.
    fn declared<'outcome>(
        &self,
        outcome: &'outcome Outcome,
        directory: &str,
    ) -> Option<&'outcome Stack> {
        let own = RepoPath::hosts_root().listed(self.host.as_str());
        let hosts = outcome.state().hosts().iter();
        let hosted = hosts
            .filter(|host| *host.name() == self.host)
            .flat_map(|host| host.stacks().iter())
            .map(|stack| (own.listed(stack.name().as_str()), stack));
        let reserved = outcome.state().reserved().iter();
        let root = RepoPath::reserved_root();
        let kept = reserved.map(|stack| (root.listed(stack.name().as_str()), stack));
        let mut every = hosted.chain(kept);
        every
            .find(|(path, _)| path.as_str() == directory)
            .map(|(_, stack)| stack)
    }
}

/// What one probe works from: the declared stacks, and what the probe before found.
struct Round {
    outcome: Outcome,
    before: Seen,
}

impl Round {
    fn kept(&self, stack: &StackStatus) -> Option<Vec<ServiceDrift>> {
        self.before.get(stack.directory()).cloned()
    }
}

async fn probed(watch: &Watch, report: &StatusReport, round: &Round) -> Seen {
    let mut now = Seen::new();
    for stack in report.stacks() {
        now.extend(watch.entry(stack, round).await);
    }
    now
}

fn shown(stack: &StackStatus, seen: &Seen) -> StackStatus {
    let found = seen.get(stack.directory()).cloned();
    stack.clone().with_drift(found.unwrap_or_default())
}

/// The tailnet name the override is rendered with to read what it adds: no service name or image
/// depends on it.
const ANY_TAILNET: &str = "tailnet.ts.net";

/// The services of the stack's compose file and the ones the override of each node adds.
fn declarations(stack: &Stack) -> Result<Declarations, ValueError> {
    let services = stack.compose().services().iter();
    let mut declared: Vec<Declared> = services
        .map(|service| Declared::new(service.name().clone(), service.source().image().cloned()))
        .collect();
    let exposure = Exposure::for_policy(stack.policy());
    let tailnet = TailnetName::new(ANY_TAILNET)?;
    for asked in exposure.map_or_default(|exposure| exposure.each()) {
        declared.extend(added(&asked, tailnet.clone()));
    }
    Ok(Declarations::new(declared))
}

/// The services the override of the node `asked` adds.
fn added(asked: &TaggedNode, tailnet: TailnetName) -> Vec<Declared> {
    let spec = SidecarSpec::new(asked.node(), tailnet).with_images(asked.images().clone());
    spec.render(KeyUse::Reused).added().as_slice().to_vec()
}

fn drifts(found: &Divergences) -> Vec<ServiceDrift> {
    let each = found.as_slice().iter().map(|divergence| {
        let kind = match divergence.difference() {
            Difference::Missing => ServiceDriftKind::Missing,
            Difference::Stopped => ServiceDriftKind::Stopped,
            Difference::Extra => ServiceDriftKind::Extra,
            Difference::Changed => ServiceDriftKind::Changed,
        };
        ServiceDrift::new(divergence.service().as_str(), kind)
    });
    each.collect()
}
