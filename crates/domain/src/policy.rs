//! The per-stack policy declared in an optional `aegis.toml`.

use crate::value::{NodeLabel, Port, RoutePath, ServiceName, TailnetTag, ValueError, collection};

/// Whether a route removes its path prefix before it proxies the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathHandling {
    /// The service sees the whole path, such as `/grafana/api`.
    Keep,
    /// The service sees the path without the route's prefix, such as `/api`.
    Strip,
}

/// One HTTPS path of a node, proxied to a service and port by Caddy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    path: RoutePath,
    service: ServiceName,
    port: Port,
    handling: PathHandling,
}

impl Route {
    /// A route that sends the prefix `path` to `service` on `port`, keeping the prefix.
    #[must_use]
    pub const fn new(path: RoutePath, service: ServiceName, port: Port) -> Self {
        Self {
            path,
            service,
            port,
            handling: PathHandling::Keep,
        }
    }

    /// The same route with `handling` for the prefix.
    #[must_use]
    pub fn with_handling(self, handling: PathHandling) -> Self {
        Self { handling, ..self }
    }

    /// The path prefix the route serves.
    #[must_use]
    pub const fn path(&self) -> &RoutePath {
        &self.path
    }

    /// The compose service the route proxies to.
    #[must_use]
    pub const fn service(&self) -> &ServiceName {
        &self.service
    }

    /// The port the service listens on.
    #[must_use]
    pub const fn port(&self) -> Port {
        self.port
    }

    /// Whether the prefix is removed before proxying.
    #[must_use]
    pub const fn handling(&self) -> PathHandling {
        self.handling
    }
}

collection!(
    /// The HTTPS routes of a node.
    Routes,
    Route
);

collection!(
    /// Compose services, by name.
    ServiceNames,
    ServiceName
);

/// One tailnet node of a stack: a hostname, the HTTPS routes Caddy serves on it and the services
/// that join its network namespace to serve raw TCP and UDP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailnetNode {
    hostname: NodeLabel,
    routes: Routes,
    services: ServiceNames,
}

impl TailnetNode {
    /// A node named `hostname` that serves nothing yet.
    #[must_use]
    pub fn new(hostname: NodeLabel) -> Self {
        Self {
            hostname,
            routes: Routes::default(),
            services: ServiceNames::default(),
        }
    }

    /// The same node that serves `routes` over HTTPS.
    #[must_use]
    pub fn with_routes(self, routes: Routes) -> Self {
        Self { routes, ..self }
    }

    /// The same node that `services` join, to serve raw TCP and UDP.
    #[must_use]
    pub fn with_services(self, services: ServiceNames) -> Self {
        Self { services, ..self }
    }

    /// The hostname of the node, a DNS label.
    #[must_use]
    pub const fn hostname(&self) -> &NodeLabel {
        &self.hostname
    }

    /// The HTTPS routes.
    #[must_use]
    pub const fn routes(&self) -> &Routes {
        &self.routes
    }

    /// The services that join the node's network namespace.
    #[must_use]
    pub const fn services(&self) -> &ServiceNames {
        &self.services
    }

    /// Whether the node has neither a route nor a service.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.routes.is_empty() && self.services.is_empty()
    }
}

collection!(
    /// The tailnet nodes of a stack, in the order given; the policy loader sorts them by hostname.
    TailnetNodes,
    TailnetNode
);

/// How image updates are applied. A placeholder until the update policy is designed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UpdatePolicy {
    /// Updates are never proposed.
    #[default]
    Manual,
}

/// The lifecycle state of a stack.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StackState {
    /// The stack runs.
    #[default]
    Active,
    /// A tombstone: stop the stack and delete its volumes and tailnet node.
    Purged,
}

collection!(
    /// The ACL tags for a tailnet node.
    TailnetTags,
    TailnetTag
);

/// Everything `aegis.toml` can say about a stack. A missing file means all defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StackPolicy {
    nodes: TailnetNodes,
    update: UpdatePolicy,
    tailnet_tags: TailnetTags,
    state: StackState,
}

impl StackPolicy {
    /// A policy with the default update policy.
    #[must_use]
    pub const fn new(nodes: TailnetNodes, tailnet_tags: TailnetTags, state: StackState) -> Self {
        Self {
            nodes,
            update: UpdatePolicy::Manual,
            tailnet_tags,
            state,
        }
    }

    /// The same policy with `update` as its update policy.
    #[must_use]
    pub fn with_update(self, update: UpdatePolicy) -> Self {
        Self { update, ..self }
    }

    /// The tailnet nodes the stack runs, each with its own hostname.
    #[must_use]
    pub const fn nodes(&self) -> &TailnetNodes {
        &self.nodes
    }

    /// How image updates are applied.
    #[must_use]
    pub const fn update(&self) -> UpdatePolicy {
        self.update
    }

    /// ACL tags for the tailnet node.
    #[must_use]
    pub const fn tailnet_tags(&self) -> &TailnetTags {
        &self.tailnet_tags
    }

    /// The lifecycle state.
    #[must_use]
    pub const fn state(&self) -> StackState {
        self.state
    }
}

impl TailnetTags {
    /// The tags of a comma-separated list such as `tag:a, tag:b`; blank items are skipped.
    ///
    /// # Errors
    ///
    /// Returns a [`ValueError`] when an item is not a valid tag.
    pub fn parse_list(list: &str) -> Result<Self, ValueError> {
        let names = list.split(',').map(str::trim);
        let present = names.filter(|name| !name.is_empty());
        let tags: Result<Vec<TailnetTag>, ValueError> = present.map(TailnetTag::new).collect();
        tags.map(Self::new)
    }

    /// The tags as a comma-separated list, the inverse of [`TailnetTags::parse_list`].
    #[must_use]
    pub fn join(&self) -> String {
        let names: Vec<&str> = self.iter().map(TailnetTag::as_str).collect();
        names.join(",")
    }
}
