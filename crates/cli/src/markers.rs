//! The markers of a host's agent through the controller: the section of `aegis status`, and
//! `aegis markers --host`.

use aegis_adapters::Marker;
use aegis_adapters::api::ApiClient;
use aegis_adapters::operator::{self, HostMarkers, Rendered};
use aegis_api::version_1::{Agent, ControllerStatus, HostStatus, MarkerListing};
use aegis_domain::{HostName, ProjectName, StackName};

use crate::args::{Flags, UsageError};
use crate::operate::{Failure, block_on, client, describe};

/// The project `--clear` names by its stack.
pub(crate) fn project_of(stack: &str) -> Result<ProjectName, UsageError> {
    StackName::new(stack)
        .and_then(|name| ProjectName::for_stack(&name))
        .map_err(|cause| UsageError::Invalid {
            flag: "--clear",
            cause,
        })
}

fn markers_of(listing: &MarkerListing) -> Vec<Marker> {
    listing
        .markers()
        .iter()
        .filter_map(Marker::from_status)
        .collect()
}

/// What the agent of `host` holds back, or why that could not be read.
async fn held_by(controller: &ApiClient, host: &HostStatus) -> Option<HostMarkers> {
    if host.agent() != Agent::Mapped {
        return None;
    }
    let name = host.host();
    let asked = match HostName::new(name) {
        Ok(valid) => controller.host_markers(&valid).await,
        Err(_) => return None,
    };
    Some(match asked {
        Ok(listing) => HostMarkers::held(name, markers_of(&listing)),
        Err(error) => HostMarkers::unavailable(name, describe(&error)),
    })
}

/// The markers of every host of `status` that has an agent, in order.
async fn of_hosts(controller: &ApiClient, status: &ControllerStatus) -> Vec<HostMarkers> {
    let mut found = Vec::new();
    for host in status.hosts() {
        found.extend(held_by(controller, host).await);
    }
    found
}

/// `aegis status`, with the markers of each host's agent.
pub(crate) fn status(
    controller: &ApiClient,
    status: &ControllerStatus,
) -> Result<Rendered, Failure> {
    let held = block_on(of_hosts(controller, status))?;
    Ok(operator::status_with_markers(status, &held))
}

/// `aegis markers --host <host> [--clear STACK]`: the markers of a host's agent, or the clearing of
/// one, through the controller.
pub(crate) fn remote(flags: &Flags, host: &HostName) -> Result<Rendered, Failure> {
    let controller = client(flags)?;
    let Some(stack) = flags.value("--clear") else {
        let listing = block_on(controller.host_markers(host))?;
        let listing = listing.map_err(Failure::Controller)?;
        return Ok(operator::markers(&markers_of(&listing)));
    };
    let project = project_of(stack)?;
    let cleared = block_on(controller.clear_host_marker(host, &project))?;
    cleared.map_err(Failure::Controller)?;
    Ok(operator::cleared(&project))
}
