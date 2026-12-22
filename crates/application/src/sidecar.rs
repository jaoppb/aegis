//! The tailscale sidecar and Caddy that Aegis adds for each tailnet node of a stack.
//!
//! The rendering is pure text with no secret in it: the auth key travels in an environment
//! variable.

use std::fmt;

use aegis_domain::{
    Cidr, ExitNode, FirewallMode, ImagePins, ImageRef, NodeLabel, PathHandling, Route, RoutePath,
    Routes, ServiceName, StackPolicy, TailnetName, TailnetNode, TailnetNodes, TailnetTags,
    TunnelMode, ValueError, VolumeName,
};

use crate::certs;
use crate::drift::{Declarations, Declared};
use crate::userspace::{self, Front};

/// The name of the environment variable that carries a minted auth key to Compose. The key of a
/// stack's node travels in [`key_variable_of`] that node.
pub const KEY_VARIABLE: &str = "AEGIS_TS_AUTHKEY";

/// The image of the tailscale sidecar that Aegis ships with: the default when nothing pins another
/// ([`SidecarImages`]). The agent also runs the sidecar's image to look into the state volume.
pub const TAILSCALE_IMAGE: &str = "tailscale/tailscale:v1.104.7";

/// The image of the reverse proxy that Aegis ships with.
pub(crate) const CADDY_IMAGE: &str = "caddy:2.11.9";

/// Every third-party image Aegis pins by tag, so an audit can check that each one still resolves
/// on its registry.
pub const PINNED_IMAGES: [&str; 2] = [TAILSCALE_IMAGE, CADDY_IMAGE];

/// The images the sidecars of a stack run: the ones its `aegis.toml` or the fleet file pins, and
/// for each one that nothing pins, the image Aegis ships with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SidecarImages(ImagePins);

impl SidecarImages {
    /// The images `pins` names, with the built-in image for each one it leaves unpinned.
    #[must_use]
    pub const fn from_pins(pins: ImagePins) -> Self {
        Self(pins)
    }

    /// The image of the tailscale sidecar.
    #[must_use]
    pub fn tailscale(&self) -> &str {
        self.0.tailscale().map_or(TAILSCALE_IMAGE, ImageRef::as_str)
    }

    /// The image of the reverse proxy.
    #[must_use]
    pub fn caddy(&self) -> &str {
        self.0.caddy().map_or(CADDY_IMAGE, ImageRef::as_str)
    }
}

/// The compose service that runs tailscale.
pub const TAILSCALE_SERVICE: &str = "tailscale";

/// The compose service that keeps the exported certificate files renewed.
pub const CERTS_SERVICE: &str = "certs";

/// The compose name of the volume that holds the exported certificate files. Compose prefixes it
/// with the project name.
pub const CERTS_VOLUME: &str = "tailscale-certs";

/// The compose service that runs the reverse proxy.
pub const CADDY_SERVICE: &str = "caddy";

/// The compose name of the volume that keeps the node identity. Compose prefixes it with the
/// project name.
pub const STATE_VOLUME: &str = "tailscale-state";

/// Where the node identity lives inside the state volume.
pub const STATE_FILE: &str = "tailscaled.state";

/// The directory of the state volume inside the sidecar.
pub const STATE_DIRECTORY: &str = "/var/lib/tailscale";

/// The environment variable that carries the auth key minted for `node`, such as
/// `AEGIS_TS_AUTHKEY_SHAREFILE`: a stack's nodes each have a key of their own.
#[must_use]
pub fn key_variable_of(node: &NodeLabel) -> String {
    let suffix = node.as_str().replace('-', "_").to_ascii_uppercase();
    format!("{KEY_VARIABLE}_{suffix}")
}

/// The compose service that runs tailscale for `node`.
#[must_use]
pub fn tailscale_service_of(node: &NodeLabel) -> String {
    format!("{TAILSCALE_SERVICE}-{node}")
}

/// The compose service that runs Caddy for `node`.
#[must_use]
pub fn caddy_service_of(node: &NodeLabel) -> String {
    format!("{CADDY_SERVICE}-{node}")
}

/// The compose service that renews the certificate files `node` exports.
#[must_use]
pub fn certs_service_of(node: &NodeLabel) -> String {
    format!("{CERTS_SERVICE}-{node}")
}

/// The compose name of the volume that holds the certificate files `node` exports.
#[must_use]
pub fn certs_volume_name(node: &NodeLabel) -> String {
    format!("{CERTS_VOLUME}-{node}")
}

/// The compose name of the volume that keeps the identity of `node`.
#[must_use]
pub fn state_volume_name(node: &NodeLabel) -> String {
    format!("{STATE_VOLUME}-{node}")
}

/// The compose name of the volume that shares the tailscale socket of `node` with its Caddy.
#[must_use]
pub fn socket_volume_name(node: &NodeLabel) -> String {
    format!("{SOCKET_VOLUME}-{node}")
}

/// Whether `name` is a compose service Aegis injects for one of `nodes`.
#[must_use]
pub fn is_sidecar_service(name: &str, nodes: &TailnetNodes) -> bool {
    let mut hostnames = nodes.iter().map(TailnetNode::hostname);
    hostnames.any(|node| {
        name == tailscale_service_of(node)
            || name == caddy_service_of(node)
            || name == certs_service_of(node)
    })
}

/// Whether `name` is a compose volume Aegis injects for one of `nodes`.
#[must_use]
pub fn is_sidecar_volume(name: &str, nodes: &TailnetNodes) -> bool {
    let mut hostnames = nodes.iter().map(TailnetNode::hostname);
    hostnames.any(|node| {
        name == state_volume_name(node)
            || name == socket_volume_name(node)
            || name == certs_volume_name(node)
    })
}

/// The compose volume that keeps the identity of the tailnet node `node`.
///
/// # Errors
///
/// Returns a [`ValueError`] when the name is not a valid volume name, which a node label never
/// makes it.
pub fn state_volume_of(node: &NodeLabel) -> Result<VolumeName, ValueError> {
    VolumeName::new(state_volume_name(node))
}

/// What a stack's `aegis.toml` asks of the tailnet: its nodes and their ACL tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exposure {
    nodes: TailnetNodes,
    tags: TailnetTags,
    images: SidecarImages,
}

impl Exposure {
    /// The `nodes` a stack runs, tagged `tags` unless a node sets its own, with the sidecar
    /// images Aegis ships with.
    #[must_use]
    pub fn new(nodes: TailnetNodes, tags: TailnetTags) -> Self {
        Self {
            nodes,
            tags,
            images: SidecarImages::default(),
        }
    }

    /// The same exposure whose sidecars run `images`.
    #[must_use]
    pub fn with_images(self, images: SidecarImages) -> Self {
        Self { images, ..self }
    }

    /// The exposure `policy` asks for, if it declares a node.
    #[must_use]
    pub fn for_policy(policy: &StackPolicy) -> Option<Self> {
        let nodes = policy.nodes();
        let images = SidecarImages::from_pins(policy.images().clone());
        let asked = Self::new(nodes.clone(), policy.tags().clone()).with_images(images);
        (!nodes.is_empty()).then_some(asked)
    }

    /// The nodes, each with its own hostname, key and sidecar.
    #[must_use]
    pub const fn nodes(&self) -> &TailnetNodes {
        &self.nodes
    }

    /// Each node with the tags it carries, in the order of the policy (sorted by hostname).
    #[must_use]
    pub fn each(&self) -> Vec<TaggedNode> {
        let nodes = self.nodes.iter();
        nodes.map(|node| self.tagged(node)).collect()
    }

    fn tagged(&self, node: &TailnetNode) -> TaggedNode {
        let tags = node.effective_tags(&self.tags);
        TaggedNode::new(node.clone(), tags.clone()).with_images(self.images.clone())
    }

    /// The default ACL tags, which a node that sets its own `tags` does not carry.
    #[must_use]
    pub const fn tags(&self) -> &TailnetTags {
        &self.tags
    }
}

/// One tailnet node and the ACL tags it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedNode {
    node: TailnetNode,
    tags: TailnetTags,
    images: SidecarImages,
}

impl TaggedNode {
    /// The `node`, tagged `tags`, with the sidecar images Aegis ships with.
    #[must_use]
    pub fn new(node: TailnetNode, tags: TailnetTags) -> Self {
        Self {
            node,
            tags,
            images: SidecarImages::default(),
        }
    }

    /// The same node whose sidecars run `images`.
    #[must_use]
    pub fn with_images(self, images: SidecarImages) -> Self {
        Self { images, ..self }
    }

    /// The images of the node's sidecars.
    #[must_use]
    pub const fn images(&self) -> &SidecarImages {
        &self.images
    }

    /// The node.
    #[must_use]
    pub const fn node(&self) -> &TailnetNode {
        &self.node
    }

    /// The tags of the node.
    #[must_use]
    pub const fn tags(&self) -> &TailnetTags {
        &self.tags
    }
}

/// Whether the sidecar needs an auth key to join the tailnet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyUse {
    /// The node has never joined: the sidecar reads a freshly minted key from the node's
    /// [`key_variable_of`].
    Fresh,
    /// The node keeps its identity in the state volume, so no key is given.
    Reused,
}

/// The compose override text.
#[derive(Clone, PartialEq, Eq)]
pub struct OverrideYaml(String);

impl OverrideYaml {
    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for OverrideYaml {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OverrideYaml(..)")
    }
}

/// The Caddyfile text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caddyfile(String);

impl Caddyfile {
    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What Aegis adds to a stack for one tailnet node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedSidecar {
    compose: OverrideYaml,
    caddyfile: Option<Caddyfile>,
    added: Declarations,
}

impl RenderedSidecar {
    /// The compose override. When the node has routes it holds the Caddyfile as an inline compose
    /// `config`.
    #[must_use]
    pub const fn compose(&self) -> &OverrideYaml {
        &self.compose
    }

    /// The Caddyfile, as it appears inside the override; a node with no routes runs no Caddy and
    /// has none.
    #[must_use]
    pub const fn caddyfile(&self) -> Option<&Caddyfile> {
        self.caddyfile.as_ref()
    }

    /// The services the override adds to the stack's own, each with the image it runs.
    #[must_use]
    pub const fn added(&self) -> &Declarations {
        &self.added
    }
}

/// One service the override adds: what it declares and the YAML that writes it.
struct Added {
    declared: Option<Declared>,
    yaml: OverrideYaml,
}

impl Added {
    /// The service `name`, running `image`, written as `yaml`.
    fn new(name: String, image: &str, yaml: String) -> Self {
        let image = ImageRef::new(image).ok();
        let declared = ServiceName::new(name).ok();
        Self {
            declared: declared.map(|service| Declared::new(service, image)),
            yaml: OverrideYaml(yaml),
        }
    }
}

fn yaml_of(added: &[Added]) -> String {
    added.iter().map(|each| each.yaml.as_str()).collect()
}

fn declared_by(added: &[Added]) -> Declarations {
    let each = added.iter().filter_map(|each| each.declared.clone());
    Declarations::new(each.collect())
}

/// Everything needed to render the sidecar of one tailnet node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarSpec {
    node: TailnetNode,
    tailnet: TailnetName,
    images: SidecarImages,
}

impl SidecarSpec {
    /// The sidecar that serves `node` as a node of `tailnet`, with the images Aegis ships with.
    #[must_use]
    pub fn new(node: &TailnetNode, tailnet: TailnetName) -> Self {
        Self {
            node: node.clone(),
            tailnet,
            images: SidecarImages::default(),
        }
    }

    /// The same sidecar, running `images`.
    #[must_use]
    pub fn with_images(self, images: SidecarImages) -> Self {
        Self { images, ..self }
    }

    /// The address the node is served at, such as `vaultwarden.taildfab0.ts.net`.
    #[must_use]
    pub fn address(&self) -> String {
        format!("{}.{}", self.node.hostname(), self.tailnet)
    }

    /// The Caddyfile: terminate TLS for the node's address and proxy each route. A node with no
    /// route has none.
    #[must_use]
    pub fn caddyfile(&self) -> Option<Caddyfile> {
        match self.node.tunnel_mode() {
            TunnelMode::Kernel => caddyfile_of(&self.address(), "", self.node.routes()),
            TunnelMode::Userspace => self.userspace_caddyfile(),
        }
    }

    fn userspace_caddyfile(&self) -> Option<Caddyfile> {
        let front = Front::fronting(self.node.routes());
        let site = userspace::caddy_site();
        let wanted = front.runs_caddy();
        let written = caddyfile_of(&site, userspace::CADDY_OPTIONS, self.node.routes());
        written.filter(|_| wanted)
    }

    /// The serve configuration of a userspace node with routes.
    fn serve_config(&self) -> Option<String> {
        let userspace = self.node.tunnel_mode() == TunnelMode::Userspace;
        let front = Front::fronting(self.node.routes());
        front.serve_config().filter(|_| userspace)
    }

    /// Whether the node's Caddy reads the tailscale socket: a kernel node's does, to fetch the
    /// certificate, while a userspace node's sits behind `tailscale serve`.
    fn caddy_socket(&self, caddyfile: Option<&Caddyfile>) -> Socket {
        let kernel = self.node.tunnel_mode() == TunnelMode::Kernel;
        match caddyfile {
            Some(_) if kernel => Socket::Shared,
            _ => Socket::Absent,
        }
    }

    /// Whether the sidecar shares its socket: with Caddy, and with the certs service of a node
    /// that exports its certificate.
    fn socket(&self, caddyfile: Option<&Caddyfile>) -> Socket {
        match self.caddy_socket(caddyfile) {
            Socket::Shared => Socket::Shared,
            Socket::Absent if self.exports_certs() => Socket::Shared,
            Socket::Absent => Socket::Absent,
        }
    }

    const fn exports_certs(&self) -> bool {
        !self.node.certs().is_empty()
    }

    /// The override and Caddyfile for a node that `key` says whether to enrol. A deployment that
    /// shows the override to a person (`aegis diff`) calls this too.
    #[must_use]
    pub fn render(&self, key: KeyUse) -> RenderedSidecar {
        let caddyfile = self.caddyfile();
        let added = self.added_services(key, caddyfile.as_ref());
        let text = format!(
            "services:\n{}{}{}",
            yaml_of(&added),
            self.joined_services(),
            self.tail(caddyfile.as_ref()),
        );
        RenderedSidecar {
            compose: OverrideYaml(text),
            caddyfile,
            added: declared_by(&added),
        }
    }

    /// The services the override adds, in the order it writes them.
    fn added_services(&self, key: KeyUse, caddyfile: Option<&Caddyfile>) -> Vec<Added> {
        let mut added = vec![self.tailscale_block(key, self.socket(caddyfile))];
        added.extend(self.caddy_block(caddyfile));
        added.extend(self.certs_block());
        added
    }

    fn caddy_block(&self, caddyfile: Option<&Caddyfile>) -> Option<Added> {
        let node = self.node.hostname();
        let image = self.images.caddy();
        let yaml = caddy_service(node, image, self.caddy_socket(caddyfile));
        caddyfile.map(|_| Added::new(caddy_service_of(node), image, yaml))
    }

    /// The certs service of a node that exports its certificate.
    fn certs_block(&self) -> Option<Added> {
        self.exports_certs().then(|| self.renewal_block())
    }

    fn renewal_block(&self) -> Added {
        let node = self.node.hostname();
        let renewal = certs::Renewal::new(node, &self.images, self.node.certs());
        let yaml = renewal.service(&self.address());
        Added::new(certs_service_of(node), self.images.tailscale(), yaml)
    }

    /// The services that join the node's network namespace, and the ones that only read the
    /// certificate files.
    fn joined_services(&self) -> String {
        let node = self.node.hostname();
        let sidecar = tailscale_service_of(node);
        let joined = self.node.join().iter();
        let readers = self.node.certs().services().iter();
        let joined: String = joined
            .map(|service| joined_service(service, &sidecar, self.reads(service)))
            .collect();
        let others =
            readers.filter(|service| !self.node.join().iter().any(|each| each == *service));
        let others: String = others.map(|service| certs::reader(node, service)).collect();
        joined + &others
    }

    /// Whether `service` reads the certificate files.
    fn reads(&self, service: &ServiceName) -> Option<&NodeLabel> {
        let mut readers = self.node.certs().services().iter();
        readers
            .any(|each| each == service)
            .then(|| self.node.hostname())
    }

    /// The top-level `volumes` and, for a node with routes, `configs`.
    fn tail(&self, caddyfile: Option<&Caddyfile>) -> String {
        let node = self.node.hostname();
        let state = state_volume_name(node);
        let shared = matches!(self.socket(caddyfile), Socket::Shared);
        let socket = shared.then(|| socket_volume_name(node));
        let socket = socket.map_or_else(String::new, |name| format!("  {name}:\n"));
        let configs = configs(node, caddyfile, self.serve_config().as_deref());
        let certs = self.exports_certs().then(|| certs_volume_name(node));
        let certs = certs.map_or_else(String::new, |name| format!("  {name}:\n"));
        format!("volumes:\n  {state}:\n{socket}{certs}{configs}")
    }

    /// The lines that place the sidecar: its own hostname, or the namespace of the VPN service
    /// its node's traffic leaves through (Compose refuses a `hostname` behind `network_mode`).
    fn namespace(&self, service: &str) -> String {
        let joined =
            |via: &ServiceName| format!("    network_mode: service:{via}\n{}", vpn_dependency(via));
        let own = || format!("    hostname: {service}\n");
        self.node.via().map_or_else(own, joined)
    }

    /// The privileges of the sidecar, indented for a service, with no trailing newline: the TUN
    /// device, `NET_ADMIN` and the forwarding `sysctls` of a kernel node; the mounted serve
    /// configuration of a userspace node, which has no privilege at all.
    fn privileges(&self) -> String {
        match self.node.tunnel_mode() {
            TunnelMode::Kernel => sidecar_privileges() + &forwarding_sysctls(&self.node),
            TunnelMode::Userspace => self.serve_mount(),
        }
    }

    fn extra_environment(&self, socket: Socket) -> String {
        let advertising = advertising_environment(&self.node);
        let firewall = firewall_environment(&self.node);
        advertising + &firewall + &socket.environment() + &self.serve_environment()
    }

    fn serve_environment(&self) -> String {
        let target = userspace::SERVE_TARGET;
        let line = format!("      TS_SERVE_CONFIG: {target}\n");
        self.serve_config().map_or_else(String::new, |_| line)
    }

    fn serve_mount(&self) -> String {
        let name = userspace::serve_config_name(self.node.hostname());
        let target = userspace::SERVE_TARGET;
        let lines = format!("    configs:\n      - source: {name}\n        target: {target}");
        self.serve_config().map_or_default(|_| lines)
    }

    fn tailscale_block(&self, key: KeyUse, socket: Socket) -> Added {
        let node = self.node.hostname();
        let yaml = self.tailscale_service(key, socket);
        Added::new(tailscale_service_of(node), self.images.tailscale(), yaml)
    }

    fn tailscale_service(&self, key: KeyUse, socket: Socket) -> String {
        let node = self.node.hostname();
        let service = tailscale_service_of(node);
        let state = state_volume_name(node);
        let tailscale_image = self.images.tailscale();
        let userspace = self.node.tunnel_mode() == TunnelMode::Userspace;
        let extra = self.extra_environment(socket);
        let key_line = key_environment(node, key);
        format!(
            "  {service}:
    image: {tailscale_image}
{}    restart: unless-stopped
    environment:
      TS_HOSTNAME: {node}
      TS_STATE_DIR: {STATE_DIRECTORY}
      TS_USERSPACE: \"{userspace}\"
{extra}{key_line}    volumes:
      - {state}:{STATE_DIRECTORY}
{}{}
",
            self.namespace(&service),
            socket.volume(node),
            self.privileges(),
        )
    }
}

fn caddyfile_of(address: &str, options: &str, routes: &Routes) -> Option<Caddyfile> {
    if routes.is_empty() {
        return None;
    }
    let mut ordered: Vec<&Route> = routes.iter().collect();
    ordered.sort_by_key(|route| std::cmp::Reverse(route.path().as_str().len()));
    let blocks: String = ordered
        .iter()
        .enumerate()
        .map(|(position, route)| route_block(position, route))
        .collect();
    let fallback = fallback_block(&ordered);
    let bind = bind_line(address);
    Some(Caddyfile(format!(
        "{options}{address} {{\n{bind}{blocks}{fallback}}}\n"
    )))
}

/// The `bind` of a site on the loopback, which a userspace node's Caddy needs so that only
/// `tailscale serve` reaches it; a kernel node's site has none.
fn bind_line(address: &str) -> &'static str {
    if address.starts_with("http://") {
        return "  bind 127.0.0.1\n";
    }
    ""
}

/// The `depends_on` of a sidecar on the VPN service whose namespace it joins, restarting with it.
fn vpn_dependency(via: &ServiceName) -> String {
    format!(
        "    depends_on:
      {via}:
        condition: service_started
        restart: true
"
    )
}

/// A service that joins the network namespace of the sidecar `sidecar`. `restart: true` makes
/// Compose restart it when Compose restarts the sidecar; a sidecar restarted outside Compose is
/// the [`Rejoin`](crate::Rejoin) port's business.
fn joined_service(service: &ServiceName, sidecar: &str, certs: Option<&NodeLabel>) -> String {
    let mount = certs.map_or_else(String::new, certs::mount);
    let ready = certs.map_or_else(String::new, certs::dependency);
    format!(
        "  {service}:
    network_mode: service:{sidecar}
    depends_on:
      {sidecar}:
        condition: service_started
        restart: true
{ready}{mount}"
    )
}

/// One `handle` of the Caddyfile: the requests under the route's path go to its service. The
/// root path is the fallback and gets no block of its own.
fn route_block(position: usize, route: &Route) -> String {
    let path = route.path();
    if is_root(path) {
        return String::new();
    }
    let strip = match route.handling() {
        PathHandling::Keep => String::new(),
        PathHandling::Strip => format!("    uri strip_prefix {path}\n"),
    };
    format!(
        "  @route{position} path {path} {path}/*
  handle @route{position} {{
{strip}    reverse_proxy {}:{}
  }}
",
        route.service(),
        route.port()
    )
}

fn is_root(path: &RoutePath) -> bool {
    path.as_str() == "/"
}

/// The `handle` that catches every path no route took: the route for `/`, or a 404.
fn fallback_block(routes: &[&Route]) -> String {
    let root = routes.iter().find(|route| is_root(route.path()));
    let proxy = |route: &&Route| {
        format!(
            "  handle {{\n    reverse_proxy {}:{}\n  }}\n",
            route.service(),
            route.port()
        )
    };
    root.map_or_else(|| "  handle {\n    respond 404\n  }\n".to_owned(), proxy)
}

/// The directory of the tailscale socket, shared with Caddy.
const SOCKET_DIRECTORY: &str = "/var/run/tailscale";

/// The compose name of the volume that holds the tailscale socket, shared with Caddy. A node's
/// volume is [`socket_volume_name`].
pub const SOCKET_VOLUME: &str = "tailscale-socket";

/// Whether the sidecar shares its socket with Caddy.
#[derive(Debug, Clone, Copy)]
enum Socket {
    /// Caddy reads the socket from a shared volume.
    Shared,
    /// Nothing else reads it.
    Absent,
}

impl Socket {
    fn environment(self) -> String {
        match self {
            Self::Shared => format!("      TS_SOCKET: {SOCKET_DIRECTORY}/tailscaled.sock\n"),
            Self::Absent => String::new(),
        }
    }

    fn volume(self, node: &NodeLabel) -> String {
        match self {
            Self::Shared => format!("      - {}:{SOCKET_DIRECTORY}\n", socket_volume_name(node)),
            Self::Absent => String::new(),
        }
    }
}

/// The `TS_AUTHKEY` line of a sidecar that joins with a fresh key; empty when it reuses its state.
fn key_environment(node: &NodeLabel, key: KeyUse) -> String {
    match key {
        KeyUse::Fresh => format!("      TS_AUTHKEY: \"${{{}}}\"\n", key_variable_of(node)),
        KeyUse::Reused => String::new(),
    }
}

/// The `net.ipv4.ip_forward` setting a node that advertises needs in its namespace.
pub const FORWARD_IPV4: &str = "net.ipv4.ip_forward=1";

/// The `net.ipv6.conf.all.forwarding` setting a node that advertises needs in its namespace.
pub const FORWARD_IPV6: &str = "net.ipv6.conf.all.forwarding=1";

/// The `TS_EXTRA_ARGS` and `TS_ROUTES` lines of a node that advertises, which `tailscaled` reads
/// to offer an exit node and subnet routes; empty for any other node.
fn advertising_environment(node: &TailnetNode) -> String {
    let exit = match node.exit_node() {
        ExitNode::Offered => "      TS_EXTRA_ARGS: \"--advertise-exit-node\"\n".to_owned(),
        ExitNode::Declined => String::new(),
    };
    let networks: Vec<&str> = node.advertised_routes().iter().map(Cidr::as_str).collect();
    if networks.is_empty() {
        return exit;
    }
    format!("{exit}      TS_ROUTES: \"{}\"\n", networks.join(","))
}

/// The `TS_DEBUG_FIREWALL_MODE` line of a kernel node that picks a firewall backend, which
/// `tailscaled` reads instead of detecting one; empty on `auto` and for a userspace node, which
/// has no firewall to drive.
fn firewall_environment(node: &TailnetNode) -> String {
    let mode = match (node.tunnel_mode(), node.firewall()) {
        (TunnelMode::Userspace, _) | (_, FirewallMode::Auto) => return String::new(),
        (TunnelMode::Kernel, FirewallMode::Nftables) => "nftables",
        (TunnelMode::Kernel, FirewallMode::Iptables) => "iptables",
    };
    format!("      TS_DEBUG_FIREWALL_MODE: \"{mode}\"\n")
}

/// The `sysctls` of the sidecar of a node that advertises, which forward packets between
/// `tailscale0` and the node's other interfaces; empty for any other node. Indented for a service
/// of a compose file, with a leading newline.
fn forwarding_sysctls(node: &TailnetNode) -> String {
    if !node.advertises() {
        return String::new();
    }
    format!("\n    sysctls:\n      - {FORWARD_IPV4}\n      - {FORWARD_IPV6}")
}

/// The device the sidecar is given: the TUN device its kernel networking (`TS_USERSPACE: "false"`)
/// runs on, so the services that join it get a `tailscale0` interface to bind on.
pub const TUN_DEVICE: &str = "/dev/net/tun:/dev/net/tun";

/// The one capability the sidecar is given, to configure that interface.
pub const SIDECAR_CAPABILITY: &str = "NET_ADMIN";

/// The privileges of a tailscale sidecar, as the `devices` and `cap_add` keys of its service.
///
/// They are indented for a service of a compose file, with no trailing newline. Every sidecar
/// Aegis renders takes them from here, and the adapter that deploys the override accepts nothing
/// wider (#70).
#[must_use]
pub fn sidecar_privileges() -> String {
    format!("    devices:\n      - {TUN_DEVICE}\n    cap_add:\n      - {SIDECAR_CAPABILITY}")
}

fn caddy_service(node: &NodeLabel, image: &str, socket: Socket) -> String {
    let service = caddy_service_of(node);
    let sidecar = tailscale_service_of(node);
    let volumes = match socket {
        Socket::Shared => format!(
            "    volumes:\n      - {}:{SOCKET_DIRECTORY}:ro\n",
            socket_volume_name(node)
        ),
        Socket::Absent => String::new(),
    };
    format!(
        "  {service}:
    image: {image}
    restart: unless-stopped
    network_mode: service:{sidecar}
    depends_on:
      {sidecar}:
        condition: service_started
        restart: true
{volumes}    configs:
      - source: aegis-caddyfile-{node}
        target: /etc/caddy/Caddyfile
"
    )
}

/// The top-level `configs`: the Caddyfile and the serve configuration, each an inline compose
/// config so it needs no file of its own. Empty when the node has neither.
fn configs(node: &NodeLabel, caddyfile: Option<&Caddyfile>, serve: Option<&str>) -> String {
    let caddy = caddyfile.map(|found| (format!("aegis-caddyfile-{node}"), found.as_str()));
    let serving = serve.map(|text| (userspace::serve_config_name(node), text));
    let entries: String = [caddy, serving]
        .into_iter()
        .flatten()
        .map(|(name, text)| inline(&name, text))
        .collect();
    if entries.is_empty() {
        return entries;
    }
    format!("configs:\n{entries}")
}

fn inline(name: &str, text: &str) -> String {
    let content = text.lines().fold(String::new(), |mut body, line| {
        body.push_str("      ");
        body.push_str(line);
        body.push('\n');
        body
    });
    format!("  {name}:\n    content: |\n{content}")
}
