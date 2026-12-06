//! The port that tells the person which step of `aegis bootstrap` is running, so a slow step is
//! visible instead of a silent wait.

use std::fmt;
use std::future::Future;

use aegis_domain::StackName;

/// A step of the bootstrap, in the order it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Read or generate the host's age key.
    AgeKey,
    /// Clone or fetch the repository.
    Checkout,
    /// Render and write the files of a stack.
    Files(StackName),
    /// Read the sidecar's state, and mint a key when it has none.
    NodeKey(StackName),
    /// Check whether every service of a stack is already running.
    Running(StackName),
    /// `docker compose up -d` for a stack.
    Start(StackName),
}

impl fmt::Display for Step {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AgeKey => write!(formatter, "age key"),
            Self::Checkout => write!(formatter, "checkout of the repository"),
            Self::Files(stack) => write!(formatter, "files of {stack}"),
            Self::NodeKey(stack) => write!(formatter, "sidecar state of {stack}"),
            Self::Running(stack) => write!(formatter, "running services of {stack}"),
            Self::Start(stack) => write!(formatter, "docker compose up of {stack}"),
        }
    }
}

/// Hears when a [`Step`] begins and ends. A step that fails never ends: the error says why.
pub trait Progress {
    /// `step` began.
    fn begin(&self, step: &Step);

    /// `step` finished.
    fn end(&self, step: &Step);
}

/// Says nothing.
#[derive(Debug, Clone, Copy)]
pub struct Silent;

impl Progress for Silent {
    fn begin(&self, _step: &Step) {}

    fn end(&self, _step: &Step) {}
}

impl<Reporter: Progress> Progress for &Reporter {
    fn begin(&self, step: &Step) {
        (**self).begin(step);
    }

    fn end(&self, step: &Step) {
        (**self).end(step);
    }
}

/// Run `work` as `step`: announce its start, and its end when it succeeds.
pub(crate) async fn announced<Reporter, Work, Value, Failure>(
    reporter: &Reporter,
    step: Step,
    work: Work,
) -> Result<Value, Failure>
where
    Reporter: Progress + Sync,
    Work: Future<Output = Result<Value, Failure>> + Send,
{
    reporter.begin(&step);
    let value = work.await?;
    reporter.end(&step);
    Ok(value)
}
