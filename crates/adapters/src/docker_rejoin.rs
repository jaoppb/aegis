//! The Engine API adapter of the [`Rejoin`] port.
//!
//! A container that joins a sidecar with `network_mode: service:<sidecar>` is created with the
//! network mode `container:<sidecar id>`. A restart of the sidecar keeps that id but gives it a
//! new network namespace, so a joined container that started before the sidecar's latest start is
//! on a dead one. Only containers of the project whose network mode names the sidecar are ever
//! restarted.

use std::path::PathBuf;
use std::time::Duration;

use aegis_application::{Clock, Reason, Rejoin, tailscale_service_of};
use aegis_domain::{ProjectName, TailnetNode};
use bollard::models::ContainerInspectResponse;

use crate::engine::{self, Engine, Filter, Inspected};
use crate::tokio_runtime::TokioClock;

/// How long one call may take.
const DOCKER_TIMEOUT: Duration = Duration::from_mins(2);

/// Restarts the containers that joined a stale namespace of a sidecar, with the local Docker
/// daemon, rootless or rootful: the socket comes from `DOCKER_HOST`.
#[derive(Debug, Clone)]
pub struct DockerRejoin<Time = TokioClock> {
    engine: Engine<Time>,
}

impl Default for DockerRejoin {
    fn default() -> Self {
        Self {
            engine: Engine::from_environment(),
        }
    }
}

impl DockerRejoin {
    /// A rejoin on the daemon listening on the unix socket at `socket`.
    #[must_use]
    pub fn with_socket<Socket: Into<PathBuf>>(socket: Socket) -> Self {
        Self {
            engine: Engine::listening_on(socket),
        }
    }
}

impl<Time> DockerRejoin<Time> {
    /// The same rejoin, with `clock` deciding when a call has taken too long.
    #[must_use]
    pub fn with_clock<Other>(self, clock: Other) -> DockerRejoin<Other> {
        DockerRejoin {
            engine: self.engine.with_clock(clock),
        }
    }
}

impl<Time: Clock + Sync> DockerRejoin<Time> {
    async fn members(&self, project: &ProjectName) -> Result<Vec<Member>, Reason> {
        let filter = Filter::project(project);
        let described = self.engine.described(&filter, DOCKER_TIMEOUT).await?;
        Ok(described.iter().filter_map(Member::read_from).collect())
    }
}

/// Restart every one of `identifiers`, then report the first that could not be.
async fn restart<Time: Clock + Sync>(
    engine: &Engine<Time>,
    identifiers: &[&str],
) -> Result<(), Reason> {
    let mut outcome = Ok(());
    for identifier in identifiers {
        outcome = outcome.and(engine.restart(identifier, DOCKER_TIMEOUT).await);
    }
    Ok(outcome?)
}

impl<Time: Clock + Sync> Rejoin for DockerRejoin<Time> {
    async fn rejoin(&self, project: &ProjectName, node: &TailnetNode) -> Result<(), Reason> {
        let members = self.members(project).await?;
        let stale = stale_identifiers(&members, &owner_of(node));
        restart(&self.engine, &stale).await
    }
}

/// One running container of the project.
struct Member {
    identifier: String,
    service: String,
    network: String,
    started: String,
}

impl Member {
    /// The container a description stands for, or `None` when it has no service.
    fn read_from(described: &ContainerInspectResponse) -> Option<Self> {
        let service = Inspected::label(described, engine::SERVICE_LABEL);
        let host = described.host_config.as_ref();
        let network = host.and_then(|host| host.network_mode.clone());
        let state = described.state.as_ref();
        let started = state.and_then(|state| state.started_at.as_deref());
        (!service.is_empty()).then(|| Self {
            identifier: described.id.clone().unwrap_or_default(),
            service: service.to_owned(),
            network: network.unwrap_or_default(),
            started: sortable(started.unwrap_or_default()),
        })
    }
}

/// The start time with its fraction padded to nanoseconds, so that text order is time order:
/// Docker trims trailing zeros of the fraction.
fn sortable(started: &str) -> String {
    let trimmed = started.trim_end_matches('Z');
    let (seconds, fraction) = trimmed.split_once('.').unwrap_or((trimmed, ""));
    format!("{seconds}.{fraction:0<9}")
}

/// The compose service whose namespace the node's containers join: the VPN service of a node with
/// a `via`, whose sidecar joins it, else the node's own sidecar.
fn owner_of(node: &TailnetNode) -> String {
    node.via().map_or_else(
        || tailscale_service_of(node.hostname()),
        |via| via.as_str().to_owned(),
    )
}

/// The identifiers of the containers that joined the sidecar `service` before it last started.
fn stale_identifiers<'members>(members: &'members [Member], service: &str) -> Vec<&'members str> {
    let Some(sidecar) = members.iter().find(|member| member.service == service) else {
        return Vec::new();
    };
    let joined = format!("container:{}", sidecar.identifier);
    let behind = |member: &&Member| member.network == joined && member.started < sidecar.started;
    let found = members.iter().filter(behind);
    found.map(|member| member.identifier.as_str()).collect()
}
