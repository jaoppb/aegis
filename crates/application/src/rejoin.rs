//! The port that puts the services of a tailnet node back on the network namespace of its sidecar.

use std::future::Future;

use aegis_domain::{NodeLabel, ProjectName};

use crate::source::Reason;

/// Repairs the services that share the network namespace of a node's sidecar.
///
/// A sidecar that restarts outside Compose (a crash, `docker restart`) gets a new namespace, and
/// the containers that joined the old one keep running on a dead one. Only containers that join a
/// sidecar of the project are in scope: nothing else is ever touched.
pub trait Rejoin {
    /// Restart the containers of `project` that joined the sidecar of `node` before that sidecar
    /// last started, so they join its current namespace. It does nothing when none did.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when the containers cannot be listed or restarted.
    fn rejoin(
        &self,
        project: &ProjectName,
        node: &NodeLabel,
    ) -> impl Future<Output = Result<(), Reason>> + Send;
}
