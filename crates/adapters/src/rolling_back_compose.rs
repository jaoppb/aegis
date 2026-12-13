//! A [`ComposeRunner`] that gives one stack the protection the agent's own stack has: when a
//! deploy changes it, the runner waits for its containers to be healthy and, when they are not,
//! brings the stack up again on the images it ran before.

use std::path::{Path, PathBuf};

use aegis_application::{
    Clock, ComposeError, ComposeRunner, Containers, DeployRequest, ExtraFiles, Images, Reason,
    await_healthy,
};
use aegis_domain::{HostPath, ProjectName};

use crate::TokioClock;
use crate::docker_containers::pinned;
use crate::handing_off_compose::refuse_rolled_back;

/// The file in the git directory of the checkout that remembers the commit rolled back for
/// `project`. The git directory is never cleaned by a checkout.
#[must_use]
pub fn rollback_marker_path(checkout: &Path, project: &ProjectName) -> PathBuf {
    checkout.join(format!(".git/aegis-rollback-failed-{project}"))
}

/// The stack a [`RollingBackCompose`] guards, and the checkout whose git directory holds what it
/// remembers.
#[derive(Debug, Clone)]
pub struct Guarded {
    project: ProjectName,
    checkout: PathBuf,
}

impl Guarded {
    /// The stack of `project`, remembered in the checkout at `checkout`.
    #[must_use]
    pub fn new<Directory: Into<PathBuf>>(project: ProjectName, checkout: Directory) -> Self {
        Self {
            project,
            checkout: checkout.into(),
        }
    }

    fn marker(&self) -> PathBuf {
        rollback_marker_path(&self.checkout, &self.project)
    }

    fn pins(&self) -> PathBuf {
        let name = format!(".git/aegis-rollback-pins-{}.yaml", self.project);
        self.checkout.join(name)
    }
}

/// Runs `runner`, and rolls the guarded stack back when a deploy leaves it unhealthy.
#[derive(Debug)]
pub struct RollingBackCompose<Runner, Boxes, Time = TokioClock> {
    runner: Runner,
    containers: Boxes,
    clock: Time,
    guarded: Guarded,
}

impl<Runner, Boxes> RollingBackCompose<Runner, Boxes> {
    /// Run `runner`, and guard `guarded`, whose images and health `containers` reads.
    #[must_use]
    pub const fn new(runner: Runner, containers: Boxes, guarded: Guarded) -> Self {
        Self {
            runner,
            containers,
            clock: TokioClock,
            guarded,
        }
    }
}

impl<Runner, Boxes, Time> RollingBackCompose<Runner, Boxes, Time> {
    /// The same runner that paces its health probes with `clock`.
    #[must_use]
    pub fn with_clock<Next: Clock>(self, clock: Next) -> RollingBackCompose<Runner, Boxes, Next> {
        RollingBackCompose {
            runner: self.runner,
            containers: self.containers,
            clock,
            guarded: self.guarded,
        }
    }
}

impl<Runner, Boxes, Time> ComposeRunner for RollingBackCompose<Runner, Boxes, Time>
where
    Runner: ComposeRunner + Sync,
    Boxes: Containers + Sync,
    Time: Clock + Sync,
{
    async fn converge(&self, request: &DeployRequest) -> Result<(), ComposeError> {
        route(self, request).await
    }
}

async fn route<Runner, Boxes, Time>(
    this: &RollingBackCompose<Runner, Boxes, Time>,
    request: &DeployRequest,
) -> Result<(), ComposeError>
where
    Runner: ComposeRunner + Sync,
    Boxes: Containers + Sync,
    Time: Clock + Sync,
{
    let project = request.target().project();
    if *project != this.guarded.project {
        return this.runner.converge(request).await;
    }
    refuse_rolled_back(&this.guarded.marker(), request).await?;
    let before = this
        .containers
        .images(project)
        .await
        .map_err(ComposeError::new)?;
    if before.as_slice().is_empty() {
        return this.runner.converge(request).await;
    }
    guard(this, request, &before).await
}

/// Deploy `request`, and put `before` back when the containers are not healthy.
async fn guard<Runner, Boxes, Time>(
    this: &RollingBackCompose<Runner, Boxes, Time>,
    request: &DeployRequest,
    before: &Images,
) -> Result<(), ComposeError>
where
    Runner: ComposeRunner + Sync,
    Boxes: Containers + Sync,
    Time: Clock + Sync,
{
    let project = request.target().project();
    let deployed = this.runner.converge(request).await;
    let verdict = match deployed {
        Ok(()) => await_healthy(&this.containers, &this.clock, project).await,
        Err(error) => Err(error.reason().clone()),
    };
    let Err(reason) = verdict else {
        tokio::fs::remove_file(this.guarded.marker()).await.ok();
        return Ok(());
    };
    let restored = pin_again(this, request, before).await;
    let reason = explain(reason, restored);
    let text = format!("{}\n{reason}\n", request.commit());
    tokio::fs::write(this.guarded.marker(), text).await.ok();
    let commit = request.commit();
    let rolled = format!("the upgrade to commit {commit} was rolled back: {reason}");
    Err(ComposeError::new(Reason::new(&rolled)))
}

/// What the rollback came to: `reason`, and why putting the previous images back failed, if it did.
fn explain(reason: Reason, restored: Result<(), ComposeError>) -> Reason {
    match restored {
        Ok(()) => reason,
        Err(failed) => Reason::new(&format!(
            "{reason}; putting the previous images back failed: {}",
            failed.reason()
        )),
    }
}

/// Bring the stack up again on `before`.
async fn pin_again<Runner, Boxes, Time>(
    this: &RollingBackCompose<Runner, Boxes, Time>,
    request: &DeployRequest,
    before: &Images,
) -> Result<(), ComposeError>
where
    Runner: ComposeRunner + Sync,
    Boxes: Sync,
    Time: Sync,
{
    let path = this.guarded.pins();
    tokio::fs::write(&path, pinned(before))
        .await
        .map_err(|error| ComposeError::new(Reason::new(&error)))?;
    let host = HostPath::new(path.to_string_lossy())
        .map_err(|error| ComposeError::new(Reason::new(&error)))?;
    let extras = request.extras();
    let mut files = extras.files().as_slice().to_vec();
    files.push(host);
    let extended = extras.clone().with_files(ExtraFiles::new(files));
    let result = this
        .runner
        .converge(&request.clone().with_extras(extended))
        .await;
    tokio::fs::remove_file(path).await.ok();
    result
}
