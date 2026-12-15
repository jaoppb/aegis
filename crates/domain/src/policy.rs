//! The per-stack policy declared in an optional `aegis.toml`.

use crate::backup::BackupPolicy;
use crate::grant::ServiceGrants;
use crate::pins::ImagePins;
use crate::updates::UpdatePolicy;
use crate::value::{
    Cidr, NodeLabel, Place, Port, RoutePath, ServiceName, TailnetTag, ValueError, collection,
};

/// Whether a route removes its path prefix before it proxies the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathHandling {
    /// The service sees the whole path, such as `/grafana/api`.
    Keep,
    /// The service sees the path without the route's prefix, such as `/api`.
    Strip,
}

/// The service and port a route proxies to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    service: ServiceName,
    port: Port,
}

/// One HTTPS path of a node, proxied to a service and port by Caddy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    path: RoutePath,
    target: Target,
    handling: PathHandling,
    place: Place,
}

impl Route {
    /// A route that sends the prefix `path` to `service` on `port`, keeping the prefix.
    #[must_use]
    pub const fn new(path: RoutePath, service: ServiceName, port: Port) -> Self {
        Self {
            path,
            target: Target { service, port },
            handling: PathHandling::Keep,
            place: Place::new(None),
        }
    }

    /// The same route written at `place`.
    #[must_use]
    pub fn in_place(self, place: Place) -> Self {
        Self { place, ..self }
    }

    /// Where the route is written, when known.
    #[must_use]
    pub const fn place(&self) -> Place {
        self.place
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
        &self.target.service
    }

    /// The port the service listens on.
    #[must_use]
    pub const fn port(&self) -> Port {
        self.target.port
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
    serves: Serves,
    tags: Option<TailnetTags>,
    place: Place,
}

/// What a node serves: HTTPS routes and joined services.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Serves {
    routes: Routes,
    join: ServiceNames,
    advertising: Advertising,
    attachment: Attachment,
}

/// How a node's sidecar runs tailscale.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TunnelMode {
    /// Kernel networking: the sidecar has the TUN device and `NET_ADMIN`, and the namespace has a
    /// `tailscale0` interface.
    #[default]
    Kernel,
    /// Userspace networking: no TUN device and no capability, and `tailscale serve` carries the
    /// tailnet traffic to the node's services.
    Userspace,
}

/// The firewall backend `tailscaled` uses in a kernel sidecar to forward what a node advertises.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FirewallMode {
    /// `tailscaled` detects the backend itself; nothing is rendered.
    #[default]
    Auto,
    /// `tailscaled` drives nftables over netlink, which needs no `nft` binary and no `iptables`
    /// kernel modules.
    Nftables,
    /// `tailscaled` drives `iptables`.
    Iptables,
}

/// Where a node's sidecar runs and how: the VPN service whose namespace it joins, if any, its
/// tunnel mode, its firewall backend and the certificate files it exports to services.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Attachment {
    via: Option<ServiceName>,
    mode: TunnelMode,
    firewall: FirewallMode,
    certs: CertExport,
}

/// The user and group, as `<uid>:<gid>`, that own the exported certificate files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertOwner(String);

impl CertOwner {
    /// Wrap `value`, which is a numeric user id and group id joined by `:`, such as `1000:1000`.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError::BadOwner`] when it is anything else.
    pub fn new(value: impl Into<String>) -> Result<Self, ValueError> {
        let value = value.into();
        let numeric =
            |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        let valid = value
            .split_once(':')
            .is_some_and(|(user, group)| numeric(user) && numeric(group));
        valid.then_some(Self(value)).ok_or(ValueError::BadOwner)
    }

    /// The owner as `<uid>:<gid>`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The ts.net certificate files a node exports to services: the services that mount them and the
/// owner of the files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CertExport {
    services: ServiceNames,
    owner: Option<CertOwner>,
}

impl CertExport {
    /// An export of the certificate files to `services`, owned by root.
    #[must_use]
    pub const fn to_services(services: ServiceNames) -> Self {
        Self {
            services,
            owner: None,
        }
    }

    /// The same export whose files belong to `owner`.
    #[must_use]
    pub fn owned_by(self, owner: CertOwner) -> Self {
        Self {
            owner: Some(owner),
            ..self
        }
    }

    /// The services that mount the files.
    #[must_use]
    pub const fn services(&self) -> &ServiceNames {
        &self.services
    }

    /// The owner of the files, `None` for root.
    #[must_use]
    pub const fn owner(&self) -> Option<&CertOwner> {
        self.owner.as_ref()
    }

    /// Whether nothing is exported.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.services.is_empty()
    }
}

collection!(
    /// Networks a node advertises as subnet routes.
    Cidrs,
    Cidr
);

/// Whether a node offers itself as an exit node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitNode {
    /// The node is not an exit node.
    Declined,
    /// The node advertises `0.0.0.0/0` and `::/0`.
    Offered,
}

/// What a node advertises to the tailnet: an exit node and subnet routes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Advertising {
    exit: ExitNode,
    networks: Cidrs,
}

impl TailnetNode {
    /// A node named `hostname` that serves nothing yet.
    #[must_use]
    pub fn new(hostname: NodeLabel) -> Self {
        Self {
            hostname,
            serves: Serves {
                routes: Routes::default(),
                join: ServiceNames::default(),
                advertising: Advertising {
                    exit: ExitNode::Declined,
                    networks: Cidrs::default(),
                },
                attachment: Attachment {
                    via: None,
                    mode: TunnelMode::Kernel,
                    firewall: FirewallMode::Auto,
                    certs: CertExport::default(),
                },
            },
            tags: None,
            place: Place::new(None),
        }
    }

    /// The same node written at `place`.
    #[must_use]
    pub fn in_place(self, place: Place) -> Self {
        Self { place, ..self }
    }

    /// Where the node's table is written, when known.
    #[must_use]
    pub const fn place(&self) -> Place {
        self.place
    }

    /// The same node with its own `tags`, which replace the stack's instead of adding to them.
    #[must_use]
    pub fn with_tags(self, tags: TailnetTags) -> Self {
        Self {
            tags: Some(tags),
            ..self
        }
    }

    /// The same node that serves `routes` over HTTPS.
    #[must_use]
    pub fn with_routes(self, routes: Routes) -> Self {
        let serves = Serves {
            routes,
            ..self.serves
        };
        Self { serves, ..self }
    }

    /// The same node that `services` join, to serve raw TCP and UDP.
    #[must_use]
    pub fn with_join(self, join: ServiceNames) -> Self {
        let serves = Serves {
            join,
            ..self.serves
        };
        Self { serves, ..self }
    }

    /// The same node whose sidecar joins the network namespace of the service `via`, so its
    /// traffic leaves through that VPN service.
    #[must_use]
    pub fn with_via(self, via: ServiceName) -> Self {
        let attachment = Attachment {
            via: Some(via),
            ..self.serves.attachment
        };
        let serves = Serves {
            attachment,
            ..self.serves
        };
        Self { serves, ..self }
    }

    /// The same node whose sidecar runs tailscale in `mode`.
    #[must_use]
    pub fn with_tunnel_mode(self, mode: TunnelMode) -> Self {
        let attachment = Attachment {
            mode,
            ..self.serves.attachment
        };
        let serves = Serves {
            attachment,
            ..self.serves
        };
        Self { serves, ..self }
    }

    /// The same node whose kernel sidecar forwards with the firewall backend `firewall`.
    #[must_use]
    pub fn with_firewall(self, firewall: FirewallMode) -> Self {
        let attachment = Attachment {
            firewall,
            ..self.serves.attachment
        };
        let serves = Serves {
            attachment,
            ..self.serves
        };
        Self { serves, ..self }
    }

    /// The firewall backend the node's kernel sidecar uses.
    #[must_use]
    pub const fn firewall(&self) -> FirewallMode {
        self.serves.attachment.firewall
    }

    /// The same node that exports its certificate files as `certs` says.
    #[must_use]
    pub fn with_certs(self, certs: CertExport) -> Self {
        let attachment = Attachment {
            certs,
            ..self.serves.attachment
        };
        let serves = Serves {
            attachment,
            ..self.serves
        };
        Self { serves, ..self }
    }

    /// The certificate files the node exports to services.
    #[must_use]
    pub const fn certs(&self) -> &CertExport {
        &self.serves.attachment.certs
    }

    /// How the node's sidecar runs tailscale.
    #[must_use]
    pub const fn tunnel_mode(&self) -> TunnelMode {
        self.serves.attachment.mode
    }

    /// The same node that offers itself as an exit node when `exit` is `Offered`.
    #[must_use]
    pub fn with_exit_node(self, exit: ExitNode) -> Self {
        let advertising = Advertising {
            exit,
            ..self.serves.advertising
        };
        let serves = Serves {
            advertising,
            ..self.serves
        };
        Self { serves, ..self }
    }

    /// The same node that advertises `networks` as subnet routes.
    #[must_use]
    pub fn with_advertised_routes(self, networks: Cidrs) -> Self {
        let advertising = Advertising {
            networks,
            ..self.serves.advertising
        };
        let serves = Serves {
            advertising,
            ..self.serves
        };
        Self { serves, ..self }
    }

    /// Whether the node offers itself as an exit node.
    #[must_use]
    pub const fn exit_node(&self) -> ExitNode {
        self.serves.advertising.exit
    }

    /// The subnet routes the node advertises.
    #[must_use]
    pub const fn advertised_routes(&self) -> &Cidrs {
        &self.serves.advertising.networks
    }

    /// Whether the node advertises an exit node or a subnet route, which needs IP forwarding.
    #[must_use]
    pub const fn advertises(&self) -> bool {
        matches!(self.serves.advertising.exit, ExitNode::Offered)
            || !self.serves.advertising.networks.is_empty()
    }

    /// The hostname of the node, a DNS label.
    #[must_use]
    pub const fn hostname(&self) -> &NodeLabel {
        &self.hostname
    }

    /// The HTTPS routes.
    #[must_use]
    pub const fn routes(&self) -> &Routes {
        &self.serves.routes
    }

    /// The services that join the node's network namespace.
    #[must_use]
    pub const fn join(&self) -> &ServiceNames {
        &self.serves.join
    }

    /// The service whose network namespace the node's sidecar joins, when the node's traffic
    /// leaves through a VPN service.
    #[must_use]
    pub const fn via(&self) -> Option<&ServiceName> {
        self.serves.attachment.via.as_ref()
    }

    /// The tags the node sets itself, `None` when it inherits the stack's.
    #[must_use]
    pub const fn own_tags(&self) -> Option<&TailnetTags> {
        self.tags.as_ref()
    }

    /// The tags the node carries: its own when it sets any, else `stack`'s.
    #[must_use]
    pub const fn effective_tags<'tags>(
        &'tags self,
        stack: &'tags TailnetTags,
    ) -> &'tags TailnetTags {
        match &self.tags {
            Some(own) => own,
            None => stack,
        }
    }

    /// Whether the node has no route, no service, no VPN service and advertises nothing.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.serves.routes.is_empty()
            && self.serves.join.is_empty()
            && self.serves.attachment.via.is_none()
            && !self.advertises()
    }
}

collection!(
    /// The tailnet nodes of a stack, in the order given; the policy loader sorts them by hostname.
    TailnetNodes,
    TailnetNode
);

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
    upkeep: Upkeep,
    tags: TailnetTags,
    state: StackState,
}

/// What keeps a running stack in shape: its image updates and its backups.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Upkeep {
    privileges: ServiceGrants,
    update: UpdatePolicy,
    backup: Option<BackupPolicy>,
    pins: Pins,
}

/// The sidecar images a stack runs and the ones its own `aegis.toml` pins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Pins {
    images: ImagePins,
    pinned: ImagePins,
}

impl StackPolicy {
    /// A policy with the default update policy.
    #[must_use]
    pub fn new(nodes: TailnetNodes, tags: TailnetTags, state: StackState) -> Self {
        Self {
            nodes,
            upkeep: Upkeep::default(),
            tags,
            state,
        }
    }

    /// The same policy that declares `privileges`, the devices and capabilities its services may
    /// have (`[privileges.<service>]`).
    #[must_use]
    pub fn with_privileges(self, privileges: ServiceGrants) -> Self {
        let upkeep = Upkeep {
            privileges,
            ..self.upkeep
        };
        Self { upkeep, ..self }
    }

    /// The devices and capabilities the stack declares for its services.
    #[must_use]
    pub const fn privileges(&self) -> &ServiceGrants {
        &self.upkeep.privileges
    }

    /// The same policy with `update` as its update policy.
    #[must_use]
    pub fn with_update(self, update: UpdatePolicy) -> Self {
        let upkeep = Upkeep {
            update,
            ..self.upkeep
        };
        Self { upkeep, ..self }
    }

    /// The same policy that backs up volumes as `backup` says.
    #[must_use]
    pub fn with_backup(self, backup: BackupPolicy) -> Self {
        let upkeep = Upkeep {
            backup: Some(backup),
            ..self.upkeep
        };
        Self { upkeep, ..self }
    }

    /// The same policy with the sidecar images `images` pins.
    #[must_use]
    pub fn with_images(self, images: ImagePins) -> Self {
        let upkeep = Upkeep {
            pins: Pins {
                pinned: images.clone(),
                images,
            },
            ..self.upkeep
        };
        Self { upkeep, ..self }
    }

    /// The same policy whose sidecar images take `fleet`'s for every image the stack leaves
    /// unpinned. The pins the stack's own `aegis.toml` holds stay as they are
    /// ([`StackPolicy::pinned`]).
    #[must_use]
    pub fn with_fleet_images(self, fleet: &ImagePins) -> Self {
        let pins = Pins {
            images: self.upkeep.pins.images.or_fallback(fleet),
            ..self.upkeep.pins
        };
        let upkeep = Upkeep {
            pins,
            ..self.upkeep
        };
        Self { upkeep, ..self }
    }

    /// The sidecar images the stack runs: its own pins, else the fleet's.
    #[must_use]
    pub const fn images(&self) -> &ImagePins {
        &self.upkeep.pins.images
    }

    /// The sidecar images the stack's own `aegis.toml` pins, with the rule that keeps them
    /// current.
    #[must_use]
    pub const fn pinned(&self) -> &ImagePins {
        &self.upkeep.pins.pinned
    }

    /// The scheduled backups of the stack's named volumes, when it declares any.
    #[must_use]
    pub const fn backup(&self) -> Option<&BackupPolicy> {
        self.upkeep.backup.as_ref()
    }

    /// The tailnet nodes the stack runs, each with its own hostname.
    #[must_use]
    pub const fn nodes(&self) -> &TailnetNodes {
        &self.nodes
    }

    /// How image updates are applied.
    #[must_use]
    pub const fn update(&self) -> &UpdatePolicy {
        &self.upkeep.update
    }

    /// The default ACL tags of the stack's nodes, which a node's own `tags` replace.
    #[must_use]
    pub const fn tags(&self) -> &TailnetTags {
        &self.tags
    }

    /// The ACL tags `node` carries: its own, else the stack's.
    #[must_use]
    pub const fn effective_tags<'tags>(
        &'tags self,
        node: &'tags TailnetNode,
    ) -> &'tags TailnetTags {
        node.effective_tags(&self.tags)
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
