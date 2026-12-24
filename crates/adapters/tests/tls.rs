//! The controller's TLS: the node certificate from the local API of `tailscaled`, served on the port, kept
//! fresh, with a redirect for a plain request. The certificates under `fixtures/tls` are throwaway
//! test pairs (a test AUTHORITY, and two leaves for `ctl.tail1234.ts.net`).

pub mod localapi;
pub mod temp_root;

use std::future::{Future, ready};
use std::net::SocketAddr;
use std::sync::Arc;

use aegis_adapters::api::serve_agent_for;
use aegis_adapters::tailscale::LocalApi;
use aegis_adapters::tls::{TailscaleCertificates, TlsError, TlsListener, TlsServing};
use aegis_application::{
    OwnName, OwnNameSource, OwnNames, OwnNamesError, PeerAddress, WhoIs, WhoIsError,
};
use axum::Router;
use axum::extract::ConnectInfo;
use axum::http::StatusCode;
use axum::routing::get;
use rustls::RootCertStore;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsConnector;

use localapi::{FakeTailscaled, Reply};

#[cfg(test)]
const AUTHORITY: &[u8] = include_bytes!("fixtures/tls/ca.pem");
#[cfg(test)]
const NODE: &[u8] = include_bytes!("fixtures/tls/node.pem");
#[cfg(test)]
const RENEWED: &[u8] = include_bytes!("fixtures/tls/renewed.pem");
#[cfg(test)]
const NAME: &str = "ctl.tail1234.ts.net";

#[cfg(test)]
struct Names(Option<&'static str>);

#[cfg(test)]
impl OwnNameSource for Names {
    fn read(&self) -> impl Future<Output = Result<OwnNames, OwnNamesError>> + Send {
        ready(Ok(OwnNames::of_node(self.0, ["100.64.0.7"])))
    }
}

/// A daemon whose certificate requests get `pairs` in turn.
#[cfg(test)]
async fn printing(pairs: Vec<&'static [u8]>) -> FakeTailscaled {
    FakeTailscaled::start(pairs.into_iter().map(Reply::answering).collect()).await
}

#[cfg(test)]
async fn serving(daemon: &FakeTailscaled) -> Result<TlsServing, TlsError> {
    let certificates = TailscaleCertificates::asking(daemon.client());
    TlsServing::start(&Names(Some("ctl.tail1234.ts.net.")), certificates).await
}

/// A controller-like server: `/who` answers the peer address the connection info carries.
#[cfg(test)]
async fn serve(tls: &TlsServing) -> SocketAddr {
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = tcp.local_addr().unwrap();
    let listener = TlsListener::new(tcp, tls.config().unwrap(), tls.name()).unwrap();
    let router = Router::new().route(
        "/who",
        get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.ip().to_string() }),
    );
    let service = router.into_make_service_with_connect_info::<SocketAddr>();
    let serving = axum::serve(listener.served(), service);
    tokio::spawn(async move { serving.await });
    address
}

#[cfg(test)]
fn connector() -> TlsConnector {
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(AUTHORITY) {
        roots.add(certificate.unwrap()).unwrap();
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    TlsConnector::from(Arc::new(config))
}

/// The leaf the server presented and what it answered to `GET path`.
#[cfg(test)]
async fn get_over_tls(address: SocketAddr, path: &str) -> (Vec<u8>, String) {
    let stream = TcpStream::connect(address).await.unwrap();
    let server = ServerName::try_from(NAME).unwrap();
    let mut tls = connector().connect(server, stream).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: {NAME}\r\nConnection: close\r\n\r\n");
    tls.write_all(request.as_bytes()).await.unwrap();
    let mut body = String::new();
    drop(tls.read_to_string(&mut body).await);
    let (_, connection) = tls.get_ref();
    let leaf = connection.peer_certificates().unwrap().first().unwrap();
    (leaf.as_ref().to_vec(), body)
}

#[cfg(test)]
async fn get_plain(address: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
}

#[test]
fn a_tls_client_reaches_the_api_and_the_handler_sees_its_address() {
    block_on(async {
        let tls = serving(&printing(vec![NODE]).await).await.unwrap();
        let address = serve(&tls).await;
        let (_, answer) = get_over_tls(address, "/who").await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.ends_with("127.0.0.1"), "{answer}");
    });
}

#[test]
fn a_plain_request_is_redirected_to_the_https_name_of_the_node() {
    block_on(async {
        let tls = serving(&printing(vec![NODE]).await).await.unwrap();
        let address = serve(&tls).await;
        let request = "GET /v1/fleet?x=1 HTTP/1.1\r\nHost: evil.example\r\n\r\n";
        let answer = get_plain(address, request).await;
        let location = format!(
            "Location: https://{NAME}:{}/v1/fleet?x=1\r\n",
            address.port()
        );
        assert!(answer.starts_with("HTTP/1.1 308"), "{answer}");
        assert!(answer.contains(&location), "{answer}");
        assert!(!answer.contains("evil"), "{answer}");
    });
}

#[test]
fn a_plain_request_with_an_absolute_target_is_redirected_to_the_root() {
    block_on(async {
        let tls = serving(&printing(vec![NODE]).await).await.unwrap();
        let address = serve(&tls).await;
        let answer = get_plain(address, "GET http://evil.example/x HTTP/1.1\r\n\r\n").await;
        let location = format!("Location: https://{NAME}:{}/\r\n", address.port());
        assert!(answer.contains(&location), "{answer}");
    });
}

#[test]
fn a_renewal_changes_the_certificate_without_a_restart() {
    block_on(async {
        let daemon = printing(vec![NODE, RENEWED]).await;
        let tls = serving(&daemon).await.unwrap();
        let address = serve(&tls).await;
        let (before, _) = get_over_tls(address, "/who").await;
        tls.renew().await.unwrap();
        let (after, _) = get_over_tls(address, "/who").await;
        assert_ne!(before, after);
    });
}

#[test]
fn a_failed_renewal_keeps_the_certificate_being_served() {
    block_on(async {
        let daemon = printing(vec![NODE, b"not a certificate"]).await;
        let tls = serving(&daemon).await.unwrap();
        let address = serve(&tls).await;
        let (before, _) = get_over_tls(address, "/who").await;
        assert_eq!(tls.renew().await, Err(TlsError::Unusable));
        let (after, _) = get_over_tls(address, "/who").await;
        assert_eq!(before, after);
    });
}

#[test]
fn the_certificate_is_asked_for_the_full_name_as_a_pair() {
    block_on(async {
        let daemon = printing(vec![NODE]).await;
        serving(&daemon).await.unwrap();
        let targets = daemon.asked().into_iter().map(|asked| asked.target);
        let expected = format!("/localapi/v0/cert/{NAME}?type=pair");
        assert_eq!(targets.collect::<Vec<_>>(), vec![expected]);
    });
}

#[test]
fn no_certificate_at_start_is_a_fixed_refusal_that_never_shows_what_tailscaled_answered() {
    block_on(async {
        let broken = Reply::refusing(StatusCode::INTERNAL_SERVER_ERROR, b"secret");
        let daemon = FakeTailscaled::start(vec![broken]).await;
        let error = serving(&daemon).await.err().unwrap();
        assert_eq!(error, TlsError::Refused);
        assert!(!error.to_string().contains("secret"));
    });
}

#[test]
fn a_denied_certificate_names_the_operator_fix_and_never_shows_what_tailscaled_answered() {
    block_on(async {
        let denied = Reply::refusing(StatusCode::FORBIDDEN, b"cert access denied: secret");
        let daemon = FakeTailscaled::start(vec![denied]).await;
        let error = serving(&daemon).await.err().unwrap();
        assert_eq!(error, TlsError::Denied);
        assert!(error.to_string().contains("--operator"));
        assert!(!error.to_string().contains("secret"));
    });
}

#[test]
fn a_tailnet_without_https_certificates_names_the_setting_to_turn_on() {
    block_on(async {
        let body = b"your Tailscale account does not support getting TLS certs\n";
        let disabled = Reply::refusing(StatusCode::INTERNAL_SERVER_ERROR, body);
        let daemon = FakeTailscaled::start(vec![disabled]).await;
        let error = serving(&daemon).await.err().unwrap();
        assert_eq!(error, TlsError::Disabled);
        assert!(error.to_string().contains("turn on HTTPS Certificates"));
        assert!(error.to_string().contains("DNS page"));
        assert!(!error.to_string().contains("account"));
    });
}

#[test]
fn an_answer_without_a_certificate_and_key_is_unusable() {
    block_on(async {
        let daemon = printing(vec![AUTHORITY]).await;
        let error = serving(&daemon).await.err();
        assert_eq!(error, Some(TlsError::Unusable));
    });
}

#[test]
fn a_socket_that_does_not_exist_is_unavailable() {
    block_on(async {
        let local = LocalApi::at_socket("/nonexistent/aegis-tailscaled.sock").unwrap();
        let certificates = TailscaleCertificates::asking(local);
        let error = TlsServing::start(&Names(Some(NAME)), certificates).await;
        assert!(matches!(error.err(), Some(TlsError::Unavailable(_))));
    });
}

#[test]
fn a_node_without_a_magic_dns_name_cannot_serve_tls() {
    block_on(async {
        let daemon = printing(vec![NODE]).await;
        let certificates = TailscaleCertificates::asking(daemon.client());
        let error = TlsServing::start(&Names(None), certificates).await.err();
        assert_eq!(error, Some(TlsError::Unnamed));
        assert_eq!(OwnName::new(NAME).unwrap().as_str(), NAME);
    });
}

#[cfg(test)]
fn block_on<Work: Future>(work: Work) -> Work::Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(work)
}

/// A whois that knows every peer as the controller.
#[cfg(test)]
struct Controller;

#[cfg(test)]
impl WhoIs for Controller {
    fn identify(
        &self,
        _peer: &PeerAddress,
    ) -> impl Future<Output = Result<aegis_domain::PeerIdentity, WhoIsError>> + Send {
        let tag = aegis_domain::TailnetTag::new("tag:aegis-controller").unwrap();
        let tags = std::iter::once(tag).collect::<aegis_domain::TailnetTags>();
        ready(Ok(aegis_domain::PeerIdentity::new(tags)))
    }
}

#[test]
fn the_agent_api_is_served_over_tls_and_a_plain_request_is_redirected() {
    block_on(async {
        let tls = serving(&printing(vec![NODE]).await).await.unwrap();
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = tcp.local_addr().unwrap();
        let listener = TlsListener::new(tcp, tls.config().unwrap(), tls.name()).unwrap();
        let served = serve_agent_for(listener.served(), Controller, Router::new());
        tokio::spawn(served);
        let (_, answer) = get_over_tls(address, "/v1/health").await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.contains("\"role\":\"agent\""), "{answer}");
        let plain = get_plain(address, "GET /v1/health HTTP/1.1\r\n\r\n").await;
        assert!(plain.starts_with("HTTP/1.1 308"), "{plain}");
    });
}
