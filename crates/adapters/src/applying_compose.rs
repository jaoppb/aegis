//! A [`ComposeRunner`] that records the commit a reserved stack was applied at.
//!
//! The record is `applied = "<sha>"` in the marker file of the project, written only after the
//! deploy succeeded. It is not a compose label: a label is part of the config hash and a new
//! commit would recreate the containers. Recovery reads it to tell a stack that runs but is not at
//! the desired commit.

use aegis_application::{ComposeError, ComposeRunner, DeployRequest};
use aegis_domain::ProjectName;

use crate::markers::Markers;

/// Runs `runner`, and records the commit of every deploy of a reserved project that succeeds.
#[derive(Debug)]
pub struct ApplyingCompose<Runner> {
    runner: Runner,
    markers: Markers,
    reserved: Vec<ProjectName>,
}

impl<Runner> ApplyingCompose<Runner> {
    /// Run `runner`, and record in `markers` the commit applied to each of the `reserved`
    /// projects.
    #[must_use]
    pub const fn new(runner: Runner, markers: Markers, reserved: Vec<ProjectName>) -> Self {
        Self {
            runner,
            markers,
            reserved,
        }
    }
}

impl<Runner: ComposeRunner + Sync> ComposeRunner for ApplyingCompose<Runner> {
    async fn converge(&self, request: &DeployRequest) -> Result<(), ComposeError> {
        self.runner.converge(request).await?;
        record(&self.markers, &self.reserved, request).await;
        Ok(())
    }
}

/// Record the commit of `request` when its project is one of the `reserved` ones.
async fn record(markers: &Markers, reserved: &[ProjectName], request: &DeployRequest) {
    let project = request.target().project();
    if reserved.contains(project) {
        markers.record_applied(project, request.commit()).await;
    }
}
