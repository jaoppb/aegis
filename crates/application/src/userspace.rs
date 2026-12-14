//! What a userspace tailnet node adds to its sidecar: `tailscale serve` terminates TLS in front of
//! the node's routes, because the sidecar has no `tailscale0` for Caddy to bind on.

use aegis_domain::{NodeLabel, PathHandling, Route, Routes};

/// Where the serve configuration is mounted in the sidecar, which `TS_SERVE_CONFIG` names.
pub const SERVE_TARGET: &str = "/config/serve.json";

/// The port Caddy listens on, on the sidecar's loopback, behind `tailscale serve`.
const LOOPBACK_PORT: u16 = 8080;

/// The name of the compose config that holds the serve configuration of `node`.
#[must_use]
pub fn serve_config_name(node: &NodeLabel) -> String {
    format!("aegis-serve-{node}")
}

/// What `tailscale serve` hands the routes of a userspace node to.
#[derive(Debug, Clone, Copy)]
pub enum Front<'routes> {
    /// The node has no route.
    Nothing,
    /// The node's one route is the plain `/`, so serve proxies straight to its service.
    Direct(&'routes Route),
    /// Caddy listens on the loopback and routes by path.
    Caddy,
}

impl<'routes> Front<'routes> {
    /// What fronts `routes`.
    #[must_use]
    pub fn fronting(routes: &'routes Routes) -> Self {
        let all: Vec<&Route> = routes.iter().collect();
        match all.as_slice() {
            [] => Self::Nothing,
            [only] if is_plain_root(only) => Self::Direct(only),
            _ => Self::Caddy,
        }
    }

    /// Whether the node runs a Caddy.
    #[must_use]
    pub const fn runs_caddy(self) -> bool {
        matches!(self, Self::Caddy)
    }

    /// The serve configuration: HTTPS on 443 with the certificate of the node's `ts.net` name,
    /// proxied to the target. `None` when the node has no route.
    #[must_use]
    pub fn serve_config(self) -> Option<String> {
        let target = match self {
            Self::Nothing => return None,
            Self::Direct(route) => format!("http://{}:{}", route.service(), route.port()),
            Self::Caddy => format!("http://127.0.0.1:{LOOPBACK_PORT}"),
        };
        Some(format!(
            "{{\n  \"TCP\": {{ \"443\": {{ \"HTTPS\": true }} }},\n  \"Web\": {{\n    \"${{TS_CERT_DOMAIN}}:443\": {{\n      \"Handlers\": {{ \"/\": {{ \"Proxy\": \"{target}\" }} }}\n    }}\n  }}\n}}\n"
        ))
    }
}

fn is_plain_root(route: &Route) -> bool {
    route.path().as_str() == "/" && route.handling() == PathHandling::Keep
}

/// The Caddyfile of a userspace node: plain HTTP on the loopback, with no certificate to fetch,
/// because `tailscale serve` terminated TLS.
#[must_use]
pub fn caddy_site() -> String {
    format!("http://127.0.0.1:{LOOPBACK_PORT}")
}

/// The global options of that Caddyfile.
pub const CADDY_OPTIONS: &str = "{\n  auto_https off\n  admin off\n}\n";
