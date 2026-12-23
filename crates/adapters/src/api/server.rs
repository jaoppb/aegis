//! The server side of the `/v1` API.
//!
//! Every request goes through [`Admitted`], which resolves the peer's tailnet identity and checks
//! its ACL tag before any handler runs.

use super::documented::AnyCalls;
use std::env::VarError;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use aegis_api::version_1::{HEALTH_PATH, Health, ProblemKind, Role};
use aegis_application::{
    AccessError, Admit, Authorizer, Caller, LinkWatch, OwnNameSource, PeerAddress, WhoIs,
};
use aegis_domain::{AegisRole, Logins, PeerIdentity, ValueError};
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::X_CONTENT_TYPE_OPTIONS;
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{Next, from_fn_with_state, map_response};
use axum::response::Response;
use axum::routing::get;
use axum::serve::{IncomingStream, Listener};
use axum::{Json, Router};
use tokio::net::TcpListener;

use super::browser::{Names, check};
use super::refusal::{Refusal, internal, method_not_allowed, no_such_route, not_admitted};
use super::shell::{Shell, router_of};
use crate::TailscaleStatus;
use crate::tls::{TailscaleCertificates, TlsServing};

/// The environment variable that names the address to listen on, normally a tailnet address.
pub(super) const LISTEN_VAR: &str = "AEGIS_LISTEN";

/// A server could not start or stopped.
#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    /// The async runtime could not be built.
    #[error("cannot start the async runtime: {0}")]
    Runtime(std::io::Error),
    /// The listen address could not be bound.
    #[error("cannot listen on {address}: {cause}")]
    Bind {
        /// The address that was asked for.
        address: SocketAddr,
        /// Why the bind failed.
        cause: std::io::Error,
    },
    /// The server stopped on an IO error.
    #[error("the server failed: {0}")]
    Serve(std::io::Error),
    /// `AEGIS_LISTEN` is not set.
    #[error("{LISTEN_VAR} is not set")]
    NotConfigured,
    /// `AEGIS_LISTEN` is not a socket address such as `100.64.0.7:7480`.
    #[error("{LISTEN_VAR} is not a socket address: {0}")]
    BadAddress(#[from] std::net::AddrParseError),
    /// The required ACL tag is not valid.
    #[error("invalid ACL tag: {0}")]
    Tag(#[from] ValueError),
    /// The tailnet interface of the sidecar this process shares is gone: the sidecar restarted.
    #[error(
        "the tailnet interface is gone, so the sidecar restarted: exiting to rejoin its namespace"
    )]
    LinkLost,
    /// Decrypted files left by an earlier run could not be removed.
    #[error("cannot remove stale decrypted files: {0}")]
    Sweep(aegis_application::StoreError),
    /// The environment names a Docker daemon Aegis does not talk to.
    #[error(transparent)]
    DockerEndpoint(#[from] crate::DockerEndpointError),
    /// The program that runs Compose is not installed.
    #[error(transparent)]
    ComposeMissing(#[from] crate::ComposeMissing),
    /// A required environment variable is not set.
    #[error("{0} is not set")]
    Missing(&'static str),
    /// An environment variable holds an invalid value.
    #[error("{variable} is invalid: {cause}")]
    Invalid {
        /// The variable.
        variable: &'static str,
        /// What is wrong with it.
        cause: String,
    },
    /// The tailnet certificate of the node could not be had or used.
    #[error("cannot serve over TLS: {0}")]
    Tls(#[from] crate::tls::TlsError),
    /// The client for the controller could not be built.
    #[error("cannot build the controller client: {0}")]
    Client(#[from] super::ClientError),
    /// There is no client for the local `tailscaled`.
    #[error(transparent)]
    Tailscale(#[from] crate::tailscale::LocalApiError),
}

/// The address a server listens on, normally an address of the tailnet interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListenAddress(SocketAddr);

impl ListenAddress {
    pub(super) const fn socket(self) -> SocketAddr {
        self.0
    }
}

impl FromStr for ListenAddress {
    type Err = std::net::AddrParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

/// How often a process looks for the tailnet interface of its sidecar.
const LINK_PERIOD: Duration = Duration::from_secs(5);

/// Resolve with [`ServeError::LinkLost`] once the namespace of this process lost its tailnet
/// interface, which only a restart of the process on the sidecar's new namespace repairs.
pub(super) async fn tailnet_lost() -> ServeError {
    let watch = LinkWatch::new(crate::SysfsLink::default());
    crate::until_lost(watch, LINK_PERIOD).await;
    ServeError::LinkLost
}

const fn role_of(role: Role) -> AegisRole {
    match role {
        Role::Agent => AegisRole::Agent,
        Role::Controller => AegisRole::Controller,
    }
}

/// The shared state of the guard: the authorizer every request goes through.
type Gate<Lookup> = Arc<Authorizer<Lookup>>;

/// The peer address the transport recorded. A request without one means the server was wired
/// without connection info, and it is refused.
fn peer_of(request: &Request) -> Result<PeerAddress, Refusal> {
    let connection = request.extensions().get::<ConnectInfo<SocketAddr>>();
    let unwired = || internal("the server was wired without connection info");
    let ConnectInfo(address) = connection.ok_or_else(unwired)?;
    Ok(PeerAddress::new(address.to_string()))
}

/// The refusal of a peer the guard does not let through. The reason a lookup failed is never
/// part of it: it can hold what `tailscaled` answered.
fn refusal_of(error: &AccessError) -> Refusal {
    match error {
        AccessError::Denied => not_admitted(),
        AccessError::Unavailable(_) => Refusal::new(
            StatusCode::SERVICE_UNAVAILABLE,
            ProblemKind::IdentityUnavailable,
            &"the caller could not be identified: the whois lookup failed",
        ),
    }
}

/// Resolve the peer of a request before any route runs, and keep its identity for the route's own
/// check. A peer that is no tailnet node, or that cannot be resolved, never reaches a route.
async fn identify<Lookup>(
    State(gate): State<Gate<Lookup>>,
    mut request: Request,
    next: Next,
) -> Result<Response, Refusal>
where
    Lookup: WhoIs + Send + Sync + 'static,
{
    let peer = peer_of(&request)?;
    let identity = gate
        .identify(&peer)
        .await
        .map_err(|error| refusal_of(&error))?;
    request.extensions_mut().insert(identity);
    Ok(next.run(request).await)
}

/// The answer to `GET /v1/health`: which side of the API the server is.
#[utoipa::path(
    get,
    path = HEALTH_PATH,
    operation_id = "health",
    tags = ["agent", "operator"],
    responses(
        (status = 200, description = "The server is up; the body says which side it is.", body = Health),
        AnyCalls,
    ),
)]
pub(super) async fn health(State(role): State<Role>) -> Json<Health> {
    Json(Health::for_role(role))
}

/// The authorizer and the callers one group of routes admits.
struct Door<Lookup> {
    gate: Gate<Lookup>,
    admit: Admit,
    names: Names,
}

impl<Lookup> Clone for Door<Lookup> {
    fn clone(&self) -> Self {
        Self {
            gate: Arc::clone(&self.gate),
            admit: self.admit,
            names: self.names.clone(),
        }
    }
}

/// Let the request through when the identity [`identify`] resolved is one the route admits, and
/// keep who the caller is for the route's own checks.
async fn admit<Lookup>(
    State(door): State<Door<Lookup>>,
    mut request: Request,
    next: Next,
) -> Result<Response, Refusal>
where
    Lookup: WhoIs + Send + Sync + 'static,
{
    let identity = request.extensions().get::<PeerIdentity>();
    let known = identity.ok_or_else(|| internal("the peer of the request was not resolved"))?;
    door.gate
        .admits(known, door.admit)
        .map_err(|error| refusal_of(&error))?;
    let caller = door.gate.caller_of(known);
    if caller == Caller::Operator {
        let own = door.names.read().await?;
        check(&own, &request)?;
    }
    request.extensions_mut().insert(caller);
    Ok(next.run(request).await)
}

/// The routes of a server, by who may call them. A route is open to the tagged peer unless it is
/// added on purpose for operators, so a new route fails closed.
#[derive(Debug, Default)]
pub struct Routes {
    tagged: Router,
    operators: Router,
    either: Router,
    shell: Router,
}

impl Routes {
    /// The routes only the tagged peer may call.
    #[must_use]
    pub fn tagged(self, routes: Router) -> Self {
        Self {
            tagged: self.tagged.merge(routes),
            ..self
        }
    }

    /// The routes only an operator may call.
    #[must_use]
    pub fn operators(self, routes: Router) -> Self {
        Self {
            operators: self.operators.merge(routes),
            ..self
        }
    }

    /// The routes both the tagged peer and an operator may call.
    #[must_use]
    pub fn either(self, routes: Router) -> Self {
        Self {
            either: self.either.merge(routes),
            ..self
        }
    }
}

impl Routes {
    /// The dashboard `shell`, served to any peer that reaches the server: its files hold no
    /// data, and the app learns from `/v1` whether the caller is admitted.
    #[must_use]
    pub fn shell(self, shell: Shell) -> Self {
        Self {
            shell: router_of(shell),
            ..self
        }
    }
}

impl From<Router> for Routes {
    fn from(routes: Router) -> Self {
        Self::default().tagged(routes)
    }
}

fn guarded<Lookup>(routes: Router, door: Door<Lookup>) -> Router
where
    Lookup: WhoIs + Send + Sync + 'static,
{
    let answered = routes.method_not_allowed_fallback(|| async { method_not_allowed() });
    answered.layer(from_fn_with_state(door, admit::<Lookup>))
}

/// The `/v1` routes of a server with `role`, and the `routes` it adds, each group behind its own
/// admission check and all behind the resolution of the peer. A method a route does not take is
/// answered behind the check of that route, and a path no route has behind the check that admits
/// either caller, so a peer that is admitted nowhere gets the guard's refusal on every path and
/// learns nothing about which routes exist.
fn router<Lookup>(face: &Face, authorizer: Authorizer<Lookup>, routes: Routes) -> Router
where
    Lookup: WhoIs + Send + Sync + 'static,
{
    let gate = Arc::new(authorizer);
    let role = face.role;
    let door = |admit| Door {
        gate: Arc::clone(&gate),
        admit,
        names: face.names.clone(),
    };
    let health = Router::new()
        .route(HEALTH_PATH, get(health))
        .with_state(role);
    let open = routes.either.merge(health);
    let guarded_routes = [
        guarded(routes.tagged, door(Admit::Tagged)),
        guarded(routes.operators, door(Admit::Operator)),
        guarded(
            open.fallback(|| async { no_such_route() }),
            door(Admit::Either),
        ),
    ];
    let merged = guarded_routes
        .into_iter()
        .fold(routes.shell, |all, group| all.merge(group));
    let identified = merged.layer(from_fn_with_state(gate, identify::<Lookup>));
    hardened(identified, role)
}

/// The routes of a controller, whose every answer tells a browser not to guess its media type:
/// the controller serves the dashboard on the same origin as its API. An agent's are unchanged.
fn hardened(routes: Router, role: Role) -> Router {
    match role {
        Role::Agent => routes,
        Role::Controller => routes.layer(map_response(|mut response: Response| async move {
            let nosniff = HeaderValue::from_static("nosniff");
            response
                .headers_mut()
                .insert(X_CONTENT_TYPE_OPTIONS, nosniff);
            response
        })),
    }
}

/// Serve the API of a server with `role` on `listener` until it fails. Peers are resolved with
/// `whois`, and only the other side's tag is admitted.
///
/// # Errors
///
/// Returns [`ServeError::Serve`] when the server stops on an IO error, and [`ServeError::Tag`] if
/// the built-in ACL tag were invalid.
pub async fn serve<Lookup>(
    listener: TcpListener,
    role: Role,
    whois: Lookup,
) -> Result<(), ServeError>
where
    Lookup: WhoIs + Send + Sync + 'static,
{
    serve_routes(listener, Guard::new(role, whois), Routes::default()).await
}

/// Serve a controller on `listener`: the health endpoint and the extra `routes`, behind the tag
/// check that admits only agents.
///
/// # Errors
///
/// The same as [`serve`].
pub async fn serve_controller<Lookup>(
    listener: TcpListener,
    whois: Lookup,
    routes: Router,
) -> Result<(), ServeError>
where
    Lookup: WhoIs + Send + Sync + 'static,
{
    let guard = Guard::new(Role::Controller, whois);
    serve_routes(listener, guard, Routes::from(routes)).await
}

/// A controller's way of knowing its callers: how it resolves a peer, and which people it admits
/// as operators on the routes opened to them.
#[derive(Debug)]
pub struct Operated<Lookup> {
    whois: Lookup,
    operators: Logins,
    names: Names,
}

impl<Lookup> Operated<Lookup> {
    /// Resolve peers with `whois` and admit the people `operators`, whose requests must carry a
    /// `Host` that `names` reads (see [`OwnNameSource`]). With no operators, none is admitted.
    #[must_use]
    pub fn new<Source>(whois: Lookup, operators: Logins, names: Source) -> Self
    where
        Source: OwnNameSource + Send + Sync + 'static,
    {
        Self {
            whois,
            operators,
            names: Names::reading(names),
        }
    }
}

/// Serve a controller on `listener` that also admits operators on the routes `routes` opens to
/// them. Whatever is not opened to operators stays for agents alone.
///
/// # Errors
///
/// The same as [`serve`].
pub async fn serve_controller_for<Serving, Lookup>(
    listener: Serving,
    callers: Operated<Lookup>,
    routes: Routes,
) -> Result<(), ServeError>
where
    Serving: Listener<Addr = SocketAddr>,
    for<'conn> SocketAddr: Connected<IncomingStream<'conn, Serving>>,
    Lookup: WhoIs + Send + Sync + 'static,
{
    let guard = Guard::new(Role::Controller, callers.whois);
    let guard = guard.with_operators(callers.operators, callers.names);
    serve_routes(listener, guard, routes).await
}

/// Who a server is and how it resolves its peers.
pub(super) struct Guard<Lookup> {
    role: Role,
    whois: Lookup,
    operators: Logins,
    names: Names,
}

/// What a server presents: its side of the API and where it reads its own names.
struct Face {
    role: Role,
    names: Names,
}

impl<Lookup> Guard<Lookup> {
    /// A guard for a server with `role` that resolves peers with `whois` and admits no operator.
    pub(super) fn new(role: Role, whois: Lookup) -> Self {
        Self {
            role,
            whois,
            operators: Logins::default(),
            names: Names::none(),
        }
    }

    /// The same guard, which also admits `operators` on the routes that allow them, as long as
    /// their `Host` is a name `names` reads.
    fn with_operators(self, operators: Logins, names: Names) -> Self {
        Self {
            operators,
            names,
            ..self
        }
    }
}

/// Like [`serve`], with the `routes` added, each group behind its own admission check.
///
/// # Errors
///
/// The same as [`serve`].
pub(super) async fn serve_routes<Serving, Lookup>(
    listener: Serving,
    guard: Guard<Lookup>,
    routes: Routes,
) -> Result<(), ServeError>
where
    Serving: Listener<Addr = SocketAddr>,
    for<'conn> SocketAddr: Connected<IncomingStream<'conn, Serving>>,
    Lookup: WhoIs + Send + Sync + 'static,
{
    let authorizer = Authorizer::for_server(guard.whois, role_of(guard.role))?;
    let authorizer = authorizer.with_operators(guard.operators);
    let face = Face {
        role: guard.role,
        names: guard.names,
    };
    let service =
        router(&face, authorizer, routes).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, service)
        .await
        .map_err(ServeError::Serve)
}

/// The node's tailnet certificate; a server does not start without it.
pub(super) async fn tls_for() -> Result<TlsServing, ServeError> {
    let certificates = TailscaleCertificates::new()?;
    Ok(TlsServing::start(&TailscaleStatus::new()?, certificates).await?)
}

pub(super) fn listen_from(variable: Result<String, VarError>) -> Result<ListenAddress, ServeError> {
    let text = variable.map_err(|_| ServeError::NotConfigured)?;
    Ok(text.parse()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_takes_the_domain_role_of_its_side() {
        assert_eq!(role_of(Role::Agent), AegisRole::Agent);
        assert_eq!(role_of(Role::Controller), AegisRole::Controller);
    }

    #[test]
    fn a_missing_variable_is_not_configured() {
        let result = listen_from(Err(VarError::NotPresent));
        assert!(matches!(result, Err(ServeError::NotConfigured)));
    }

    #[test]
    fn a_bad_variable_is_a_bad_address() {
        let result = listen_from(Ok("nowhere".to_owned()));
        assert!(matches!(result, Err(ServeError::BadAddress(_))));
    }

    #[test]
    fn a_good_variable_is_a_listen_address() {
        let result = listen_from(Ok("100.64.0.7:7480".to_owned()));
        assert_eq!(result.unwrap(), "100.64.0.7:7480".parse().unwrap());
    }

    #[test]
    fn listen_addresses_parse_socket_addresses() {
        assert!("100.64.0.7:7480".parse::<ListenAddress>().is_ok());
        assert!("not-an-address".parse::<ListenAddress>().is_err());
    }
}
