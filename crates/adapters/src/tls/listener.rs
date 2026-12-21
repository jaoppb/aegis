//! The listener of the controller: TLS on the port, and a redirect for a plain request.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use aegis_application::OwnName;
use axum::serve::{Listener, ListenerExt, TapIo};
use rustls::ServerConfig;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

use super::redirect::Redirect;

/// The first byte of a TLS handshake (a `ClientHello` record).
const HANDSHAKE_RECORD: u8 = 0x16;

/// How long a client may take to start and finish its TLS handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the listener rests after the system could not accept a connection.
const ACCEPT_REST: Duration = Duration::from_millis(100);

/// How many finished handshakes wait for the server to take them.
const WAITING: usize = 64;

/// A [`TlsListener`] that axum can pair with a [`SocketAddr`] as the connection info of a request.
pub type Served = TapIo<TlsListener, fn(&mut TlsStream<TcpStream>)>;

/// The tap of [`Served`], which does nothing: the tap type is what carries the peer address.
const fn untapped(_stream: &mut TlsStream<TcpStream>) {}

/// A connection whose TLS handshake is done, and its peer.
#[derive(Debug)]
struct Admitted {
    stream: TlsStream<TcpStream>,
    peer: SocketAddr,
}

/// A TCP connection and its peer, before anything is read from it.
struct Arrival {
    stream: TcpStream,
    peer: SocketAddr,
}

/// What turns a TCP connection into a TLS one, or into a redirect.
#[derive(Clone)]
struct Welcome {
    acceptor: TlsAcceptor,
    redirect: Arc<Redirect>,
    sender: mpsc::Sender<Admitted>,
}

/// The task that accepts connections; it ends with the listener.
#[derive(Debug)]
struct Accepting(JoinHandle<()>);

impl Drop for Accepting {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A TCP listener that serves TLS.
///
/// A connection that starts with a TLS record is handshaken with the node's certificate; any other
/// is a plain `http` client and is answered with a redirect to the `https` address of the same
/// path. Every connection is handled on a task of its own, so a slow client holds no one up.
#[derive(Debug)]
pub struct TlsListener {
    local: SocketAddr,
    receiver: mpsc::Receiver<Admitted>,
    _accepting: Accepting,
}

impl TlsListener {
    /// Serve `tcp` with `config`, redirecting plain requests to `name` at the port of `tcp`. It
    /// starts accepting at once, so it must be called inside a Tokio runtime.
    ///
    /// # Errors
    ///
    /// The error of reading the local address of `tcp`.
    pub fn new(tcp: TcpListener, config: Arc<ServerConfig>, name: &OwnName) -> io::Result<Self> {
        let local = tcp.local_addr()?;
        let (sender, receiver) = mpsc::channel(WAITING);
        let welcome = Welcome {
            acceptor: TlsAcceptor::from(config),
            redirect: Arc::new(Redirect::new(name.clone(), local.port())),
            sender,
        };
        let accepting = Accepting(tokio::spawn(accept_loop(tcp, welcome)));
        Ok(Self {
            local,
            receiver,
            _accepting: accepting,
        })
    }

    /// This listener, ready for `axum::serve` with the peer address as connection info.
    #[must_use]
    pub fn served(self) -> Served {
        let tap: fn(&mut TlsStream<TcpStream>) = untapped;
        self.tap_io(tap)
    }
}

/// Accept connections of `tcp` for as long as the listener lives.
async fn accept_loop(tcp: TcpListener, welcome: Welcome) {
    loop {
        admit(&welcome, next_tcp(&tcp).await);
    }
}

/// The next TCP connection of `tcp`, or `None` after resting from a failed accept.
async fn next_tcp(tcp: &TcpListener) -> Option<Arrival> {
    let accepted = tcp.accept().await;
    if accepted.is_err() {
        tokio::time::sleep(ACCEPT_REST).await;
    }
    accepted.ok().map(|(stream, peer)| Arrival { stream, peer })
}

/// Handshake or redirect the `arrival` on a task of its own.
fn admit(welcome: &Welcome, arrival: Option<Arrival>) {
    let Some(arrival) = arrival else {
        return;
    };
    tokio::spawn(receive(welcome.clone(), arrival));
}

/// The TLS stream of the arrival goes to the listener; a plain client is answered with a
/// redirect, and a handshake that fails or takes too long is dropped.
async fn receive(welcome: Welcome, arrival: Arrival) {
    let Arrival { stream, peer } = arrival;
    let Some(tls) = handshake(&welcome, stream).await else {
        return;
    };
    drop(welcome.sender.send(Admitted { stream: tls, peer }).await);
}

async fn handshake(welcome: &Welcome, stream: TcpStream) -> Option<TlsStream<TcpStream>> {
    let mut first = [0_u8; 1];
    let peeked = timeout(HANDSHAKE_TIMEOUT, stream.peek(&mut first)).await;
    let [record] = first;
    if !matches!(peeked, Ok(Ok(1))) {
        return None;
    }
    if record != HANDSHAKE_RECORD {
        welcome.redirect.answer(stream).await;
        return None;
    }
    let shaken = timeout(HANDSHAKE_TIMEOUT, welcome.acceptor.accept(stream)).await;
    shaken.ok()?.ok()
}

/// The next handshaken connection. The accepting task holds the sender for as long as the listener
/// lives, so a closed channel means that task is gone and nothing more will come.
async fn taken(receiver: &mut mpsc::Receiver<Admitted>) -> Admitted {
    match receiver.recv().await {
        Some(admitted) => admitted,
        None => std::future::pending().await,
    }
}

impl Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let admitted = taken(&mut self.receiver).await;
        (admitted.stream, admitted.peer)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        Ok(self.local)
    }
}
