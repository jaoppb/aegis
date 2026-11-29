//! The `docker` CLI adapter of the [`Rejoin`] port.
//!
//! A container that joins a sidecar with `network_mode: service:<sidecar>` is created with the
//! network mode `container:<sidecar id>`. A restart of the sidecar keeps that id but gives it a
//! new network namespace, so a joined container that started before the sidecar's latest start is
//! on a dead one. Only containers of the project whose network mode names the sidecar are ever
//! restarted.

use std::time::Duration;

use aegis_application::{Reason, Rejoin, tailscale_service_of};
use aegis_domain::{NodeLabel, ProjectName};
use tokio::process::Command;

use crate::cli;

/// How long one `docker` call may take.
const DOCKER_TIMEOUT: Duration = Duration::from_mins(2);

/// What `docker inspect` prints for each container, one line each.
const FORMAT: &str = "{{.Id}}|{{index .Config.Labels \"com.docker.compose.service\"}}|{{.HostConfig.NetworkMode}}|{{.State.Running}}|{{.State.StartedAt}}";

/// Restarts the containers that joined a stale namespace of a sidecar, with the local Docker
/// daemon, rootless or rootful: the socket comes from the inherited `DOCKER_HOST`.
#[derive(Debug, Clone)]
pub struct DockerRejoin {
    program: String,
}

impl Default for DockerRejoin {
    fn default() -> Self {
        Self::with_program("docker")
    }
}

impl DockerRejoin {
    /// A rejoin that runs the `program` executable.
    #[must_use]
    pub fn with_program<Program: Into<String>>(program: Program) -> Self {
        Self {
            program: program.into(),
        }
    }

    async fn docker(&self, arguments: &[&str]) -> Result<String, Reason> {
        let mut command = Command::new(&self.program);
        cli::inherit_only(&mut command, &cli::COMPOSE_INHERITED);
        command.args(arguments);
        let output = cli::run(command, String::new(), DOCKER_TIMEOUT).await?;
        cli::succeeded(&output, "docker")?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    async fn members(&self, project: &ProjectName) -> Result<Vec<Member>, Reason> {
        let label = format!("label=com.docker.compose.project={project}");
        let listed = self.docker(&["ps", "-aq", "--filter", &label]).await?;
        let identifiers: Vec<&str> = listed.split_whitespace().collect();
        match identifiers.as_slice() {
            [] => Ok(Vec::new()),
            _ => self.inspect(&identifiers).await,
        }
    }

    async fn inspect(&self, identifiers: &[&str]) -> Result<Vec<Member>, Reason> {
        let mut arguments = vec!["inspect", "--format", FORMAT];
        arguments.extend_from_slice(identifiers);
        let inspected = self.docker(&arguments).await?;
        Ok(inspected.lines().filter_map(Member::parse).collect())
    }

    async fn restart(&self, identifiers: &[&str]) -> Result<(), Reason> {
        let mut arguments = vec!["restart"];
        arguments.extend_from_slice(identifiers);
        self.docker(&arguments).await.map(drop)
    }
}

impl Rejoin for DockerRejoin {
    async fn rejoin(&self, project: &ProjectName, node: &NodeLabel) -> Result<(), Reason> {
        let members = self.members(project).await?;
        let stale = stale_identifiers(&members, &tailscale_service_of(node));
        match stale.as_slice() {
            [] => Ok(()),
            _ => self.restart(&stale).await,
        }
    }
}

/// One running container of the project, as `docker inspect` describes it.
struct Member {
    identifier: String,
    service: String,
    network: String,
    started: String,
}

impl Member {
    /// The container a line describes, or `None` when the line is malformed or the container is
    /// not running.
    fn parse(line: &str) -> Option<Self> {
        let fields: Vec<&str> = line.split('|').collect();
        let [identifier, service, network, running, started] =
            <[&str; 5]>::try_from(fields).ok()?;
        (running == "true").then(|| Self {
            identifier: identifier.to_owned(),
            service: service.to_owned(),
            network: network.to_owned(),
            started: sortable(started),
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

/// The identifiers of the containers that joined the sidecar `service` before it last started.
fn stale_identifiers<'members>(members: &'members [Member], service: &str) -> Vec<&'members str> {
    let sidecar = members.iter().find(|member| member.service == service);
    let stale = |sidecar: &Member| {
        let joined = format!("container:{}", sidecar.identifier);
        let behind =
            |member: &&Member| member.network == joined && member.started < sidecar.started;
        let found = members.iter().filter(behind);
        found.map(|member| member.identifier.as_str()).collect()
    };
    sidecar.map_or_else(Vec::new, stale)
}
