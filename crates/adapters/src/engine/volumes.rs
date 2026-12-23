//! The volumes Compose labelled, their creation and removal.

use std::collections::HashMap;
use std::time::Duration;

use aegis_application::Clock;
use bollard::models::{Volume, VolumeCreateRequest};
use bollard::query_parameters::{ListVolumesOptionsBuilder, RemoveVolumeOptions};

use super::{Engine, Fault};

impl<Time: Clock + Sync> Engine<Time> {
    /// The volumes that carry `label` (`name` or `name=value`).
    pub(crate) async fn volumes(&self, label: &str, limit: Duration) -> Result<Vec<Volume>, Fault> {
        let filters = HashMap::from([("label", vec![label.to_owned()])]);
        let options = ListVolumesOptionsBuilder::new().filters(&filters).build();
        let docker = self.client().await?;
        let listed = self.answer(limit, docker.list_volumes(Some(options)));
        Ok(listed.await?.volumes.unwrap_or_default())
    }

    /// Whether the volume `name` exists.
    pub(crate) async fn has_volume(&self, name: &str, limit: Duration) -> Result<bool, Fault> {
        let docker = self.client().await?;
        let looked = self.answer(limit, docker.inspect_volume(name)).await;
        match looked {
            Ok(_) => Ok(true),
            Err(fault) if fault.is_missing() => Ok(false),
            Err(fault) => Err(fault),
        }
    }

    /// Create the volume `name`, or keep the one that is there.
    pub(crate) async fn create_volume(&self, name: &str, limit: Duration) -> Result<(), Fault> {
        let request = VolumeCreateRequest {
            name: Some(name.to_owned()),
            ..VolumeCreateRequest::default()
        };
        let docker = self.client().await?;
        let created = self.answer(limit, docker.create_volume(request)).await;
        created.map(drop)
    }

    /// Remove the volume `name`, which must not be in use.
    pub(crate) async fn remove_volume(&self, name: &str, limit: Duration) -> Result<(), Fault> {
        let docker = self.client().await?;
        let removed = docker.remove_volume(name, None::<RemoveVolumeOptions>);
        self.answer(limit, removed).await
    }
}
