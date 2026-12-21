//! The own names of the controller: read from `tailscale status` and kept for a lifetime.

use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use aegis_adapters::{Remembered, TailscaleStatus};
use aegis_application::{
    Execute, Exit, OwnNameSource, OwnNames, OwnNamesError, Printed, ProcessOutput, ProcessRequest,
    Reason,
};

#[cfg(test)]
/// Answers every program with `stdout` and the exit `code`, counting the runs.
#[derive(Clone)]
struct Printing {
    stdout: &'static str,
    code: i32,
    runs: Arc<AtomicUsize>,
}

#[cfg(test)]
impl Printing {
    fn new(stdout: &'static str, code: i32) -> Self {
        Self {
            stdout,
            code,
            runs: Arc::default(),
        }
    }
}

#[cfg(test)]
impl Execute for Printing {
    fn execute(
        &self,
        _request: &ProcessRequest,
        _limit: Duration,
    ) -> impl Future<Output = Result<ProcessOutput, Reason>> + Send {
        self.runs.fetch_add(1, Ordering::SeqCst);
        let printed = (
            Printed::new(self.stdout.as_bytes().to_vec()),
            Printed::new(b"secret".to_vec()),
        );
        ready(Ok(ProcessOutput::new(
            Exit::code(self.code),
            printed.0,
            printed.1,
        )))
    }
}

const STATUS: &str = r#"{"Self":{"DNSName":"ctl.tail1.ts.net.","TailscaleIPs":["100.64.0.7"]},"Peer":{"x":{"DNSName":"other.ts.net."}}}"#;

#[cfg(test)]
async fn read_status(stdout: &'static str, code: i32) -> Result<OwnNames, OwnNamesError> {
    TailscaleStatus::with_runner("tailscale", Printing::new(stdout, code))
        .read()
        .await
}

#[test]
fn the_own_node_gives_its_name_its_short_name_and_its_addresses_but_no_peer() {
    block_on(async {
        let names = read_status(STATUS, 0).await.unwrap();
        assert!(names.accepts("ctl.tail1.ts.net") && names.accepts("ctl"));
        assert!(names.accepts("100.64.0.7"));
        assert!(!names.accepts("other.ts.net"));
    });
}

#[test]
fn a_node_without_a_dns_name_is_known_by_its_addresses() {
    block_on(async {
        let json = r#"{"Self":{"DNSName":"","TailscaleIPs":["100.64.0.7"]}}"#;
        let names = read_status(json, 0).await.unwrap();
        assert!(names.accepts("100.64.0.7"));
    });
}

#[test]
fn a_failed_or_unreadable_status_is_unavailable_without_its_text() {
    block_on(async {
        let failed = read_status(STATUS, 1).await.unwrap_err();
        let unreadable = read_status("not json", 0).await.unwrap_err();
        let empty = read_status("{}", 0).await.unwrap_err();
        assert!(!failed.to_string().contains("secret"));
        assert!(!unreadable.to_string().contains("secret"));
        assert!(!empty.to_string().contains("secret"));
    });
}

#[test]
fn a_reading_is_reused_within_its_lifetime_and_read_again_past_it() {
    block_on(async {
        let run = Printing::new(STATUS, 0);
        let status = TailscaleStatus::with_runner("tailscale", run.clone());
        let remembered = Remembered::new(status);
        remembered.read().await.unwrap();
        remembered.read().await.unwrap();
        assert_eq!(run.runs.load(Ordering::SeqCst), 1);
        let status = TailscaleStatus::with_runner("tailscale", run.clone());
        let expired = Remembered::lasting(status, Duration::ZERO);
        expired.read().await.unwrap();
        expired.read().await.unwrap();
        assert_eq!(run.runs.load(Ordering::SeqCst), 3);
    });
}

#[test]
fn a_failure_is_not_reused() {
    block_on(async {
        let run = Printing::new("not json", 0);
        let status = TailscaleStatus::with_runner("tailscale", run.clone());
        let remembered = Remembered::new(status);
        assert!(remembered.read().await.is_err());
        assert!(remembered.read().await.is_err());
        assert_eq!(run.runs.load(Ordering::SeqCst), 2);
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
