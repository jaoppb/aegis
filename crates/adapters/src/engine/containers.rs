//! Listing and inspecting the containers Compose labelled.

use std::collections::HashMap;
use std::time::Duration;

use aegis_application::Clock;
use aegis_domain::ProjectName;
use bollard::models::{ContainerInspectResponse, ContainerSummary};
use bollard::query_parameters::ListContainersOptionsBuilder;

use super::{Engine, Fault};

/// The label Compose puts on everything a project creates.
pub(crate) const PROJECT_LABEL: &str = "com.docker.compose.project";

/// The label Compose puts on the containers of a service.
pub(crate) const SERVICE_LABEL: &str = "com.docker.compose.service";

/// Which containers to list, the running ones only unless stopped ones are asked for too.
#[derive(Debug, Clone, Default)]
pub(crate) struct Filter {
    criteria: HashMap<&'static str, Vec<String>>,
    all: bool,
}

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
        Self { all: true, ..self }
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
            .all(filter.all)
            .filters(&filter.criteria)
            .build();
        self.ask(limit, |docker| async move {
            docker.list_containers(Some(options)).await
        })
        .await
    }

    /// The description of the container `identifier`.
    pub(crate) async fn inspect(
        &self,
        identifier: &str,
        limit: Duration,
    ) -> Result<ContainerInspectResponse, Fault> {
        let identifier = identifier.to_owned();
        self.ask(limit, |docker| async move {
            docker.inspect_container(&identifier, None).await
        })
        .await
    }

    /// Restart the container `identifier`.
    pub(crate) async fn restart(&self, identifier: &str, limit: Duration) -> Result<(), Fault> {
        let identifier = identifier.to_owned();
        self.ask(limit, |docker| async move {
            docker.restart_container(&identifier, None).await
        })
        .await
    }

    /// Delete the container `identifier`, which must not be running.
    pub(crate) async fn delete(&self, identifier: &str, limit: Duration) -> Result<(), Fault> {
        let identifier = identifier.to_owned();
        self.ask(limit, |docker| async move {
            docker.remove_container(&identifier, None).await
        })
        .await
    }

    /// The description of every container `filter` selects.
    pub(crate) async fn described(
        &self,
        filter: &Filter,
        limit: Duration,
    ) -> Result<Vec<ContainerInspectResponse>, Fault> {
        let mut described = Vec::new();
        for summary in self.list(filter, limit).await? {
            let identifier = summary.id.unwrap_or_default();
            described.push(self.inspect(&identifier, limit).await?);
        }
        Ok(described)
    }
}

/// The value of the label `name` of a container, empty when it has none.
pub(crate) fn label<'found>(
    container: &'found ContainerInspectResponse,
    name: &str,
) -> &'found str {
    let config = container.config.as_ref();
    let labels = config.and_then(|config| config.labels.as_ref());
    labels
        .and_then(|labels| labels.get(name))
        .map_or("", String::as_str)
}

/// The image reference a container was made from, empty when unknown.
pub(crate) fn image(container: &ContainerInspectResponse) -> &str {
    let config = container.config.as_ref();
    let image = config.and_then(|config| config.image.as_deref());
    image.unwrap_or_default()
}

/// The status word of a container (`running`, `exited`, ...), empty when unknown.
pub(crate) fn status(container: &ContainerInspectResponse) -> String {
    let state = container.state.as_ref();
    let status = state.and_then(|state| state.status);
    status.map(|status| status.to_string()).unwrap_or_default()
}

/// The exit code of a container's last run.
pub(crate) fn exit_code(container: &ContainerInspectResponse) -> i32 {
    let state = container.state.as_ref();
    let code = state.and_then(|state| state.exit_code).unwrap_or_default();
    i32::try_from(code).unwrap_or(i32::MAX)
}

/// The health of a container: `none` when it has no check.
pub(crate) fn health(container: &ContainerInspectResponse) -> String {
    let state = container.state.as_ref();
    let health = state.and_then(|state| state.health.as_ref());
    let status = health.and_then(|health| health.status);
    let word = status.map(|status| status.to_string()).unwrap_or_default();
    if word.is_empty() {
        return "none".to_owned();
    }
    word
}
