//! Which Docker daemon install renders the agent for: a rootless one when `DOCKER_HOST` names a
//! socket below the users' runtime directories, the rootful one otherwise.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use aegis_application::{
    ACCOUNT_NAME, HostVariables, InstallError, OwnerId, Reason, RootlessDaemon, STATE_ROOT,
};
use aegis_domain::HostPath;

use super::account::Known;
use crate::HostValues;

const DOCKER_HOST: &str = "DOCKER_HOST";
const SOCKET_VARIABLE: &str = "AEGIS_HOST_DOCKER_SOCKET";

/// What the environment of install says about the Docker daemon and the host.
#[derive(Debug, Clone, Default)]
pub struct DockerEnvironment(BTreeMap<String, String>);

impl DockerEnvironment {
    /// These `variables`, by name.
    #[must_use]
    pub const fn new(variables: BTreeMap<String, String>) -> Self {
        Self(variables)
    }

    /// `DOCKER_HOST` and the `AEGIS_HOST_*` variables of this process.
    #[must_use]
    pub fn from_environment() -> Self {
        let names = std::env::vars_os().filter_map(|pair| pair.0.into_string().ok());
        let valued = |name: String| std::env::var(&name).ok().map(|value| (name, value));
        Self(names.filter(is_read).filter_map(valued).collect())
    }

    fn get(&self, name: &str) -> Option<&str> {
        let value = self.0.get(name).map(String::as_str);
        value.filter(|text| !text.is_empty())
    }
}

fn is_read(name: &String) -> bool {
    name == DOCKER_HOST || name.starts_with("AEGIS_HOST_")
}

/// A socket below the runtime directory of a user.
#[derive(Debug)]
pub(super) struct Claim {
    socket: PathBuf,
    runtime: PathBuf,
    user: OwnerId,
}

/// The claim `socket` makes when it is below `<runtimes>/<uid>/`.
fn claim_of(socket: &Path, runtimes: &Path) -> Option<Claim> {
    let mut below = socket.strip_prefix(runtimes).ok()?.components();
    let user = below.next()?.as_os_str().to_str()?;
    below.next()?;
    Some(Claim {
        socket: socket.to_path_buf(),
        runtime: runtimes.join(user),
        user: OwnerId::new(user.parse().ok()?),
    })
}

fn refused(reason: &str) -> InstallError {
    InstallError::DockerSocket(Reason::new(&reason))
}

fn unmatched(named: &str) -> InstallError {
    refused(&format!(
        "{SOCKET_VARIABLE}={named} names a rootless daemon that {DOCKER_HOST} does not, so \
         install would start the stacks on another one; run `sudo {DOCKER_HOST}=unix://{named} \
         aegis ...` with the same arguments"
    ))
}

/// The rootless daemon `environment` selects, if any.
pub(super) fn selected(
    environment: &DockerEnvironment,
    runtimes: &Path,
) -> Result<Option<Claim>, InstallError> {
    let host = environment.get(DOCKER_HOST);
    let host = host.and_then(|value| value.strip_prefix("unix://"));
    let named = environment.get(SOCKET_VARIABLE);
    let named = named.filter(|value| Path::new(value).starts_with(runtimes));
    if let Some(named) = named.filter(|value| host != Some(value)) {
        return Err(unmatched(named));
    }
    Ok(host.and_then(|socket| claim_of(Path::new(socket), runtimes)))
}

fn host_path(path: &Path) -> Result<HostPath, InstallError> {
    HostPath::new(path.to_string_lossy())
        .map_err(|failure| refused(&format!("{}: {failure}", path.display())))
}

/// The `AEGIS_HOST_*` of the daemon's user, each replaced by the one the environment sets.
fn variables(
    claim: &Claim,
    known: &Known,
    environment: &DockerEnvironment,
) -> Result<HostVariables, InstallError> {
    let invalid = |failure: crate::HostValueError| refused(&failure.to_string());
    let defaults = [
        ("AEGIS_HOST_UID", known.owner().number().to_string()),
        ("AEGIS_HOST_GID", known.group().number().to_string()),
        ("AEGIS_HOST_HOME", STATE_ROOT.to_owned()),
        (SOCKET_VARIABLE, claim.socket.display().to_string()),
        (
            "AEGIS_HOST_RUNTIME_DIR",
            claim.runtime.display().to_string(),
        ),
    ];
    let values = defaults
        .iter()
        .try_fold(HostValues::none(), |values, (name, value)| {
            values.with(name, value)
        });
    let lookup = |name: &str| environment.get(name).map(str::to_owned);
    let set = HostValues::from_lookup(&lookup).map_err(invalid)?;
    let merged = values.map_err(invalid)?.overridden_by(&set);
    Ok(HostVariables::new(merged.variables().clone()))
}

/// The daemon of `claim`, which must be run by the `aegis` user `known`.
pub(super) async fn verified(
    claim: &Claim,
    known: &Known,
    environment: &DockerEnvironment,
) -> Result<RootlessDaemon, InstallError> {
    let metadata = tokio::fs::metadata(&claim.socket).await;
    let unreadable = |failure: std::io::Error| {
        refused(&format!("{}: {}", claim.socket.display(), failure.kind()))
    };
    let owner = OwnerId::new(metadata.map_err(unreadable)?.uid());
    if claim.user != known.owner() || owner != known.owner() {
        return Err(refused(&format!(
            "{} is not the rootless daemon of the {ACCOUNT_NAME} user ({}): only that user's \
             daemon is supported",
            claim.socket.display(),
            known.owner()
        )));
    }
    Ok(RootlessDaemon::new(
        host_path(&claim.socket)?,
        host_path(&claim.runtime)?,
        variables(claim, known, environment)?,
    ))
}
