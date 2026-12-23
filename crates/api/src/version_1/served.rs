//! The web pages the stacks of the target serve: one entry per route of a node, in the `served`
//! list of `GET /v1/fleet`.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// One HTTPS route of a tailnet node, and the address a browser opens it at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Served {
    #[serde(flatten)]
    place: ServedNode,
    #[serde(flatten)]
    route: ServedRoute,
}

/// The node a route is served on: shown flat in [`Served`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ServedNode {
    host: String,
    stack: String,
    node: String,
}

/// The route of a node: shown flat in [`Served`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ServedRoute {
    service: String,
    path: String,
    url: String,
}

impl ServedNode {
    /// The node with the hostname `node`, of the stack in the directory `stack` on `host`.
    #[must_use]
    pub fn new<Host: Into<String>, Stack: Into<String>, Node: Into<String>>(
        host: Host,
        stack: Stack,
        node: Node,
    ) -> Self {
        Self {
            host: host.into(),
            stack: stack.into(),
            node: node.into(),
        }
    }
}

impl ServedRoute {
    /// The prefix `path`, proxied to the compose `service`, opened at `url`.
    #[must_use]
    pub fn new<Service: Into<String>, Path: Into<String>, Url: Into<String>>(
        service: Service,
        path: Path,
        url: Url,
    ) -> Self {
        Self {
            service: service.into(),
            path: path.into(),
            url: url.into(),
        }
    }
}

impl Served {
    /// The `route` of the node at `place`.
    #[must_use]
    pub const fn new(place: ServedNode, route: ServedRoute) -> Self {
        Self { place, route }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::version_1::ControllerStatus;

    fn served() -> Served {
        let place = ServedNode::new("jao-server", "hosts/jao-server/monitoring", "monitoring");
        let url = "https://monitoring.example.ts.net/grafana";
        Served::new(place, ServedRoute::new("grafana", "/grafana", url))
    }

    #[test]
    fn a_served_route_has_six_flat_names_on_the_wire() {
        let status = ControllerStatus::new(None, Vec::new()).with_served(vec![served()]);
        let json = serde_json::to_string(&status).unwrap();
        let expected = concat!(
            r#""served":[{"host":"jao-server","stack":"hosts/jao-server/monitoring","#,
            r#""node":"monitoring","service":"grafana","path":"/grafana","#,
            r#""url":"https://monitoring.example.ts.net/grafana"}]"#
        );
        assert!(json.contains(expected), "{json}");
        assert_eq!(
            serde_json::from_str::<ControllerStatus>(&json).unwrap(),
            status
        );
    }

    #[test]
    fn a_status_without_served_routes_reads_as_having_none() {
        let json = r#"{"target":null,"invalid":null,"fetch_error":null,"hosts":[]}"#;
        let status: ControllerStatus = serde_json::from_str(json).unwrap();
        assert_eq!(status.served(), []);
    }
}
