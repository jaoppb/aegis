//! An address nothing listens on, for the tests of an unreachable peer.
//!
//! A port that was bound and then released can be taken by another test's server before the
//! connection is made, so the socket stays bound, never listens and lives until the process ends:
//! the port is reserved and every connection to it is refused.

use std::net::SocketAddr;
use std::sync::Mutex;

use tokio::net::TcpSocket;

#[cfg(test)]
static RESERVED: Mutex<Vec<TcpSocket>> = Mutex::new(Vec::new());

/// The `host:port` of a local port that refuses every connection until the process ends.
///
/// # Panics
///
/// When the loopback socket cannot be bound.
#[cfg(test)]
#[must_use]
pub fn address() -> String {
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
    let address = socket.local_addr().unwrap();
    RESERVED.lock().unwrap().push(socket);
    address.to_string()
}

/// The `http://` URL of [`address`].
///
/// # Panics
///
/// When the loopback socket cannot be bound.
#[cfg(test)]
#[must_use]
pub fn url() -> String {
    format!("http://{}", address())
}
