//! The volumes Compose labelled, and the removal of them.

use std::time::Duration;

use aegis_application::Clock;
use bollard::models::Volume;
use bollard::query_parameters::{ListVolumesOptionsBuilder, RemoveVolumeOptions};
use std::collections::HashMap;

use super::{Engine, Fault};

impl<Time: Clock + Sync> Engine<Time> {
    /// The volumes that carry `label` (`name` or `name=value`).
    pub(crate) async fn volumes(&self, label: &str, limit: Duration) -> Result<Vec<Volume>, Fault> {
        let filters = HashMap::from([("label", vec![label.to_owned()])]);
        let options = ListVolumesOptionsBuilder::new().filters(&filters).build();
        let listed = self.ask(limit, |docker| async move {
            docker.list_volumes(Some(options)).await
        });
        Ok(listed.await?.volumes.unwrap_or_default())
    }

    /// Remove the volume `name`, which must not be in use.
    pub(crate) async fn remove_volume(&self, name: &str, limit: Duration) -> Result<(), Fault> {
        let name = name.to_owned();
        self.ask(limit, |docker| async move {
            docker
                .remove_volume(&name, None::<RemoveVolumeOptions>)
                .await
        })
        .await
    }
}
