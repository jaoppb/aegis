//! A fake `tailscaled`: an HTTP server on a unix socket that answers recorded replies and keeps
//! what it was asked.

use std::future::IntoFuture;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use aegis_adapters::tailscale::LocalApi;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::http::header::HOST;
use tokio::net::UnixListener;

use crate::temp_root::TempRoot;

/// One recorded answer of the daemon.
#[derive(Debug, Clone, Copy)]
pub struct Reply {
    /// The status of the answer.
    pub status: StatusCode,
    /// The bytes of the answer.
    pub body: &'static [u8],
}

impl Reply {
    /// A `200` that answers `body`.
    #[must_use]
    pub const fn answering(body: &'static [u8]) -> Self {
        Self {
            status: StatusCode::OK,
            body,
        }
    }

    /// `status` with `body`.
    #[must_use]
    pub const fn refusing(status: StatusCode, body: &'static [u8]) -> Self {
        Self { status, body }
    }
}

/// What one request asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The path and query.
    pub target: String,
    /// The `Host` header.
    pub host: String,
}

#[derive(Debug, Clone)]
struct Script {
    replies: Arc<Vec<Reply>>,
    asked: Arc<Mutex<Vec<Asked>>>,
}

/// The daemon answers `replies` in turn and repeats the last one.
#[derive(Debug)]
pub struct FakeTailscaled {
    socket: PathBuf,
    asked: Arc<Mutex<Vec<Asked>>>,
    _root: TempRoot,
}

#[cfg(test)]
async fn answer(State(script): State<Script>, request: Request) -> (StatusCode, &'static [u8]) {
    let target = request.uri().path_and_query().unwrap().to_string();
    let host = request.headers().get(HOST).unwrap().to_str().unwrap();
    let turn = {
        let mut asked = script.asked.lock().unwrap();
        let turn = asked.len();
        asked.push(Asked {
            target,
            host: host.to_owned(),
        });
        turn
    };
    let reply = script.replies[turn.min(script.replies.len().saturating_sub(1))];
    (reply.status, reply.body)
}

#[cfg(test)]
impl FakeTailscaled {
    /// Start answering on a socket of its own.
    ///
    /// # Panics
    ///
    /// When the socket cannot be made.
    pub async fn start(replies: Vec<Reply>) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let turn = NEXT.fetch_add(1, Ordering::SeqCst);
        // A unix socket path is limited to about 108 bytes, so both names stay short.
        let root = TempRoot::new(&format!("ts{turn}"));
        tokio::fs::create_dir_all(&*root).await.unwrap();
        let socket = root.join("s");
        let listener = UnixListener::bind(&socket).unwrap();
        let asked = Arc::default();
        let script = Script {
            replies: Arc::new(replies),
            asked: Arc::clone(&asked),
        };
        let router = Router::new().fallback(answer).with_state(script);
        tokio::spawn(axum::serve(listener, router).into_future());
        Self {
            socket,
            asked,
            _root: root,
        }
    }

    /// A client of this daemon.
    ///
    /// # Panics
    ///
    /// When the client cannot be built.
    #[must_use]
    pub fn client(&self) -> LocalApi {
        LocalApi::at_socket(&self.socket).unwrap()
    }

    /// Every request so far, in order.
    ///
    /// # Panics
    ///
    /// When a handler panicked.
    #[must_use]
    pub fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }
}
