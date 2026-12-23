//! The own names of the controller: read from the local API of `tailscaled` and kept for a
//! lifetime.

pub mod localapi;
pub mod temp_root;

use std::time::Duration;

use aegis_adapters::{Remembered, TailscaleStatus};
use aegis_application::{OwnNameSource, OwnNames, OwnNamesError};
use axum::http::StatusCode;

use localapi::{FakeTailscaled, Reply};

const STATUS: &[u8] = include_bytes!("fixtures/localapi/status.json");

#[cfg(test)]
async fn read_status(reply: Reply) -> Result<OwnNames, OwnNamesError> {
    let daemon = FakeTailscaled::start(vec![reply]).await;
    TailscaleStatus::asking(daemon.client()).read().await
}

#[test]
fn the_own_node_gives_its_name_its_short_name_and_its_addresses_but_no_peer() {
    block_on(async {
        let names = read_status(Reply::answering(STATUS)).await.unwrap();
        assert!(names.accepts("ctl.tail1.ts.net") && names.accepts("ctl"));
        assert!(names.accepts("100.64.0.7"));
        assert!(!names.accepts("other.ts.net"));
    });
}

#[test]
fn a_node_without_a_dns_name_is_known_by_its_addresses() {
    block_on(async {
        let json = br#"{"Self":{"DNSName":"","TailscaleIPs":["100.64.0.7"]}}"#;
        let names = read_status(Reply::answering(json)).await.unwrap();
        assert!(names.accepts("100.64.0.7"));
    });
}

#[test]
fn a_failed_or_unreadable_status_is_unavailable_without_its_text() {
    block_on(async {
        let refused = Reply::refusing(StatusCode::FORBIDDEN, b"secret");
        let failed = read_status(refused).await.unwrap_err();
        let unreadable = read_status(Reply::answering(b"secret")).await.unwrap_err();
        let empty = read_status(Reply::answering(b"{}")).await.unwrap_err();
        assert!(!failed.to_string().contains("secret"));
        assert!(!unreadable.to_string().contains("secret"));
        assert!(!empty.to_string().contains("secret"));
    });
}

#[test]
fn a_reading_is_reused_within_its_lifetime_and_read_again_past_it() {
    block_on(async {
        let daemon = FakeTailscaled::start(vec![Reply::answering(STATUS)]).await;
        let status = TailscaleStatus::asking(daemon.client());
        let remembered = Remembered::new(status);
        remembered.read().await.unwrap();
        remembered.read().await.unwrap();
        assert_eq!(daemon.asked().len(), 1);
        assert_eq!(daemon.asked()[0].target, "/localapi/v0/status?peers=false");
        let status = TailscaleStatus::asking(daemon.client());
        let expired = Remembered::lasting(status, Duration::ZERO);
        expired.read().await.unwrap();
        expired.read().await.unwrap();
        assert_eq!(daemon.asked().len(), 3);
    });
}

#[test]
fn a_failure_is_not_reused() {
    block_on(async {
        let daemon = FakeTailscaled::start(vec![Reply::answering(b"not json")]).await;
        let status = TailscaleStatus::asking(daemon.client());
        let remembered = Remembered::new(status);
        assert!(remembered.read().await.is_err());
        assert!(remembered.read().await.is_err());
        assert_eq!(daemon.asked().len(), 2);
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
