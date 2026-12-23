//! The volumes Compose labelled, and the removal of them.

use std::time::Duration;

use aegis_application::Clock;
use bollard::models::{Volume, VolumeCreateRequest};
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

    /// Whether the volume `name` exists.
    pub(crate) async fn has_volume(&self, name: &str, limit: Duration) -> Result<bool, Fault> {
        let name = name.to_owned();
        let looked = self.ask(
            limit,
            |docker| async move { docker.inspect_volume(&name).await },
        );
        match looked.await {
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
        self.ask(limit, |docker| async move {
            docker.create_volume(request).await.map(drop)
        })
        .await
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
