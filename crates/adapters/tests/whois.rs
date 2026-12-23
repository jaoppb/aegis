//! Resolving a peer through the local API of `tailscaled`, faked on a unix socket.

pub mod localapi;
pub mod temp_root;

use aegis_adapters::TailscaleWhois;
use aegis_adapters::tailscale::LocalApi;
use aegis_application::{PeerAddress, WhoIs, WhoIsError};
use aegis_domain::{Logins, PeerIdentity, TailnetTag};
use axum::http::StatusCode;

use localapi::{Asked, FakeTailscaled, Reply};

const TAGGED: &[u8] = include_bytes!("fixtures/localapi/whois-tagged.json");
const PERSON: &[u8] = include_bytes!("fixtures/localapi/whois-person.json");

#[cfg(test)]
async fn identify(daemon: &FakeTailscaled, peer: &str) -> Result<PeerIdentity, WhoIsError> {
    TailscaleWhois::asking(daemon.client())
        .identify(&PeerAddress::new(peer))
        .await
}

#[test]
fn a_tagged_node_is_identified_from_the_recorded_reply() {
    block_on(async {
        let daemon = FakeTailscaled::start(vec![Reply::answering(TAGGED)]).await;
        let identity = identify(&daemon, "100.64.0.1:41000").await.unwrap();
        assert!(identity.has_tag(&TailnetTag::new("tag:aegis-agent").unwrap()));
        assert_eq!(identity.node().unwrap().as_str(), "web-1");
        let expected = Asked {
            target: "/localapi/v0/whois?addr=100.64.0.1:41000".to_owned(),
            host: "local-tailscaled.sock".to_owned(),
        };
        assert_eq!(daemon.asked(), vec![expected]);
    });
}

#[test]
fn a_person_is_identified_by_the_login_of_the_profile() {
    block_on(async {
        let daemon = FakeTailscaled::start(vec![Reply::answering(PERSON)]).await;
        let identity = identify(&daemon, "100.64.0.2:41000").await.unwrap();
        assert!(identity.is_operator(&Logins::parse_list("ada@example.com").unwrap()));
    });
}

#[test]
fn a_not_found_answer_is_an_unknown_peer() {
    block_on(async {
        let gone = Reply::refusing(StatusCode::NOT_FOUND, b"no match for IP:port\n");
        let daemon = FakeTailscaled::start(vec![gone]).await;
        let result = identify(&daemon, "100.64.0.9:1").await;
        assert_eq!(result, Err(WhoIsError::Unknown));
    });
}

#[test]
fn another_status_is_unavailable_without_the_body() {
    block_on(async {
        let broken = Reply::refusing(StatusCode::INTERNAL_SERVER_ERROR, b"secret");
        let daemon = FakeTailscaled::start(vec![broken]).await;
        let error = identify(&daemon, "100.64.0.1:1").await.unwrap_err();
        assert!(matches!(error, WhoIsError::Unavailable(_)));
        assert!(error.to_string().contains("tailscaled answered 500"));
        assert!(!error.to_string().contains("secret"));
    });
}

#[test]
fn an_unreadable_reply_is_unavailable_without_its_text() {
    block_on(async {
        let daemon = FakeTailscaled::start(vec![Reply::answering(br#"{"Node":"secret"}"#)]).await;
        let error = identify(&daemon, "100.64.0.1:1").await.unwrap_err();
        assert!(matches!(error, WhoIsError::Unavailable(_)));
        assert!(!error.to_string().contains("secret"));
    });
}

#[test]
fn a_socket_that_does_not_exist_is_unavailable() {
    block_on(async {
        let local = LocalApi::at_socket("/nonexistent/aegis-tailscaled.sock").unwrap();
        let whois = TailscaleWhois::asking(local);
        let result = whois.identify(&PeerAddress::new("100.64.0.1:1")).await;
        assert!(matches!(result, Err(WhoIsError::Unavailable(_))));
    });
}

#[cfg(test)]
fn block_on<Work: std::future::Future>(work: Work) -> Work::Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(work)
}
