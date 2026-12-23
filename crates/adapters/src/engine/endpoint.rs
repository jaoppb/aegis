//! Which daemon the Engine API calls go to: a unix socket only.

use std::path::PathBuf;

/// Where the daemon listens when `DOCKER_HOST` is unset.
const DEFAULT_SOCKET: &str = "/var/run/docker.sock";

/// The environment asks for a daemon Aegis does not talk to.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DockerEndpointError {
    /// `DOCKER_HOST` is not a `unix://` path.
    #[error("DOCKER_HOST is not supported: only unix:// sockets are")]
    Host,
    /// `DOCKER_CONTEXT` names a context other than `default`.
    #[error("DOCKER_CONTEXT is not supported: only the default context is")]
    Context,
}

impl DockerEndpointError {
    /// The variable that is wrong.
    #[must_use]
    pub const fn variable(&self) -> &'static str {
        match self {
            Self::Host => "DOCKER_HOST",
            Self::Context => "DOCKER_CONTEXT",
        }
    }
}

/// The socket `host` (`DOCKER_HOST`) and `context` (`DOCKER_CONTEXT`) name; an empty value counts
/// as unset.
fn socket_of(host: Option<&str>, context: Option<&str>) -> Result<PathBuf, DockerEndpointError> {
    let context = context.filter(|name| !name.is_empty() && *name != "default");
    if context.is_some() {
        return Err(DockerEndpointError::Context);
    }
    let Some(host) = host.filter(|value| !value.is_empty()) else {
        return Ok(PathBuf::from(DEFAULT_SOCKET));
    };
    let path = host.strip_prefix("unix://");
    let path = path.filter(|path| !path.is_empty());
    path.map(PathBuf::from).ok_or(DockerEndpointError::Host)
}

/// The unix socket of the daemon the environment names.
///
/// # Errors
///
/// Returns a [`DockerEndpointError`] when `DOCKER_HOST` or `DOCKER_CONTEXT` asks for anything but
/// a local unix socket.
pub fn docker_socket_from_environment() -> Result<PathBuf, DockerEndpointError> {
    let read =
        |name: &str| std::env::var_os(name).map(|value| value.to_string_lossy().into_owned());
    let host = read("DOCKER_HOST");
    socket_of(host.as_deref(), read("DOCKER_CONTEXT").as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unix_docker_host_gives_its_path() {
        let found = socket_of(Some("unix:///run/user/1000/docker.sock"), None);
        assert_eq!(found, Ok(PathBuf::from("/run/user/1000/docker.sock")));
    }

    #[test]
    fn an_unset_docker_host_gives_the_default_socket() {
        let wanted = Ok(PathBuf::from(DEFAULT_SOCKET));
        assert_eq!(socket_of(None, None), wanted);
        assert_eq!(socket_of(Some(""), Some("default")), wanted);
    }

    #[test]
    fn a_tcp_or_ssh_docker_host_is_refused() {
        let hosts = ["tcp://10.0.0.1:2376", "ssh://me@host", "npipe:////./pipe/x"];
        let found = hosts.map(|host| socket_of(Some(host), None));
        assert_eq!(found, [const { Err(DockerEndpointError::Host) }; 3]);
    }

    #[test]
    fn a_docker_context_other_than_default_is_refused() {
        let found = socket_of(None, Some("remote"));
        assert_eq!(found, Err(DockerEndpointError::Context));
    }
}
