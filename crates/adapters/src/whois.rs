//! The `tailscale whois --json` adapter of the [`WhoIs`] port.

use std::time::Duration;

use aegis_application::{
    Execute, PeerAddress, ProcessOutput, ProcessRequest, Program, Reason, Surroundings, WhoIs,
    WhoIsError,
};
use aegis_domain::{HostName, Login, PeerIdentity, TailnetTag, TailnetTags};
use serde::Deserialize;

use crate::tokio_runtime::TokioRunner;

/// How long the CLI may take before the lookup counts as failed.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

/// What `tailscale whois` prints when the address belongs to no node.
const NO_MATCH: &str = "no match";

/// Resolves peers by running the `tailscale` CLI, which asks the local daemon.
#[derive(Debug, Clone)]
pub struct TailscaleWhois<Run = TokioRunner> {
    program: String,
    runner: Run,
}

impl TailscaleWhois {
    /// The adapter that runs `tailscale` from the `PATH`.
    #[must_use]
    pub fn new() -> Self {
        Self::with_program("tailscale")
    }

    fn with_program<Name: Into<String>>(program: Name) -> Self {
        Self::with_runner(program, TokioRunner::default())
    }
}

impl<Run> TailscaleWhois<Run> {
    /// The adapter that runs the `program` executable with `runner`.
    #[must_use]
    pub fn with_runner<Name: Into<String>>(program: Name, runner: Run) -> Self {
        Self {
            program: program.into(),
            runner,
        }
    }
}

impl<Run: Execute> TailscaleWhois<Run> {
    async fn run(&self, peer: &PeerAddress) -> Result<ProcessOutput, WhoIsError> {
        let request = ProcessRequest::new(Program::new(&self.program), Surroundings::everything());
        let request = request
            .arguments(["whois", "--json"])
            .argument(peer.to_string());
        let finished = self.runner.execute(&request, LOOKUP_TIMEOUT).await;
        finished.map_err(WhoIsError::Unavailable)
    }
}

impl Default for TailscaleWhois {
    fn default() -> Self {
        Self::new()
    }
}

impl<Run: Execute> WhoIs for TailscaleWhois<Run> {
    async fn identify(&self, peer: &PeerAddress) -> Result<PeerIdentity, WhoIsError> {
        let output = self.run(peer).await?;
        interpret(&output)
    }
}

fn interpret(output: &ProcessOutput) -> Result<PeerIdentity, WhoIsError> {
    if output.exit().succeeded() {
        return parse_identity(output.stdout());
    }
    Err(failure_of(output.stderr()))
}

fn unavailable(cause: &impl std::fmt::Display) -> WhoIsError {
    WhoIsError::Unavailable(Reason::new(cause))
}

fn failure_of(stderr: &[u8]) -> WhoIsError {
    let text = String::from_utf8_lossy(stderr);
    if text.contains(NO_MATCH) {
        return WhoIsError::Unknown;
    }
    unavailable(&text.trim())
}

#[derive(Deserialize)]
struct Reply {
    #[serde(rename = "Node")]
    node: Option<Node>,
    #[serde(rename = "UserProfile")]
    user: Option<User>,
}

#[derive(Deserialize)]
struct User {
    #[serde(rename = "LoginName")]
    login: Option<String>,
}

#[derive(Deserialize)]
struct Node {
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "Tags")]
    tags: Option<Vec<String>>,
}

/// The first label of a `MagicDNS` name such as `jao-server.tail1234.ts.net.`, when it is a valid
/// host name.
fn node_name(name: Option<&str>) -> Option<HostName> {
    let label = name?.split('.').next()?;
    HostName::new(label).ok()
}

/// Read the identity out of the JSON `tailscale whois --json` printed. A node without tags (a
/// user-owned node) is an identity with no tags and the login of its owner; a tag that is not a
/// valid ACL tag can never match a required one, so it is dropped. A node that lists any tag at
/// all belongs to the tailnet, not to a person, so its login is ignored. The first label of the
/// node's name, when valid, is the name it has on the tailnet.
fn parse_identity(json: &[u8]) -> Result<PeerIdentity, WhoIsError> {
    let reply: Reply = serde_json::from_slice(json).map_err(|failure| unavailable(&failure))?;
    let node = reply
        .node
        .ok_or_else(|| unavailable(&"the reply has no node"))?;
    let name = node_name(node.name.as_deref());
    let tags = node.tags.unwrap_or_default();
    let owned_by_person = tags.is_empty();
    let valid = tags.into_iter().filter_map(|tag| TailnetTag::new(tag).ok());
    let identity = PeerIdentity::new(valid.collect::<TailnetTags>());
    let identity = match name {
        Some(host) => identity.with_node(host),
        None => identity,
    };
    let login = reply.user.and_then(|user| user.login);
    let owner = login.and_then(|name| Login::new(&name).ok());
    Ok(match owner {
        Some(owner) if owned_by_person => identity.with_login(owner),
        _ => identity,
    })
}

#[cfg(test)]
mod tests {
    use aegis_application::Exit;
    use aegis_application::process::Printed;

    use super::*;

    fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(future)
    }

    fn tag(name: &str) -> TailnetTag {
        TailnetTag::new(name).unwrap()
    }

    #[test]
    fn a_tagged_node_carries_its_tags() {
        let json = br#"{"Node":{"Name":"a.ts.net.","Tags":["tag:aegis-agent","tag:other"]},"UserProfile":{}}"#;
        let peer = parse_identity(json).unwrap();
        assert!(peer.has_tag(&tag("tag:aegis-agent")));
        assert!(peer.has_tag(&tag("tag:other")));
    }

    #[test]
    fn a_user_owned_node_has_no_tags() {
        let null_tags = parse_identity(br#"{"Node":{"Tags":null}}"#).unwrap();
        let no_tags = parse_identity(br#"{"Node":{}}"#).unwrap();
        assert_eq!(null_tags, PeerIdentity::default());
        assert_eq!(no_tags, PeerIdentity::default());
    }

    #[test]
    fn a_user_owned_node_carries_the_login_of_its_owner() {
        let json = br#"{"Node":{"Tags":null},"UserProfile":{"LoginName":"Ada@Example.com"}}"#;
        let peer = parse_identity(json).unwrap();
        let operators = aegis_domain::Logins::parse_list("ada@example.com").unwrap();
        assert!(peer.is_operator(&operators));
    }

    #[test]
    fn a_tagged_node_ignores_the_login_of_its_profile() {
        let json = br#"{"Node":{"Tags":["tag:aegis-agent"]},"UserProfile":{"LoginName":"ada@example.com"}}"#;
        let peer = parse_identity(json).unwrap();
        let operators = aegis_domain::Logins::parse_list("ada@example.com").unwrap();
        assert!(!peer.is_operator(&operators));
        assert!(peer.has_tag(&tag("tag:aegis-agent")));
    }

    #[test]
    fn a_node_whose_only_tags_are_invalid_is_still_not_a_person() {
        let json = br#"{"Node":{"Tags":["bogus"]},"UserProfile":{"LoginName":"ada@example.com"}}"#;
        let peer = parse_identity(json).unwrap();
        let operators = aegis_domain::Logins::parse_list("ada@example.com").unwrap();
        assert!(!peer.is_operator(&operators));
    }

    #[test]
    fn invalid_tags_are_dropped() {
        let peer = parse_identity(br#"{"Node":{"Tags":["aegis-agent"]}}"#).unwrap();
        assert_eq!(peer, PeerIdentity::default());
    }

    #[test]
    fn a_reply_without_a_node_is_a_failed_lookup() {
        assert!(matches!(
            parse_identity(b"{}"),
            Err(WhoIsError::Unavailable(_))
        ));
        assert!(matches!(
            parse_identity(b"not json"),
            Err(WhoIsError::Unavailable(_))
        ));
    }

    fn finished(code: i32, stdout: &[u8], stderr: &[u8]) -> ProcessOutput {
        ProcessOutput::new(
            Exit::code(code),
            Printed::new(stdout.to_vec()),
            Printed::new(stderr.to_vec()),
        )
    }

    #[test]
    fn a_successful_exit_is_read_as_an_identity() {
        let output = finished(0, br#"{"Node":{"Tags":["tag:aegis-agent"]}}"#, b"");
        assert!(interpret(&output).unwrap().has_tag(&tag("tag:aegis-agent")));
    }

    #[test]
    fn a_failed_exit_ignores_stdout() {
        let tagged = br#"{"Node":{"Tags":["tag:aegis-agent"]}}"#;
        let unknown = finished(1, tagged, b"no match for 1.2.3.4");
        let broken = finished(1, tagged, b"daemon down");
        assert_eq!(interpret(&unknown), Err(WhoIsError::Unknown));
        assert!(matches!(
            interpret(&broken),
            Err(WhoIsError::Unavailable(_))
        ));
    }

    #[test]
    fn no_match_means_an_unknown_peer() {
        assert_eq!(failure_of(b"no match for 1.2.3.4\n"), WhoIsError::Unknown);
        assert!(matches!(
            failure_of(b"daemon down"),
            WhoIsError::Unavailable(_)
        ));
    }

    #[test]
    fn a_missing_program_is_a_failed_lookup() {
        let whois = TailscaleWhois::with_program("/nonexistent/aegis-tailscale");
        let peer = PeerAddress::new("100.64.0.1:1");
        let result = block_on(whois.identify(&peer));
        assert!(matches!(result, Err(WhoIsError::Unavailable(_))));
    }

    #[test]
    fn the_first_label_of_the_node_name_is_its_name_on_the_tailnet() {
        let json = br#"{"Node":{"Name":"jao-server.tail1.ts.net.","Tags":["tag:aegis-agent"]}}"#;
        let peer = parse_identity(json).unwrap();
        assert_eq!(peer.node().unwrap().as_str(), "jao-server");
    }

    #[test]
    fn a_node_without_a_valid_name_has_none() {
        let json = br#"{"Node":{"Name":"..ts.net.","Tags":["tag:aegis-agent"]}}"#;
        assert!(parse_identity(json).unwrap().node().is_none());
        let json = br#"{"Node":{"Tags":["tag:aegis-agent"]}}"#;
        assert!(parse_identity(json).unwrap().node().is_none());
    }
}
