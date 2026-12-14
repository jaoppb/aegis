//! A [`ComposeRunner`] that gives one stack the protection the agent's own stack has: when a
//! deploy changes it, the runner waits for its containers to be healthy and, when they are not,
//! brings the stack up again on the images it ran before.

use std::path::PathBuf;

use aegis_application::{
    Clock, ComposeError, ComposeRunner, Containers, DeployRequest, ExtraFiles, Images, Reason,
    await_healthy,
};
use aegis_domain::{HostPath, ProjectName};

use crate::TokioClock;
use crate::docker_containers::pinned;
use crate::handing_off_compose::refuse_rolled_back;
use crate::markers::{Cause, Kind, Marker, Markers};

/// The stack a [`RollingBackCompose`] guards, and the markers that remember its rolled-back
/// commits.
#[derive(Debug, Clone)]
pub struct Guarded {
    project: ProjectName,
    markers: Markers,
}

impl Guarded {
    /// The stack of `project`, remembered in `markers`.
    #[must_use]
    pub const fn new(project: ProjectName, markers: Markers) -> Self {
        Self { project, markers }
    }

    fn pins(&self) -> PathBuf {
        self.markers.pins_path(&self.project)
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
    refuse_rolled_back(&this.guarded.markers, Kind::Rollback, request).await?;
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
    let markers = &this.guarded.markers;
    let Err(cause) = deploy(this, request).await else {
        markers.clear(project, Kind::Rollback).await;
        return Ok(());
    };
    let restored = pin_again(this, request, before).await;
    let cause = if restored.is_err() {
        Cause::RestoreFailed
    } else {
        cause
    };
    let commit = request.commit();
    let marker = Marker::new(project.clone(), commit.clone(), Kind::Rollback).because(cause);
    markers.write(&marker).await;
    let rolled = format!("the upgrade to commit {commit} was rolled back: {cause}");
    Err(ComposeError::new(Reason::new(&rolled)))
}

/// Deploy `request`, and say why the stack is not healthy on it.
async fn deploy<Runner, Boxes, Time>(
    this: &RollingBackCompose<Runner, Boxes, Time>,
    request: &DeployRequest,
) -> Result<(), Cause>
where
    Runner: ComposeRunner + Sync,
    Boxes: Containers + Sync,
    Time: Clock + Sync,
{
    let project = request.target().project();
    this.runner
        .converge(request)
        .await
        .map_err(|_| Cause::DeployFailed)?;
    await_healthy(&this.containers, &this.clock, project)
        .await
        .map_err(|_| Cause::Unhealthy)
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
    tokio::fs::create_dir_all(this.guarded.markers.state())
        .await
        .map_err(|error| ComposeError::new(Reason::new(&error)))?;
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
