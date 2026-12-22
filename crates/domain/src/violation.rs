//! What is wrong with a stack: the problems the loader and the validation rules report.

use std::fmt;

use crate::grant::Grant;
use crate::value::{
    Cidr, DeclaredPath, HostName, HostPath, KeyPath, Line, NodeLabel, RepoPath, RoutePath,
    ServiceName, StackName, TailnetTag, ValueError, VariableName, VariableValue, VolumeName,
    collection,
};

/// A file, and the line in it when it is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    file: RepoPath,
    line: Option<Line>,
}

impl Location {
    /// The whole of `file`.
    #[must_use]
    pub const fn file(file: RepoPath) -> Self {
        Self { file, line: None }
    }

    /// The same location at `line`, when it is known.
    #[must_use]
    pub fn on_line(self, line: Option<Line>) -> Self {
        Self { line, ..self }
    }

    /// The file.
    #[must_use]
    pub const fn path(&self) -> &RepoPath {
        &self.file
    }

    /// The line, when it is known.
    #[must_use]
    pub const fn line(&self) -> Option<Line> {
        self.line
    }
}

impl fmt::Display for Location {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(formatter, "{}:{line}", self.file),
            None => write!(formatter, "{}", self.file),
        }
    }
}

/// What kind of file a missing reference was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileRole {
    /// An `env_file` entry.
    EnvFile,
    /// The file of a top-level secret.
    Secret,
    /// An `include`, `extends` or `configs` file.
    Referenced,
}

impl fmt::Display for FileRole {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::EnvFile => "env file",
            Self::Secret => "secret file",
            Self::Referenced => "referenced file",
        })
    }
}

/// One thing wrong with a stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The repository could not be read.
    Unreadable {
        /// What the reader reported.
        reason: String,
    },
    /// A directory name is not a valid host or stack name.
    InvalidName {
        /// Why the name was rejected.
        reason: ValueError,
    },
    /// The stack directory has no `compose.yaml`.
    MissingCompose,
    /// The `compose.yaml` could not be understood.
    InvalidCompose {
        /// What was wrong.
        reason: String,
    },
    /// The `aegis.toml` is malformed or holds an invalid value.
    InvalidPolicy {
        /// What was wrong.
        reason: String,
    },
    /// A service mounts a named volume the compose file never declares.
    UndeclaredVolume {
        /// The service.
        service: ServiceName,
        /// The volume.
        volume: VolumeName,
    },
    /// A relative bind mount is writable.
    WritableRelativeMount {
        /// The service.
        service: ServiceName,
        /// The mounted path.
        source: RepoPath,
    },
    /// A relative bind mount points at a path the repository does not have.
    MissingMountSource {
        /// The service.
        service: ServiceName,
        /// The mounted path.
        source: RepoPath,
    },
    /// A build context or Dockerfile is outside the stack directory.
    BuildOutsideStack {
        /// The service.
        service: ServiceName,
        /// The offending path.
        path: DeclaredPath,
    },
    /// A build context is missing from the repository.
    MissingBuildContext {
        /// The service.
        service: ServiceName,
        /// The context.
        context: RepoPath,
    },
    /// A referenced file is missing from the repository.
    MissingFile {
        /// What the file is for.
        role: FileRole,
        /// The file.
        path: RepoPath,
    },
    /// A file is merged into the stack by `include` or `extends`, and its contents are not
    /// validated.
    UnvalidatedInclude {
        /// The file.
        path: RepoPath,
    },
    /// An env or secret file is not SOPS-encrypted.
    NotEncrypted {
        /// The file.
        path: RepoPath,
    },
    /// A service a tailnet node routes to or joins is not in the stack's compose file.
    UnknownNodeService {
        /// The node that names the service.
        node: NodeLabel,
        /// The service.
        service: ServiceName,
        /// Where the node names it.
        key: KeyPath,
    },
    /// A stack with tailnet nodes defines a service Aegis injects for one of them.
    ReservedSidecarService {
        /// The service, such as `tailscale-sharefile` or `caddy-sharefile`.
        service: ServiceName,
    },
    /// A service that joins a tailnet node sets its own network, which would clash with the
    /// node's network namespace.
    OwnNetworkOnNodeService {
        /// The service a node's `services` names.
        service: ServiceName,
    },
    /// A node sets `via` together with `routes` or `join`: its sidecar lives in the VPN service's
    /// namespace, which Caddy and joined services cannot share.
    ViaWithServices {
        /// The node.
        node: NodeLabel,
        /// Where the node writes `via`.
        key: KeyPath,
    },
    /// A node runs tailscale in userspace and also sets `join`: userspace networking has no
    /// `tailscale0` for joined services to bind on and cannot forward UDP.
    UserspaceWithJoin {
        /// The node.
        node: NodeLabel,
        /// Where the node writes `userspace`.
        key: KeyPath,
    },
    /// A node runs tailscale in userspace and also picks a `firewall`: userspace networking has
    /// no firewall to drive.
    FirewallWithUserspace {
        /// The node.
        node: NodeLabel,
        /// Where the node writes `firewall`.
        key: KeyPath,
    },
    /// A node sets `cert_owner` without any service in `certs`: nothing to own.
    CertOwnerWithoutCerts {
        /// The node.
        node: NodeLabel,
        /// Where the node writes `cert_owner`.
        key: KeyPath,
    },
    /// The service a node's `via` names sets `network_mode`, which would chain namespaces.
    ViaServiceJoinsNamespace {
        /// The service.
        service: ServiceName,
    },
    /// The service a node's `via` names is `privileged` or adds a capability other than
    /// `NET_ADMIN`; the VPN grant is the TUN device and `NET_ADMIN` only.
    ViaServiceWide {
        /// The service.
        service: ServiceName,
    },
    /// A service is `privileged`, which no declaration allows.
    PrivilegedService {
        /// The service.
        service: ServiceName,
    },
    /// A service asks for devices or capabilities its stack does not declare.
    UndeclaredGrant {
        /// The service.
        service: ServiceName,
        /// What it asks for and the stack does not declare.
        missing: Grant,
    },
    /// A stack declares devices or capabilities the host does not allow.
    GrantOverCeiling {
        /// The service the declaration is for.
        service: ServiceName,
        /// What the host does not allow.
        excess: Grant,
    },
    /// A service is the `via` of more than one node, or is also joined or routed to.
    ViaServiceShared {
        /// The service.
        service: ServiceName,
    },
    /// A node hostname that other active stacks declare too. Node names are shared by the whole
    /// tailnet, so one device answers to it.
    SharedHostname {
        /// The node.
        node: NodeLabel,
        /// The directories of the other stacks.
        others: Vec<RepoPath>,
    },
    /// A tailnet node has no `routes`, no `join` and advertises nothing, so it does nothing.
    EmptyNode {
        /// The node.
        node: NodeLabel,
    },
    /// A node lists the same network twice in `advertise_routes`.
    DuplicateAdvertisedRoute {
        /// The node.
        node: NodeLabel,
        /// The network listed twice.
        network: Cidr,
        /// Where the later entry names it.
        key: KeyPath,
    },
    /// Two routes of one node serve the same path.
    DuplicateRoutePath {
        /// The node.
        node: NodeLabel,
        /// The path two routes share.
        path: RoutePath,
        /// Where the later route names it.
        key: KeyPath,
    },
    /// A service joins more than one node, or the same node twice; it has one network namespace.
    ServiceInTwoNodes {
        /// The service.
        service: ServiceName,
    },
    /// A service is a route's upstream and also joins a node's network namespace, where Caddy
    /// cannot reach it by name.
    RoutedServiceJoinsNode {
        /// The service.
        service: ServiceName,
    },
    /// `[backup]` lists a volume the compose file does not declare.
    UnknownBackupVolume {
        /// The volume.
        volume: VolumeName,
    },
    /// `[backup]` lists a volume Aegis injects for a tailnet node, whose state is not data to keep.
    ReservedBackupVolume {
        /// The volume.
        volume: VolumeName,
    },
    /// The `pre_command` of `[backup]` names a service the compose file does not define.
    UnknownBackupService {
        /// The service.
        service: ServiceName,
    },
    /// A tailnet node has no tag of its own and the stack lists no `tags`, and Tailscale mints
    /// only tagged keys.
    MissingTailnetTags {
        /// The node.
        node: NodeLabel,
    },
    /// A tailnet node sets `tags = []`, which is a mistake, not a request to inherit.
    EmptyNodeTags {
        /// The node.
        node: NodeLabel,
    },
    /// A stack lists `tags` but declares no node to apply them to.
    TagsWithoutNode,
    /// A tailnet node asks for one of Aegis's own role tags.
    ReservedTailnetTag {
        /// The node.
        node: NodeLabel,
        /// The tag, which the API authorizer trusts.
        tag: TailnetTag,
    },
    /// A stack with tailnet nodes declares a volume Aegis injects for one of them.
    ReservedSidecarVolume {
        /// The volume, which Compose would merge into the injected one.
        volume: VolumeName,
    },
    /// The agent stack does not mount a stack's backup destination at the same path.
    UnmountedBackupDestination {
        /// The host of the stack.
        host: HostName,
        /// The stack.
        stack: StackName,
        /// The `[backup]` destination.
        destination: HostPath,
    },
    /// A stack declares `[backup]` and the agent stack does not set `AEGIS_BACKUP_IMAGE`.
    MissingBackupImage {
        /// The host of the first stack that declares `[backup]`.
        host: HostName,
        /// That stack.
        stack: StackName,
    },
    /// The controller sets some of the push variables but not all of them.
    IncompletePushSettings {
        /// A push variable it does not set.
        missing: VariableName,
    },
    /// A `_FILE` variable names a path that is neither mounted nor a declared secret.
    UnmountedSecretFile {
        /// The variable.
        variable: VariableName,
        /// The path it names.
        path: VariableValue,
    },
    /// The controller listens for webhooks and has no secret to check them with.
    WebhookWithoutSecret,
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&describe(self))
    }
}

fn describe(problem: &Problem) -> String {
    match problem {
        Problem::Unreadable { reason } => format!("cannot read the repository: {reason}"),
        Problem::InvalidName { reason } => format!("invalid name: {reason}"),
        Problem::MissingCompose => "the stack has no compose.yaml".to_owned(),
        Problem::InvalidCompose { reason } => format!("invalid compose file: {reason}"),
        Problem::InvalidPolicy { reason } => format!("invalid aegis.toml: {reason}"),
        other => describe_rule(other),
    }
}

fn describe_rule(problem: &Problem) -> String {
    match problem {
        Problem::UndeclaredVolume { service, volume } => format!(
            "service `{service}` mounts volume `{volume}`, which is not declared under top-level `volumes`"
        ),
        Problem::WritableRelativeMount { service, source } => format!(
            "service `{service}` mounts `{source}` writable: a relative bind mount must be `:ro`; keep data in a named volume or an absolute host path"
        ),
        Problem::MissingMountSource { service, source } => format!(
            "service `{service}` mounts `{source}`, which is not in the repository: commit it or use a named volume or an absolute host path"
        ),
        other => describe_file(other),
    }
}

fn describe_file(problem: &Problem) -> String {
    match problem {
        Problem::BuildOutsideStack { service, path } => format!(
            "service `{service}` builds from `{path}`, which is outside the stack directory"
        ),
        Problem::MissingBuildContext { service, context } => {
            format!("service `{service}` builds from `{context}`, which is not in the repository")
        }
        Problem::MissingFile { role, path } => format!("{role} `{path}` is not in the repository"),
        Problem::UnvalidatedInclude { path } => format!(
            "`{path}` is merged in by include or extends, and Aegis does not validate included files yet: inline it into compose.yaml"
        ),
        Problem::NotEncrypted { path } => format!(
            "`{path}` is not SOPS-encrypted: encrypt it with `sops --encrypt` before committing"
        ),
        other => describe_exposure(other),
    }
}

fn describe_exposure(problem: &Problem) -> String {
    match problem {
        Problem::UnknownNodeService { service, key, .. } => {
            format!("{key}: service `{service}` is not defined in compose.yaml")
        }
        Problem::ReservedSidecarService { service } => format!(
            "service `{service}` is injected by Aegis for a tailnet node: rename it or remove the node"
        ),
        Problem::OwnNetworkOnNodeService { service } => format!(
            "service `{service}` joins a tailnet node's network, so it may not set `network_mode`, `networks`, `ports` or `hostname`: remove them"
        ),
        other => describe_backup(other),
    }
}

fn describe_backup(problem: &Problem) -> String {
    match problem {
        Problem::UnknownBackupVolume { volume } => format!(
            "`backup.volumes` lists `{volume}`, which compose.yaml does not declare under `volumes`"
        ),
        Problem::ReservedBackupVolume { volume } => format!(
            "`backup.volumes` lists `{volume}`, a volume Aegis injects for a tailnet node: its state is not data to keep"
        ),
        Problem::UnknownBackupService { service } => format!(
            "`backup.pre_command.service` names `{service}`, which compose.yaml does not define"
        ),
        other => describe_node(other),
    }
}

fn describe_via(problem: &Problem) -> String {
    match problem {
        Problem::UserspaceWithJoin { key, .. } => format!(
            "{key}: a userspace node has no `tailscale0` for joined services to bind on and cannot carry UDP: remove `join` or `userspace`"
        ),
        Problem::FirewallWithUserspace { key, .. } => format!(
            "{key}: a userspace node has no firewall to drive: remove `firewall` or `userspace`"
        ),
        Problem::CertOwnerWithoutCerts { key, .. } => format!(
            "{key}: `cert_owner` owns the exported certificate files, and no service is listed in `certs`: list one or remove it"
        ),
        Problem::ViaWithServices { key, .. } => format!(
            "{key}: a node whose traffic leaves through a VPN service cannot also set `routes` or `join`: remove one"
        ),
        Problem::ViaServiceJoinsNamespace { service } => format!(
            "service `{service}` is the `via` of a node, so it owns the namespace and may not set `network_mode`: remove it"
        ),
        Problem::ViaServiceWide { service } => format!(
            "service `{service}` is the `via` of a node and may only add the `NET_ADMIN` capability and the TUN device: remove `privileged` and any other `cap_add`"
        ),
        Problem::ViaServiceShared { service } => format!(
            "service `{service}` is the `via` of a node and is also the `via` of another node, joined to a node or a route's upstream: it has one network namespace"
        ),
        other => describe_privilege(other),
    }
}

fn describe_privilege(problem: &Problem) -> String {
    match problem {
        Problem::PrivilegedService { service } => format!(
            "service `{service}` is `privileged`, which Aegis never allows: remove it and declare the devices and capabilities it needs under `[privileges.{service}]` in aegis.toml"
        ),
        Problem::UndeclaredGrant { service, missing } => format!(
            "service `{service}` asks for {missing}, which aegis.toml does not declare: add `{}` to aegis.toml, or remove them from compose.yaml",
            missing.declaration(service)
        ),
        Problem::GrantOverCeiling { service, excess } => format!(
            "`[privileges.{service}]` declares {excess}, which this host does not allow: its operator must list them in {} on the agent, or remove them from aegis.toml",
            excess.variables()
        ),
        other => describe_tags(other),
    }
}

fn describe_node(problem: &Problem) -> String {
    match problem {
        Problem::SharedHostname { node, others } => describe_shared(node, others),
        Problem::EmptyNode { node } => format!(
            "node `{node}` of aegis.toml has no `routes`, no `join`, no `via`, no `exit_node` and no `advertise_routes`: give it something to do or remove it"
        ),
        Problem::DuplicateAdvertisedRoute { network, key, .. } => {
            format!("{key}: the node already advertises the network `{network}`")
        }
        Problem::DuplicateRoutePath { path, key, .. } => {
            format!("{key}: another route of the node already serves the path `{path}`")
        }
        Problem::ServiceInTwoNodes { service } => format!(
            "service `{service}` is listed in `services` of more than one node: a service has one network namespace"
        ),
        Problem::RoutedServiceJoinsNode { service } => format!(
            "service `{service}` is both a route's upstream and joined to a node's network: Caddy reaches an upstream by its compose name, which a joined service does not have"
        ),
        Problem::ReservedSidecarVolume { volume } => format!(
            "volume `{volume}` is injected by Aegis for a tailnet node: rename it or remove the node"
        ),
        other => describe_via(other),
    }
}

fn describe_shared(node: &NodeLabel, others: &[RepoPath]) -> String {
    let stacks: Vec<String> = others.iter().map(|each| format!("`{each}`")).collect();
    format!(
        "node `{node}` of aegis.toml is also declared by {}: a hostname belongs to one active stack, so rename the node or purge a stack",
        stacks.join(", ")
    )
}

fn describe_tags(problem: &Problem) -> String {
    match problem {
        Problem::TagsWithoutNode => "aegis.toml lists `tags` but declares no `[nodes.<hostname>]` to apply them to: remove `tags` or add a node".to_owned(),
        Problem::MissingTailnetTags { node } => format!(
            "node `{node}` of aegis.toml has no tag: Tailscale mints only tagged keys, so give the node `tags` or list `tags` for the stack, with at least one tag the controller allows"
        ),
        Problem::EmptyNodeTags { node } => format!(
            "node `{node}` of aegis.toml sets `tags = []`, which replaces the stack's tags with none: list at least one tag or remove the node's `tags` to use the stack's"
        ),
        Problem::ReservedTailnetTag { node, tag } => format!(
            "node `{node}` of aegis.toml carries `{tag}`, which is reserved for Aegis itself: use a tag of your own"
        ),
        other => describe_reserved(other),
    }
}

fn describe_reserved(problem: &Problem) -> String {
    match problem {
        Problem::UnmountedBackupDestination {
            host,
            stack,
            destination,
        } => format!(
            "stack `{stack}` of host `{host}` backs up to `{destination}`, which the agent does not mount at the same path: add `{destination}:{destination}` to the agent's volumes"
        ),
        Problem::MissingBackupImage { host, stack } => format!(
            "stack `{stack}` of host `{host}` declares `[backup]`, so the agent needs `AEGIS_BACKUP_IMAGE` in its environment"
        ),
        Problem::IncompletePushSettings { missing } => format!(
            "the controller sets some of `AEGIS_PUSH_URL`, `AEGIS_PUSH_WORKDIR` and `AEGIS_GITHUB_TOKEN_FILE` but not `{missing}`: set all three or none"
        ),
        Problem::UnmountedSecretFile { variable, path } => format!(
            "`{variable}` names `{path}`, which is neither mounted into the controller nor `/run/secrets/<name>` of a declared secret"
        ),
        Problem::WebhookWithoutSecret => "`AEGIS_WEBHOOK_LISTEN` is set without `AEGIS_WEBHOOK_SECRET` or `AEGIS_WEBHOOK_SECRET_FILE`: the controller refuses a webhook it cannot verify".to_owned(),
        other => format!("{other:?}"),
    }
}

/// A [`Problem`] and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    location: Location,
    problem: Problem,
}

impl Violation {
    /// `problem` found at `location`.
    #[must_use]
    pub const fn new(location: Location, problem: Problem) -> Self {
        Self { location, problem }
    }

    /// Where the problem is.
    #[must_use]
    pub const fn location(&self) -> &Location {
        &self.location
    }

    /// What is wrong.
    #[must_use]
    pub const fn problem(&self) -> &Problem {
        &self.problem
    }
}

impl fmt::Display for Violation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.location, self.problem)
    }
}

collection!(
    /// The violations of one stack, in the order they were found.
    Violations,
    Violation
);

/// A stack that is not deployed, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    directory: RepoPath,
    violations: Violations,
}

impl Rejection {
    /// The stack in `directory` is rejected for `violations`.
    #[must_use]
    pub const fn new(directory: RepoPath, violations: Violations) -> Self {
        Self {
            directory,
            violations,
        }
    }

    /// The stack directory, such as `hosts/jao-server/pihole`.
    #[must_use]
    pub const fn directory(&self) -> &RepoPath {
        &self.directory
    }

    /// Everything wrong with the stack.
    #[must_use]
    pub const fn violations(&self) -> &Violations {
        &self.violations
    }
}

collection!(
    /// The stacks that are not deployed: those the loader rejected, then those validation rejected.
    Rejections,
    Rejection
);

#[cfg(test)]
mod tests {
    use super::*;

    fn text(reason: &str) -> String {
        reason.to_owned()
    }

    fn load_problems() -> Vec<Problem> {
        vec![
            Problem::Unreadable { reason: text("r") },
            Problem::InvalidName {
                reason: ValueError::Empty,
            },
            Problem::MissingCompose,
            Problem::InvalidCompose { reason: text("r") },
            Problem::InvalidPolicy { reason: text("r") },
        ]
    }

    fn rule_problems() -> Vec<Problem> {
        let path = || RepoPath::new("a").unwrap();
        let service = || ServiceName::new("s").unwrap();
        vec![
            Problem::UndeclaredVolume {
                service: service(),
                volume: VolumeName::new("v").unwrap(),
            },
            Problem::WritableRelativeMount {
                service: service(),
                source: path(),
            },
            Problem::MissingMountSource {
                service: service(),
                source: path(),
            },
            Problem::MissingFile {
                role: FileRole::EnvFile,
                path: path(),
            },
            Problem::NotEncrypted { path: path() },
            Problem::UnvalidatedInclude { path: path() },
        ]
    }

    fn exposure_problems() -> Vec<Problem> {
        let service = || ServiceName::new("s").unwrap();
        let mut problems = keyed_problems();
        problems.extend([
            Problem::ReservedSidecarService { service: service() },
            Problem::OwnNetworkOnNodeService { service: service() },
            Problem::EmptyNode {
                node: NodeLabel::new("web").unwrap(),
            },
            Problem::ServiceInTwoNodes { service: service() },
            Problem::RoutedServiceJoinsNode { service: service() },
            Problem::ReservedSidecarVolume {
                volume: VolumeName::new("v").unwrap(),
            },
            Problem::UnknownBackupVolume {
                volume: VolumeName::new("v").unwrap(),
            },
            Problem::ReservedBackupVolume {
                volume: VolumeName::new("v").unwrap(),
            },
            Problem::UnknownBackupService { service: service() },
        ]);
        problems
    }

    fn keyed_problems() -> Vec<Problem> {
        let node = || NodeLabel::new("web").unwrap();
        let key = KeyPath::root()
            .key("nodes")
            .key("web")
            .key("routes")
            .index(1);
        vec![
            Problem::UnknownNodeService {
                node: node(),
                service: ServiceName::new("s").unwrap(),
                key: key.key("service"),
            },
            Problem::DuplicateRoutePath {
                node: node(),
                path: RoutePath::new("/a").unwrap(),
                key: key.key("path"),
            },
            Problem::DuplicateAdvertisedRoute {
                node: node(),
                network: Cidr::new("10.0.0.0/24").unwrap(),
                key: key.key("advertise_routes").index(1),
            },
        ]
    }

    fn build_problems() -> Vec<Problem> {
        let service = || ServiceName::new("s").unwrap();
        vec![
            Problem::BuildOutsideStack {
                service: service(),
                path: DeclaredPath::new("a").unwrap(),
            },
            Problem::MissingBuildContext {
                service: service(),
                context: RepoPath::new("a").unwrap(),
            },
            Problem::SharedHostname {
                node: NodeLabel::new("web").unwrap(),
                others: vec![RepoPath::new("a").unwrap()],
            },
        ]
    }

    fn described(problem: &Problem) -> bool {
        let message = problem.to_string();
        !message.is_empty() && !message.contains('{')
    }

    #[test]
    fn every_problem_has_a_message() {
        let all = [
            load_problems(),
            rule_problems(),
            build_problems(),
            exposure_problems(),
        ]
        .concat();
        assert!(all.iter().all(described), "{all:?}");
    }
}
