//! The local API of `tailscaled`: plain `HTTP` over its unix socket, which answers what the
//! `tailscale` CLI prints.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use reqwest::StatusCode;

use crate::http::BaseUrl;

/// The environment variable that names the socket of `tailscaled`.
const SOCKET_VAR: &str = "AEGIS_TAILSCALE_SOCKET";

/// Where `tailscaled` listens unless the variable says otherwise.
const DEFAULT_SOCKET: &str = "/var/run/tailscale/tailscaled.sock";

/// The only `Host` `tailscaled` answers on its socket.
const DAEMON: &str = "http://local-tailscaled.sock";

/// Why there is no client for `tailscaled`.
#[derive(Debug, thiserror::Error)]
pub enum LocalApiError {
    /// `AEGIS_TAILSCALE_SOCKET` is not an absolute path.
    #[error("{SOCKET_VAR} is invalid: it must be an absolute path")]
    RelativeSocket,
    /// The HTTP client could not be built.
    #[error("cannot build the client for tailscaled: {0}")]
    Client(#[source] reqwest::Error),
}

/// A request `tailscaled` did not answer: the socket cannot be reached, or the time ran out. It
/// holds nothing, so no text of the transport reaches an error.
#[derive(Debug)]
pub(crate) struct Unanswered;

/// What `tailscaled` answered. The body can hold key material, so it is never logged.
pub(crate) struct Answer {
    status: StatusCode,
    body: Vec<u8>,
}

impl Answer {
    pub(crate) const fn status(&self) -> StatusCode {
        self.status
    }

    pub(crate) fn body(&self) -> &[u8] {
        &self.body
    }
}

/// A client of the `tailscaled` that listens on one socket.
#[derive(Debug, Clone)]
pub struct LocalApi {
    client: reqwest::Client,
}

impl LocalApi {
    /// The client of the socket `AEGIS_TAILSCALE_SOCKET` names, or of the default one.
    ///
    /// # Errors
    ///
    /// A [`LocalApiError`] when the variable is not an absolute path or the client cannot be
    /// built. A socket that does not exist is no error here: the requests to it fail.
    pub fn from_environment() -> Result<Self, LocalApiError> {
        Self::at_socket(socket_from(std::env::var_os(SOCKET_VAR))?)
    }

    /// The client of the socket at `socket`.
    ///
    /// # Errors
    ///
    /// [`LocalApiError::Client`] when the client cannot be built.
    pub fn at_socket(socket: impl Into<PathBuf>) -> Result<Self, LocalApiError> {
        BaseUrl::install_crypto_provider();
        let builder = reqwest::Client::builder()
            .unix_socket(socket.into())
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
        let client = builder.build().map_err(LocalApiError::Client)?;
        Ok(Self { client })
    }

    /// Ask for `target`, a path with its query, and wait at most `limit` for the whole answer.
    pub(crate) async fn get(&self, target: &str, limit: Duration) -> Result<Answer, Unanswered> {
        let request = self.client.get(format!("{DAEMON}{target}")).timeout(limit);
        let response = BaseUrl::send(request).await.map_err(|_| Unanswered)?;
        let status = response.status();
        let body = response.bytes().await.map_err(|_| Unanswered)?;
        Ok(Answer {
            status,
            body: body.to_vec(),
        })
    }
}

/// The socket `variable` names; unset is the default one.
fn socket_from(variable: Option<OsString>) -> Result<PathBuf, LocalApiError> {
    let socket = variable.map_or_else(|| PathBuf::from(DEFAULT_SOCKET), PathBuf::from);
    if socket.is_absolute() {
        Ok(socket)
    } else {
        Err(LocalApiError::RelativeSocket)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_variable_is_the_default_socket() {
        let socket = socket_from(None).unwrap();
        assert_eq!(socket, PathBuf::from(DEFAULT_SOCKET));
    }

    #[test]
    fn an_absolute_path_is_the_socket() {
        let socket = socket_from(Some("/run/ts/d.sock".into())).unwrap();
        assert_eq!(socket, PathBuf::from("/run/ts/d.sock"));
    }

    #[test]
    fn a_relative_or_empty_value_is_refused() {
        let relative = socket_from(Some("tailscaled.sock".into()));
        let empty = socket_from(Some("".into()));
        assert!(matches!(relative, Err(LocalApiError::RelativeSocket)));
        assert!(matches!(empty, Err(LocalApiError::RelativeSocket)));
    }
}
