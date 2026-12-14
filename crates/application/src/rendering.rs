//! `aegis render`: write the compose files of the agent and the controller again for this
//! release, on a host `aegis install` already set up. It needs no root, no OAuth credentials and
//! changes nothing on the host but those files and the install record.

use std::fmt;
use std::future::Future;

use aegis_domain::{RepoPath, StackName, ValueError};

use crate::bootstrap::{
    BootstrapError, BootstrapPlan, CreateUser, Existing, HostAccount, HostFiles, HostIdentity,
    HostKey, RenderedFile, Written,
};
use crate::record::{Changes, InstallRecord, InstallRecords, RecordError};
use crate::render::{self, Content, PlannedFile};
use crate::sidecar::SidecarImages;
use crate::source::Reason;

/// What `aegis render` reads from a host that `aegis install` already set up.
pub trait RenderHost {
    /// The host's age key, which must already exist: a render never creates one.
    ///
    /// # Errors
    ///
    /// Returns [`BootstrapError::AgeKey`] when there is no key or it cannot be read.
    fn age_key(&self) -> impl Future<Output = Result<HostKey, BootstrapError>> + Send;

    /// Whether the file `path`, relative to the stacks directory, exists.
    ///
    /// # Errors
    ///
    /// Returns [`BootstrapError::Write`] when it cannot be told.
    fn has_file(
        &self,
        path: &RepoPath,
    ) -> impl Future<Output = Result<bool, BootstrapError>> + Send;
}

/// A render could not complete.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RenderError {
    /// The host lacks something only `aegis install` sets up.
    #[error("{0}; run `aegis install` first")]
    NotInstalled(Reason),
    /// A step on the host failed.
    #[error("{0}")]
    Host(BootstrapError),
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

impl From<BootstrapError> for RenderError {
    fn from(error: BootstrapError) -> Self {
        match error {
            BootstrapError::NoAccount => {
                Self::NotInstalled(Reason::new(&"the user `aegis` does not exist"))
            }
            BootstrapError::AgeKey(reason) => Self::NotInstalled(reason),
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

/// What a render did: each stack it wrote and the state of the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderReport {
    stacks: Vec<Rendered>,
    record: RecordState,
}

impl RenderReport {
    /// The stacks, in the order they were rendered.
    pub fn stacks(&self) -> std::slice::Iter<'_, Rendered> {
        self.stacks.iter()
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

impl fmt::Display for RenderReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_noop() {
            return writeln!(formatter, "nothing to do");
        }
        for each in &self.stacks {
            let state = match each.files {
                Written::Changed => "rendered",
                Written::Unchanged => "unchanged",
            };
            writeln!(formatter, "{}: {state}", each.stack)?;
        }
        match &self.record {
            RecordState::Created => writeln!(formatter, "install record: created"),
            RecordState::Updated(changes) => {
                writeln!(formatter, "install record: updated ({changes})")
            }
            RecordState::Unchanged => Ok(()),
        }
    }
}

/// The use case: render the stacks of a plan from the record and the flags.
#[derive(Debug)]
pub struct Render<Files, Records> {
    files: Files,
    records: Records,
}

impl<Files, Records> Render<Files, Records> {
    /// A render that reads the host through `files` and keeps the record in `records`.
    #[must_use]
    pub const fn new(files: Files, records: Records) -> Self {
        Self { files, records }
    }
}

impl<Files, Records> Render<Files, Records>
where
    Files: HostFiles + HostAccount + RenderHost + Sync,
    Records: InstallRecords + Sync,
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
        plan: &BootstrapPlan,
        previous: Option<&InstallRecord>,
    ) -> Result<RenderReport, RenderError> {
        let account = self.files.account(CreateUser::Refuse).await?;
        let key = self.files.age_key().await?;
        let images = SidecarImages::from_pins(self.files.fleet_images().await?);
        let identity = HostIdentity::new(key, account);
        let stacks = render::stacks(plan, &images, &identity)?;
        let mut rendered = Vec::new();
        for stack in stacks {
            let files = self.write_stack(&stack).await?;
            rendered.push(Rendered {
                stack: stack.name().clone(),
                files,
            });
        }
        let record = self.keep(plan, previous).await?;
        Ok(RenderReport {
            stacks: rendered,
            record,
        })
    }

    async fn write_stack(&self, stack: &render::RenderedStack) -> Result<Written, RenderError> {
        let mut result = Written::Unchanged;
        for file in stack.files() {
            let written = self.write_file(file).await?;
            result = result.merge(written);
        }
        Ok(result)
    }

    /// Write a plain file, and check that an encrypted one is already there.
    async fn write_file(&self, file: &PlannedFile) -> Result<Written, RenderError> {
        let Content::Plain(text) = file.content() else {
            return self.require(file.path()).await;
        };
        let rendered = RenderedFile::new(file.path().clone(), text.clone());
        Ok(self.files.write(&rendered, Existing::Replace).await?)
    }

    async fn require(&self, path: &RepoPath) -> Result<Written, RenderError> {
        if self.files.has_file(path).await? {
            return Ok(Written::Unchanged);
        }
        let missing = Reason::new(&format!("{path} does not exist"));
        Err(RenderError::NotInstalled(missing))
    }

    async fn keep(
        &self,
        plan: &BootstrapPlan,
        previous: Option<&InstallRecord>,
    ) -> Result<RecordState, RenderError> {
        let record = InstallRecord::of(plan);
        let Some(old) = previous else {
            self.records.save(&record).await?;
            return Ok(RecordState::Created);
        };
        let changes = old.changes(&record);
        if changes.is_empty() {
            return Ok(RecordState::Unchanged);
        }
        self.records.save(&record).await?;
        Ok(RecordState::Updated(changes))
    }
}
