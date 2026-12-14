//! `aegis render`: write the compose files of the agent and the controller again for this
//! release.
//!
//! The host must already be set up by `aegis install`. A render needs no root and no OAuth
//! credentials, and changes nothing on the host but those files and the install record.

use std::fmt;
use std::future::Future;

use aegis_domain::{RepoPath, StackName, ValueError};

use crate::events::{Event, Events, Quiet, RecordKind, RenderEvent};
use crate::install::{
    CreateUser, Existing, HostAccount, HostFiles, HostIdentity, HostKey, InstallError, InstallPlan,
    RenderedFile, Written,
};
use crate::record::{Changes, InstallRecord, InstallRecords, RecordError};
use crate::render::{self, Content, PlannedFile, RenderedStack, Stacks};
use crate::sidecar::SidecarImages;
use crate::source::Reason;

/// What `aegis render` reads from a host that `aegis install` already set up.
pub trait RenderHost {
    /// The host's age key, which must already exist: a render never creates one.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::AgeKey`] when there is no key or it cannot be read.
    fn age_key(&self) -> impl Future<Output = Result<HostKey, InstallError>> + Send;

    /// Whether the file `path`, relative to the stacks directory, exists.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::Write`] when it cannot be told.
    fn has_file(&self, path: &RepoPath) -> impl Future<Output = Result<bool, InstallError>> + Send;
}

/// A render could not complete.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RenderError {
    /// The host lacks something only `aegis install` sets up.
    #[error("{0}; run `aegis install` first")]
    NotInstalled(Reason),
    /// A step on the host failed.
    #[error("{0}")]
    Host(InstallError),
    /// A value derived from the record and the flags cannot be used in a compose file.
    #[error("invalid value: {0}")]
    Invalid(#[source] ValueError),
    /// The install record could not be kept.
    #[error("{0}")]
    Record(#[from] RecordError),
}

impl From<ValueError> for RenderError {
    fn from(error: ValueError) -> Self {
        Self::Invalid(error)
    }
}

fn no_account() -> Reason {
    Reason::new(&"the user `aegis` does not exist")
}

impl From<InstallError> for RenderError {
    fn from(error: InstallError) -> Self {
        match error {
            InstallError::NoAccount => Self::NotInstalled(no_account()),
            InstallError::AgeKey(reason) => Self::NotInstalled(reason),
            other => Self::Host(other),
        }
    }
}

/// What happened to the install record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordState {
    /// The record was written for the first time.
    Created,
    /// The record changed these settings.
    Updated(Changes),
    /// The record already said this.
    Unchanged,
}

/// What a render did to one stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    stack: StackName,
    files: Written,
}

impl Rendered {
    /// The stack.
    #[must_use]
    pub const fn stack(&self) -> &StackName {
        &self.stack
    }

    /// Whether its compose file changed.
    #[must_use]
    pub const fn files(&self) -> Written {
        self.files
    }
}

/// The stacks a render wrote, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedStacks(Vec<Rendered>);

impl RenderedStacks {
    /// The stacks.
    pub fn iter(&self) -> std::slice::Iter<'_, Rendered> {
        self.0.iter()
    }
}

impl<'stacks> IntoIterator for &'stacks RenderedStacks {
    type Item = &'stacks Rendered;
    type IntoIter = std::slice::Iter<'stacks, Rendered>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// What a render did: each stack it wrote and the state of the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderReport {
    stacks: RenderedStacks,
    record: RecordState,
}

impl RenderReport {
    /// The stacks, in the order they were rendered.
    #[must_use]
    pub const fn stacks(&self) -> &RenderedStacks {
        &self.stacks
    }

    /// What happened to the record.
    #[must_use]
    pub const fn record(&self) -> &RecordState {
        &self.record
    }

    /// Whether nothing changed.
    #[must_use]
    pub fn is_noop(&self) -> bool {
        let files = self
            .stacks
            .iter()
            .all(|each| each.files == Written::Unchanged);
        files && self.record == RecordState::Unchanged
    }
}

fn state_of(each: &Rendered) -> String {
    let state = match each.files {
        Written::Changed => "rendered",
        Written::Unchanged => "unchanged",
    };
    format!("{}: {state}\n", each.stack)
}

fn record_line(record: &RecordState) -> String {
    match record {
        RecordState::Created => "install record: created\n".to_owned(),
        RecordState::Updated(changes) => format!("install record: updated ({changes})\n"),
        RecordState::Unchanged => String::new(),
    }
}

impl fmt::Display for RenderReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let stacks: String = self.stacks.iter().map(state_of).collect();
        let lines = format!("{stacks}{}", record_line(&self.record));
        let text = self.is_noop().then_some(
            "nothing to do
",
        );
        formatter.write_str(text.unwrap_or(&lines))
    }
}

/// The use case: render the stacks of a plan from the record and the flags.
#[derive(Debug)]
pub struct Render<Files, Records, Recorder = Quiet> {
    files: Files,
    records: Records,
    events: Recorder,
}

impl<Files, Records> Render<Files, Records> {
    /// A render that reads the host through `files` and keeps the record in `records`.
    #[must_use]
    pub const fn new(files: Files, records: Records) -> Self {
        Self {
            files,
            records,
            events: Quiet,
        }
    }
}

impl<Files, Records, Recorder> Render<Files, Records, Recorder> {
    /// Report each decision of the render to `events`.
    #[must_use]
    pub fn with_events<Next: Events>(self, events: Next) -> Render<Files, Records, Next> {
        Render {
            files: self.files,
            records: self.records,
            events,
        }
    }
}

impl<Files, Records, Recorder> Render<Files, Records, Recorder>
where
    Files: HostFiles + HostAccount + RenderHost + Sync,
    Records: InstallRecords + Sync,
    Recorder: Events + Sync,
{
    /// Render the stacks `plan` asks for and keep it as the install record. `previous` is the
    /// record the plan was merged with, if there was one.
    ///
    /// Only the compose files are written. `controller.env` must already exist, and is never
    /// touched: it holds the credentials, which a render does not have.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::NotInstalled`] when the `aegis` user, the age key or
    /// `controller.env` is missing, and the error of the step that failed otherwise.
    pub async fn run(
        &self,
        plan: &InstallPlan,
        previous: Option<&InstallRecord>,
    ) -> Result<RenderReport, RenderError> {
        let stacks = stacks_of(&self.files, plan).await?;
        let rendered = write_all(&self.files, stacks).await?;
        let record = keep(&self.records, plan, previous).await?;
        self.tell(&rendered, &record);
        Ok(RenderReport {
            stacks: RenderedStacks(rendered),
            record,
        })
    }
}

impl<Files, Records, Recorder: Events> Render<Files, Records, Recorder> {
    fn tell(&self, rendered: &[Rendered], record: &RecordState) {
        tell_stacks(&self.events, rendered);
        let state = record.kind();
        self.events
            .record(&Event::Render(RenderEvent::RecordKept { state }));
    }
}

fn tell_stacks<Recorder: Events>(events: &Recorder, rendered: &[Rendered]) {
    for each in rendered {
        events.record(&Event::Render(RenderEvent::Rendered {
            stack: each.stack.clone(),
            files: each.files,
        }));
    }
}

/// The stacks `plan` asks for, rendered for the host as it is now.
async fn stacks_of<Files>(files: &Files, plan: &InstallPlan) -> Result<Stacks, RenderError>
where
    Files: HostFiles + HostAccount + RenderHost + Sync,
{
    let account = files.account(CreateUser::Refuse).await?;
    let key = files.age_key().await?;
    let images = SidecarImages::from_pins(files.fleet_images().await?);
    let identity = HostIdentity::new(key, account);
    Ok(render::stacks(plan, &images, &identity)?)
}

async fn write_all<Files>(files: &Files, stacks: Stacks) -> Result<Vec<Rendered>, RenderError>
where
    Files: HostFiles + RenderHost + Sync,
{
    let mut rendered = Vec::new();
    for stack in stacks {
        let written = write_stack(files, &stack).await?;
        let name = stack.name().clone();
        rendered.push(Rendered {
            stack: name,
            files: written,
        });
    }
    Ok(rendered)
}

async fn write_stack<Files>(files: &Files, stack: &RenderedStack) -> Result<Written, RenderError>
where
    Files: HostFiles + RenderHost + Sync,
{
    let mut result = Written::Unchanged;
    for file in stack.files() {
        result = result.merge(write_file(files, file).await?);
    }
    Ok(result)
}

/// Write a plain file, and check that an encrypted one is already there.
async fn write_file<Files>(files: &Files, file: &PlannedFile) -> Result<Written, RenderError>
where
    Files: HostFiles + RenderHost + Sync,
{
    let Content::Plain(text) = file.content() else {
        return require(files, file.path()).await;
    };
    let rendered = RenderedFile::new(file.path().clone(), text.clone());
    Ok(files.write(&rendered, Existing::Replace).await?)
}

async fn require<Files: RenderHost + Sync>(
    files: &Files,
    path: &RepoPath,
) -> Result<Written, RenderError> {
    let found = files.has_file(path).await?;
    let missing = Reason::new(&format!("{path} does not exist"));
    found
        .then_some(Written::Unchanged)
        .ok_or(RenderError::NotInstalled(missing))
}

async fn keep<Records: InstallRecords + Sync>(
    records: &Records,
    plan: &InstallPlan,
    previous: Option<&InstallRecord>,
) -> Result<RecordState, RenderError> {
    let record = InstallRecord::from_plan(plan);
    let state = previous.map_or(RecordState::Created, |old| {
        RecordState::updated(old.changes(&record))
    });
    if state != RecordState::Unchanged {
        records.save(&record).await?;
    }
    Ok(state)
}

impl RecordState {
    /// The kind of the state, without its changes.
    const fn kind(&self) -> RecordKind {
        match self {
            Self::Created => RecordKind::Created,
            Self::Updated(_) => RecordKind::Updated,
            Self::Unchanged => RecordKind::Unchanged,
        }
    }

    /// `Unchanged` for no changes, else `Updated`.
    fn updated(changes: Changes) -> Self {
        let unchanged = changes.is_empty().then_some(Self::Unchanged);
        unchanged.unwrap_or(Self::Updated(changes))
    }
}
