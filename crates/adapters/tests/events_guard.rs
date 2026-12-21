//! `GET /v1/events` is an operator's route: a caller that is no operator is refused.

#[path = "names/mod.rs"]
pub mod names;

use std::future::{Future, ready};

use aegis_adapters::BaseUrl;
use aegis_adapters::api::{AgentAddress, Hub, Operated, Routes, serve_controller_for};
use aegis_api::version_1::{EventPage, Problem, ProblemKind};
use aegis_application::{PeerAddress, WhoIs, WhoIsError};
use aegis_domain::{HostName, Login, Logins, PeerIdentity};
use reqwest::StatusCode;
use tokio::net::TcpListener;

#[cfg(test)]
struct Person(&'static str);

#[cfg(test)]
impl WhoIs for Person {
    fn identify(
        &self,
        _peer: &PeerAddress,
    ) -> impl Future<Output = Result<PeerIdentity, WhoIsError>> + Send {
        ready(Ok(
            PeerIdentity::default().with_login(Login::new(self.0).unwrap())
        ))
    }
}

#[cfg(test)]
async fn events_as(login: &'static str) -> reqwest::Response {
    let address = AgentAddress::new(
        HostName::new("box").unwrap(),
        BaseUrl::new("http://127.0.0.1:9"),
    );
    let hub = Hub::new(&[address]).unwrap();
    let operators = Logins::parse_list("ada@example.com").unwrap();
    let callers = Operated::new(Person(login), operators, names::Loopback);
    let routes = Routes::default().operators(hub.event_routes());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/events", listener.local_addr().unwrap());
    tokio::spawn(serve_controller_for(listener, callers, routes));
    reqwest::Client::new().get(url).send().await.unwrap()
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn an_operator_reads_an_empty_history_as_one_last_page() {
    runtime().block_on(async {
        let answer = events_as("ada@example.com").await;
        assert_eq!(answer.status(), StatusCode::OK);
        let page: EventPage = answer.json().await.unwrap();
        assert_eq!((page.events(), page.next_cursor()), ([].as_slice(), None));
    });
}

#[test]
fn a_caller_that_is_not_an_operator_is_refused_with_not_admitted() {
    runtime().block_on(async {
        let answer = events_as("mallory@example.com").await;
        assert_eq!(answer.status(), StatusCode::FORBIDDEN);
        let problem: Problem = answer.json().await.unwrap();
        assert_eq!(problem.kind(), ProblemKind::NotAdmitted);
    });
}
