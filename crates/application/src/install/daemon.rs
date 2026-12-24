//! The rootless Docker daemon an install renders the agent for.

use std::collections::BTreeMap;

use aegis_domain::HostPath;

/// The `AEGIS_HOST_*` variables a rootless agent hands to its stacks, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostVariables(BTreeMap<String, String>);

impl HostVariables {
    /// These `variables`.
    #[must_use]
    pub const fn new(variables: BTreeMap<String, String>) -> Self {
        Self(variables)
    }

    /// The variables and their values, ordered by name.
    pub fn iter(&self) -> std::collections::btree_map::Iter<'_, String, String> {
        self.0.iter()
    }
}

impl<'items> IntoIterator for &'items HostVariables {
    type Item = (&'items String, &'items String);
    type IntoIter = std::collections::btree_map::Iter<'items, String, String>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A rootless daemon: its socket, the runtime directory of its user that holds it, and what the
/// stacks are told about the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootlessDaemon {
    socket: HostPath,
    runtime: HostPath,
    variables: HostVariables,
}

impl RootlessDaemon {
    /// The daemon listening at `socket`, below the runtime directory `runtime`.
    #[must_use]
    pub const fn new(socket: HostPath, runtime: HostPath, variables: HostVariables) -> Self {
        Self {
            socket,
            runtime,
            variables,
        }
    }

    /// The socket of the daemon.
    #[must_use]
    pub const fn socket(&self) -> &HostPath {
        &self.socket
    }

    /// The runtime directory of the daemon's user.
    #[must_use]
    pub const fn runtime(&self) -> &HostPath {
        &self.runtime
    }

    /// What the stacks are told about the host.
    #[must_use]
    pub const fn variables(&self) -> &HostVariables {
        &self.variables
    }
}
