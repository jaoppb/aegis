//! The bootstrap use case: prepare every stack, fetch the checkout and start what needs starting.

use futures_util::future::{join, join_all};

use aegis_domain::StackName;

use super::account::settle;
use super::{
    AgentAccount, BootstrapError, BootstrapPlan, BootstrapReport, FileText, HostAccount, HostFiles,
    HostIdentity, HostKey, HostSide, Joined, Outcomes, RenderedFile, SecretEncryptor, StackOutcome,
    StackRunner, Written,
};
use crate::events::{BootstrapEvent, Event, Events, Quiet};
use crate::nodes::{NodeKeys, NodeSeat};
use crate::progress::{Progress, Silent, Step, announced};
use crate::render::{self, Content, PlannedFile, RenderedStack, Stacks};
use crate::sidecar::SidecarImages;
use crate::tailnet::AuthKey;
use std::future::Future;

/// Who hears the bootstrap: the person watching its steps, and the log of its decisions.
#[derive(Debug)]
struct Voices<Reporter, Recorder> {
    progress: Reporter,
    events: Recorder,
}

impl<Reporter, Recorder: Events> Voices<Reporter, Recorder> {
    fn decided(&self, event: BootstrapEvent) {
        self.events.record(&Event::Bootstrap(event));
    }

    fn decided_each(&self, events: impl IntoIterator<Item = BootstrapEvent>) {
        tell_each(&self.events, events);
    }
}

fn tell_each<Recorder: Events>(
    recorder: &Recorder,
    events: impl IntoIterator<Item = BootstrapEvent>,
) {
    for event in events {
        recorder.record(&Event::Bootstrap(event));
    }
}

/// The use case: install the agent, and the controller when asked, from the images.
#[derive(Debug)]
pub struct Bootstrap<Files, Cipher, Keys, Runner, Reporter = Silent, Recorder = Quiet> {
    host: HostSide<Files, Cipher>,
    keys: Keys,
    runner: Runner,
    voices: Voices<Reporter, Recorder>,
}

impl<Files, Cipher, Keys, Runner> Bootstrap<Files, Cipher, Keys, Runner> {
    /// A bootstrap built on the given ports, which says nothing about its steps or decisions.
    #[must_use]
    pub const fn new(host: HostSide<Files, Cipher>, keys: Keys, runner: Runner) -> Self {
        Self {
            host,
            keys,
            runner,
            voices: Voices {
                progress: Silent,
                events: Quiet,
            },
        }
    }
}

impl<Files, Cipher, Keys, Runner, Recorder>
    Bootstrap<Files, Cipher, Keys, Runner, Silent, Recorder>
{
    /// Tell `progress` when each step begins and ends.
    #[must_use]
    pub fn with_progress<Reporter: Progress>(
        self,
        progress: Reporter,
    ) -> Bootstrap<Files, Cipher, Keys, Runner, Reporter, Recorder> {
        Bootstrap {
            host: self.host,
            keys: self.keys,
            runner: self.runner,
            voices: Voices {
                progress,
                events: self.voices.events,
            },
        }
    }
}

impl<Files, Cipher, Keys, Runner, Reporter, Recorder>
    Bootstrap<Files, Cipher, Keys, Runner, Reporter, Recorder>
{
    /// Report each decision of the bootstrap to `events`.
    #[must_use]
    pub fn with_events<Next: Events>(
        self,
        events: Next,
    ) -> Bootstrap<Files, Cipher, Keys, Runner, Reporter, Next> {
        Bootstrap {
            host: self.host,
            keys: self.keys,
            runner: self.runner,
            voices: Voices {
                progress: self.voices.progress,
                events,
            },
        }
    }
}

impl<Files, Cipher, Keys, Runner, Reporter, Recorder>
    Bootstrap<Files, Cipher, Keys, Runner, Reporter, Recorder>
where
    Files: HostFiles + HostAccount + Sync,
    Cipher: SecretEncryptor + Sync,
    Keys: NodeKeys + Sync,
    Runner: StackRunner + Sync,
    Reporter: Progress + Sync,
    Recorder: Events + Sync,
{
    /// Install what `plan` asks for. Running it again changes nothing that already exists: the age
    /// key, the sidecar's node and the encrypted credentials are reused.
    ///
    /// The sidecars run the images the fleet file `aegis/aegis.toml` of the checkout pins, read as
    /// the checkout stands when the bootstrap starts: a host that has no checkout yet renders the
    /// built-in images, so the fetch below never waits for the rendering.
    ///
    /// The slow, independent steps overlap: the checkout is fetched while every stack writes its
    /// files, reads its node and checks whether it is running. The stacks that need it are started
    /// afterwards, one at a time in stack order, and only once the checkout succeeded.
    ///
    /// # Errors
    ///
    /// Returns the [`BootstrapError`] of the first step that fails: the checkout's, then the
    /// first stack's in stack order. Every overlapping step runs to completion first.
    pub async fn run(&self, plan: &BootstrapPlan) -> Result<BootstrapReport, BootstrapError> {
        let account = self.settle_account().await?;
        let key = announced(
            &self.voices.progress,
            Step::AgeKey,
            self.host.files.ensure_age_key(),
        )
        .await?;
        let identity = HostIdentity::new(key.clone(), account);
        let images = SidecarImages::from_pins(self.host.files.fleet_images().await?);
        let stacks = render::stacks(plan, &images, &identity)?;
        let fetching = self.host.files.ensure_checkout(plan.sources().repo());
        let checkout = announced(&self.voices.progress, Step::Checkout, fetching);
        let (fetched, prepared) = join(checkout, prepare_all(self, stacks, &key)).await;
        fetched?;
        let prepared = prepared?;
        self.host.files.hand_over(identity.account()).await?;
        let outcomes = start_all(self, prepared).await?;
        Ok(BootstrapReport::new(key.recipient().clone(), outcomes))
    }

    async fn settle_account(&self) -> Result<AgentAccount, BootstrapError> {
        settle(&self.host.files, self.host.policy).await
    }

    /// Write the files of `stack`, read its node and find out whether it needs starting.
    async fn prepare(
        &self,
        stack: &RenderedStack,
        key: &HostKey,
    ) -> Result<Prepared, BootstrapError> {
        let name = stack.name();
        let writing = write_files(&self.host, stack, key);
        let files = announced(&self.voices.progress, Step::Files(name.clone()), writing).await?;
        let seat = NodeSeat::new(
            stack.project().clone(),
            stack.role(),
            stack.images().clone(),
        );
        let minting = self.keys.key_for(&seat);
        let node = announced(&self.voices.progress, Step::NodeKey(name.clone()), minting).await?;
        let joined = node
            .as_ref()
            .map_or(Joined::ExistingNode, |_| Joined::NewNode);
        let outcome = StackOutcome::new(name.clone(), joined, files);
        self.decide_start(outcome, node).await
    }

    /// Report the prepared stack, and whether it is already running, so it needs no start.
    async fn decide_start(
        &self,
        outcome: StackOutcome,
        node: Option<AuthKey>,
    ) -> Result<Prepared, BootstrapError> {
        self.voices.decided(outcome.prepared());
        let settled = self.settled(&outcome).await?;
        let skipped = settled.then(|| outcome.stack().clone());
        let event = skipped.map(|stack| BootstrapEvent::StartSkipped { stack });
        self.voices.decided_each(event);
        Ok(Prepared::new(
            outcome,
            (!settled).then_some(Start::new(node)),
        ))
    }

    async fn start_if_needed(&self, item: &Prepared) -> Result<(), BootstrapError> {
        match &item.start {
            Some(start) => self.bring_up(item.outcome.stack(), start.0.as_ref()).await,
            None => Ok(()),
        }
    }

    async fn bring_up(
        &self,
        name: &StackName,
        key: Option<&AuthKey>,
    ) -> Result<(), BootstrapError> {
        self.runner.clear_stale(name).await?;
        let starting = self.runner.start(name, key);
        announced(&self.voices.progress, Step::Start(name.clone()), starting).await?;
        self.voices.decided(BootstrapEvent::Started {
            stack: name.clone(),
        });
        Ok(())
    }

    async fn running(
        &self,
        name: &StackName,
        checking: impl Future<Output = Result<bool, BootstrapError>> + Send,
    ) -> Result<bool, BootstrapError> {
        announced(&self.voices.progress, Step::Running(name.clone()), checking).await
    }

    async fn settled(&self, outcome: &StackOutcome) -> Result<bool, BootstrapError> {
        let name = outcome.stack();
        let checking = self.runner.is_running(name);
        match outcome.is_noop().then_some(()) {
            None => Ok(false),
            Some(()) => self.running(name, checking).await,
        }
    }
}

/// A stack with its files written, ready to be started when `start` says so.
struct Prepared {
    outcome: StackOutcome,
    start: Option<Start>,
}

impl Prepared {
    const fn new(outcome: StackOutcome, start: Option<Start>) -> Self {
        Self { outcome, start }
    }
}

/// The node key a stack that needs starting is started with, when it minted one.
struct Start(Option<AuthKey>);

impl Start {
    const fn new(key: Option<AuthKey>) -> Self {
        Self(key)
    }
}

/// Start the prepared stacks that need it, in order, and stop at the first failure.
async fn start_all<Files, Cipher, Keys, Runner, Reporter, Recorder>(
    bootstrap: &Bootstrap<Files, Cipher, Keys, Runner, Reporter, Recorder>,
    prepared: Vec<Prepared>,
) -> Result<Outcomes, BootstrapError>
where
    Files: HostFiles + HostAccount + Sync,
    Cipher: SecretEncryptor + Sync,
    Keys: NodeKeys + Sync,
    Runner: StackRunner + Sync,
    Reporter: Progress + Sync,
    Recorder: Events + Sync,
{
    let mut outcomes = Outcomes::default();
    for item in prepared {
        bootstrap.start_if_needed(&item).await?;
        outcomes.push(item.outcome);
    }
    Ok(outcomes)
}

/// Prepare every stack at once. All of them run to completion, and the first error in stack
/// order is the one returned.
async fn prepare_all<Files, Cipher, Keys, Runner, Reporter, Recorder>(
    bootstrap: &Bootstrap<Files, Cipher, Keys, Runner, Reporter, Recorder>,
    stacks: Stacks,
    key: &HostKey,
) -> Result<Vec<Prepared>, BootstrapError>
where
    Files: HostFiles + HostAccount + Sync,
    Cipher: SecretEncryptor + Sync,
    Keys: NodeKeys + Sync,
    Runner: StackRunner + Sync,
    Reporter: Progress + Sync,
    Recorder: Events + Sync,
{
    let stacks: Vec<RenderedStack> = stacks.into_iter().collect();
    let preparing = stacks.iter().map(|stack| bootstrap.prepare(stack, key));
    join_all(preparing).await.into_iter().collect()
}

async fn write_files<Files: HostFiles + Sync, Cipher: SecretEncryptor + Sync>(
    host: &HostSide<Files, Cipher>,
    stack: &RenderedStack,
    key: &HostKey,
) -> Result<Written, BootstrapError> {
    let mut result = Written::Unchanged;
    for file in stack.files() {
        let text = text_of(host, file, key).await?;
        let rendered = RenderedFile::new(file.path().clone(), text);
        let written = host.files.write(&rendered, file.existing()).await?;
        result = result.merge(written);
    }
    Ok(result)
}

async fn text_of<Files: Sync, Cipher: SecretEncryptor + Sync>(
    host: &HostSide<Files, Cipher>,
    file: &PlannedFile,
    key: &HostKey,
) -> Result<FileText, BootstrapError> {
    match file.content() {
        Content::Plain(text) => Ok(text.clone()),
        Content::Encrypted(secret) => host.cipher.encrypt(secret, key.recipient()).await,
    }
}
