//! Listing and inspecting the containers Compose labelled.

use std::time::Duration;

use aegis_application::Clock;
use aegis_domain::ProjectName;
use bollard::models::{ContainerInspectResponse, ContainerSummary};
use bollard::query_parameters::ListContainersOptionsBuilder;

use super::{Engine, Fault, Filter, PROJECT_LABEL, States};

impl Filter {
    /// The containers of `project`.
    pub(crate) fn project(project: &ProjectName) -> Self {
        Self::default().matching("label", format!("{PROJECT_LABEL}={project}"))
    }

    /// The same, also meeting `criterion` of `kind` (`label`, `name` or `status`).
    pub(crate) fn matching<Text: Into<String>>(
        mut self,
        kind: &'static str,
        criterion: Text,
    ) -> Self {
        self.criteria
            .entry(kind)
            .or_default()
            .push(criterion.into());
        self
    }

    /// The same, stopped containers included.
    pub(crate) fn including_stopped(self) -> Self {
        Self {
            states: States::Every,
            ..self
        }
    }
}

impl<Time: Clock + Sync> Engine<Time> {
    /// The containers `filter` selects.
    pub(crate) async fn list(
        &self,
        filter: &Filter,
        limit: Duration,
    ) -> Result<Vec<ContainerSummary>, Fault> {
        let options = ListContainersOptionsBuilder::new()
            .all(filter.states == States::Every)
            .filters(&filter.criteria)
            .build();
        let docker = self.client().await?;
        self.answer(limit, docker.list_containers(Some(options)))
            .await
    }

    /// The description of the container `identifier`.
    pub(crate) async fn inspect(
        &self,
        identifier: &str,
        limit: Duration,
    ) -> Result<ContainerInspectResponse, Fault> {
        let docker = self.client().await?;
        self.answer(limit, docker.inspect_container(identifier, None))
            .await
    }

    /// Restart the container `identifier`.
    pub(crate) async fn restart(&self, identifier: &str, limit: Duration) -> Result<(), Fault> {
        let docker = self.client().await?;
        self.answer(limit, docker.restart_container(identifier, None))
            .await
    }

    /// Delete the container `identifier`, which must not be running.
    pub(crate) async fn delete(&self, identifier: &str, limit: Duration) -> Result<(), Fault> {
        let docker = self.client().await?;
        self.answer(limit, docker.remove_container(identifier, None))
            .await
    }

    /// The description of every container `filter` selects.
    pub(crate) async fn described(
        &self,
        filter: &Filter,
        limit: Duration,
    ) -> Result<Vec<ContainerInspectResponse>, Fault> {
        let listed = self.list(filter, limit).await?;
        inspect_each(self, listed, limit).await
    }
}

async fn inspect_each<Time: Clock + Sync>(
    engine: &Engine<Time>,
    listed: Vec<ContainerSummary>,
    limit: Duration,
) -> Result<Vec<ContainerInspectResponse>, Fault> {
    let mut described = Vec::new();
    for summary in listed {
        let identifier = summary.id.unwrap_or_default();
        described.push(engine.inspect(&identifier, limit).await?);
    }
    Ok(described)
}
