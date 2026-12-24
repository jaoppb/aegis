//! The compose files Install renders for the agent and the controller. Everything a template
//! takes is validated first, so no value can break out of its YAML scalar or its volume mapping.

use aegis_domain::{
    AegisRole, HostName, HostPath, Login, ProjectName, RepoPath, StackName, ValueError,
};

use crate::install::{
    ACCOUNT_NAME, AgentAccount, AgentEndpoint, AgentUrl, ControllerChoice, ControllerSetup,
    Existing, FileText, HostIdentity, ImageTag, InstallPlan, Sources,
};
use crate::sidecar::{
    KEY_VARIABLE, STATE_DIRECTORY, STATE_VOLUME, SidecarImages, sidecar_privileges,
};

/// The Aegis images, without their tag.
const AGENT_IMAGE: &str = "ghcr.io/jaoppb/aegis-agent";
const CONTROLLER_IMAGE: &str = "ghcr.io/jaoppb/aegis-controller";

/// The port both daemons listen on, each inside its own sidecar's network namespace.
pub const LISTEN: &str = "0.0.0.0:7480";

/// The port of [`LISTEN`], which the agents are reached on.
const PORT: &str = "7480";

/// Where the host's age key and the volatile workspace are mounted inside the agent container.
const KEY_IN_CONTAINER: &str = "/etc/aegis/age.txt";

/// The agent's volatile workspace for decrypted files, a host tmpfs mounted at the same path.
pub const RUNTIME_DIRECTORY: &str = "/run/aegis-agent";

/// The controller's disposable checkout, inside its container: it starts empty on every new
/// container, which the controller accepts.
const CONTROLLER_WORKDIR: &str = "/var/lib/aegis/work/repo";

/// The file of the controller that holds its OAuth credentials, encrypted.
const CONTROLLER_ENV: &str = "controller.env";

const SIDECAR: &str = r#"  tailscale:
    image: "@@TAILSCALE@@"
    restart: unless-stopped
@@PRIVILEGES@@
    environment:
      TS_AUTHKEY: "${@@KEY@@:-}"
      TS_HOSTNAME: "@@NODE@@"
      TS_USERSPACE: "false"
      TS_ACCEPT_DNS: "true"
      TS_STATE_DIR: "@@STATE_DIRECTORY@@"
      TS_SOCKET: /var/run/tailscale/tailscaled.sock
      TS_EXTRA_ARGS: "--operator=@@OPERATOR@@"
    healthcheck:
      test:
        - CMD-SHELL
        - "tailscale --socket=/var/run/tailscale/tailscaled.sock status --json | grep -q '\"BackendState\": \"Running\"'"
      interval: 5s
      timeout: 5s
      retries: 24
    volumes:
      - "@@STATE_VOLUME@@:@@STATE_DIRECTORY@@"
      - "socket:/var/run/tailscale"
    configs:
      - source: passwd
        target: /etc/passwd
      - source: group
        target: /etc/group
"#;

const AGENT: &str = r#"  agent:
    image: "@@IMAGE@@"
    restart: unless-stopped
    init: true
    user: "@@USER@@"@@GROUP_ADD@@
    network_mode: "service:tailscale"
    depends_on:
      tailscale:
        condition: service_healthy
    environment:
      AEGIS_HOST: "@@HOST@@"
      AEGIS_LISTEN: "@@LISTEN@@"
      AEGIS_CHECKOUT: "@@CHECKOUT@@"
      AEGIS_STATE: "@@STATE@@"
      AEGIS_CONTROLLER: "@@CONTROLLER@@"
      AEGIS_RESERVED: "@@RESERVED@@"
      SOPS_AGE_KEY_FILE: "@@KEY_IN_CONTAINER@@"
      XDG_RUNTIME_DIR: "@@RUNTIME@@"@@DOCKER_ENVIRONMENT@@
    volumes:
      - "@@DOCKER_MOUNT@@"
      - "@@CHECKOUT@@:@@CHECKOUT@@"
      - "@@STATE@@:@@STATE@@"
      - "@@KEY@@:@@KEY_IN_CONTAINER@@:ro"
      - "@@RUNTIME@@:@@RUNTIME@@"
      - "socket:/var/run/tailscale"@@SSH_MOUNT@@
    configs:
      - source: passwd
        target: /etc/passwd
      - source: group
        target: /etc/group
"#;

const CONTROLLER: &str = r#"  controller:
    image: "@@IMAGE@@"
    restart: unless-stopped
    init: true
    user: "@@USER@@"
    network_mode: "service:tailscale"
    depends_on:
      tailscale:
        condition: service_healthy
    env_file:
      - "@@ENV_FILE@@"
    environment:
      AEGIS_LISTEN: "@@LISTEN@@"
      AEGIS_ENROLL_TAGS: "@@TAGS@@"
      AEGIS_REPO_URL: "@@REPO@@"
      AEGIS_WORKDIR: "@@WORKDIR@@"
      AEGIS_AGENTS: "@@AGENTS@@"@@OPERATORS@@
    volumes:
      - "socket:/var/run/tailscale"@@SSH_MOUNT@@
    configs:
      - source: passwd
        target: /etc/passwd
      - source: group
        target: /etc/group
"#;

/// The environment of the agent on a rootful daemon: the host values come from Compose.
const ROOTFUL_ENVIRONMENT: &str = r#"
      AEGIS_HOST_UID: "${AEGIS_HOST_UID:-}"
      AEGIS_HOST_GID: "${AEGIS_HOST_GID:-}"
      AEGIS_HOST_HOME: "${AEGIS_HOST_HOME:-}"
      AEGIS_HOST_DOCKER_SOCKET: "${AEGIS_HOST_DOCKER_SOCKET:-}"
      AEGIS_HOST_RUNTIME_DIR: "${AEGIS_HOST_RUNTIME_DIR:-}""#;

/// Where a rootful daemon's socket is mounted from, and to.
const ROOTFUL_MOUNT: &str = "/var/run/docker.sock:/var/run/docker.sock";

/// Where the containers that fetch the repository find the ssh keys: `HOME` is
/// `/var/lib/aegis/home` in the images.
const SSH_IN_CONTAINER: &str = "/var/lib/aegis/home/.ssh";

const VOLUMES: &str = r#"volumes:
  "@@STATE_VOLUME@@": {}
  socket: {}
configs:
  passwd:
    content: @@PASSWD@@
  group:
    content: @@GROUP@@
"#;

/// Which stack a file belongs to, its Compose project, and the role of its node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    name: StackName,
    project: ProjectName,
    role: AegisRole,
}

/// How a planned file gets its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// The text as it is.
    Plain(FileText),
    /// The dotenv text of this secret, encrypted to the host's age key first.
    Encrypted(aegis_domain::Secret),
}

/// A file of a stack and what to do when it exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedFile {
    path: RepoPath,
    content: Content,
    existing: Existing,
}

impl PlannedFile {
    /// Where the file goes, relative to the install directory.
    #[must_use]
    pub const fn path(&self) -> &RepoPath {
        &self.path
    }

    /// How the file gets its text.
    #[must_use]
    pub const fn content(&self) -> &Content {
        &self.content
    }

    /// What to do when the file already exists.
    #[must_use]
    pub const fn existing(&self) -> Existing {
        self.existing
    }
}

/// The files of one stack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlannedFiles(Vec<PlannedFile>);

impl PlannedFiles {
    /// The files in order.
    pub fn iter(&self) -> std::slice::Iter<'_, PlannedFile> {
        self.0.iter()
    }
}

impl<'items> IntoIterator for &'items PlannedFiles {
    type Item = &'items PlannedFile;
    type IntoIter = std::slice::Iter<'items, PlannedFile>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// A stack to install: who it is and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedStack {
    identity: Identity,
    files: PlannedFiles,
    images: SidecarImages,
}

impl RenderedStack {
    /// The name of the stack.
    #[must_use]
    pub const fn name(&self) -> &StackName {
        &self.identity.name
    }

    /// The Compose project of the stack, which names its sidecar's state volume.
    #[must_use]
    pub const fn project(&self) -> &ProjectName {
        &self.identity.project
    }

    /// The role of the node.
    #[must_use]
    pub const fn role(&self) -> AegisRole {
        self.identity.role
    }

    /// The images of the stack's sidecar.
    #[must_use]
    pub const fn images(&self) -> &SidecarImages {
        &self.images
    }

    /// The files of the stack.
    pub fn files(&self) -> std::slice::Iter<'_, PlannedFile> {
        self.files.iter()
    }
}

/// The stacks to install, in order: the controller first, so the agent can report to it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stacks(Vec<RenderedStack>);

impl IntoIterator for Stacks {
    type Item = RenderedStack;
    type IntoIter = std::vec::IntoIter<RenderedStack>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// `value` as the inside of a YAML double-quoted scalar. A `$` is doubled so Compose never
/// interpolates it.
fn escaped(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "$$")
}

/// A template whose `@@NAME@@` markers are replaced, each value escaped for a YAML scalar.
struct Template(String);

impl Template {
    const fn new(text: String) -> Self {
        Self(text)
    }

    fn with(self, name: &str, value: &str) -> Self {
        Self(self.0.replace(&format!("@@{name}@@"), &escaped(value)))
    }

    /// Fill `name` with a `fragment` that is already valid YAML (and escaped), possibly empty.
    fn with_fragment(self, name: &str, fragment: &str) -> Self {
        Self(self.0.replace(&format!("@@{name}@@"), fragment))
    }
}

/// A host path that Compose's short volume syntax cannot misread.
fn mountable(path: &HostPath) -> Result<&str, ValueError> {
    let forbidden = path
        .as_str()
        .chars()
        .find(|found| matches!(found, ':' | '\n'));
    forbidden.map_or(Ok(path.as_str()), |found| {
        Err(ValueError::ForbiddenChar(found))
    })
}

/// The mount of the ssh key directory, as an item of a `volumes:` list preceded by a newline, or
/// nothing.
fn ssh_mount(sources: &Sources) -> Result<String, ValueError> {
    let Some(directory) = sources.ssh_key_dir() else {
        return Ok(String::new());
    };
    let source = mountable(directory)?;
    Ok(format!(
        "\n      - \"{}:{SSH_IN_CONTAINER}:ro\"",
        escaped(source)
    ))
}

/// The `AEGIS_OPERATORS` line of the controller, or nothing. A login is printable ASCII, so it
/// may hold a quote, a backslash or `$`: the escaping keeps them inside the YAML scalar and away
/// from Compose's interpolation.
fn operators_line(setup: &ControllerSetup) -> String {
    let operators = setup.operators();
    if operators.is_empty() {
        return String::new();
    }
    let logins: Vec<&str> = operators.iter().map(Login::as_str).collect();
    format!(
        "\n      AEGIS_OPERATORS: \"{}\"",
        escaped(&logins.join(","))
    )
}

fn environment_line(name: &str, value: &str) -> String {
    format!("\n      {name}: \"{}\"", escaped(value))
}

/// The `group_add:` of the agent, which only a rootful daemon needs.
fn group_add(account: &AgentAccount) -> String {
    let group = account.docker_group();
    group.map_or_else(String::new, |group| {
        format!("\n    group_add:\n      - \"{}\"", escaped(&group))
    })
}

/// The lines of the agent's `environment:` about the daemon: on a rootless one, its socket and
/// the host values, literally.
fn docker_environment(account: &AgentAccount) -> String {
    let Some(daemon) = account.rootless_daemon() else {
        return ROOTFUL_ENVIRONMENT.to_owned();
    };
    let socket = format!("unix://{}", daemon.socket());
    let mut lines = environment_line("DOCKER_HOST", &socket);
    let values = daemon.variables().into_iter();
    lines.extend(values.map(|(name, value)| environment_line(name, value)));
    lines
}

/// The mount that lets the agent reach the daemon.
fn docker_mount(account: &AgentAccount) -> Result<String, ValueError> {
    let Some(daemon) = account.rootless_daemon() else {
        return Ok(ROOTFUL_MOUNT.to_owned());
    };
    let runtime = mountable(daemon.runtime())?;
    Ok(format!("{runtime}:{runtime}"))
}

fn sidecar(node: &HostName, images: &SidecarImages) -> String {
    let template = Template::new(SIDECAR.to_owned());
    let filled = template
        .with("TAILSCALE", images.tailscale())
        .with("NODE", node.as_str())
        .with("KEY", KEY_VARIABLE)
        .with("OPERATOR", ACCOUNT_NAME)
        .with("STATE_DIRECTORY", STATE_DIRECTORY)
        .with("STATE_VOLUME", STATE_VOLUME)
        .with_fragment("PRIVILEGES", &sidecar_privileges());
    filled.0
}

/// `text` as a double-quoted YAML scalar. It holds no quote, backslash or `$`: it is rendered from
/// numbers and fixed names.
fn quoted_lines(text: &str) -> String {
    format!("\"{}\"", text.replace('\n', "\\n"))
}

fn volumes(account: &AgentAccount) -> String {
    Template::new(VOLUMES.to_owned())
        .with("STATE_VOLUME", STATE_VOLUME)
        .with_fragment("PASSWD", &quoted_lines(&account.passwd()))
        .with_fragment("GROUP", &quoted_lines(&account.groups()))
        .0
}

fn image(name: &str, tag: &ImageTag) -> String {
    format!("{name}:{tag}")
}

fn agent_text(plan: &InstallPlan, host: &HostIdentity) -> Result<String, ValueError> {
    let sources = plan.sources();
    let key = host.key();
    let reserved = match plan.controller() {
        ControllerChoice::Skip => "agent",
        ControllerChoice::Install(_) => "agent,controller",
    };
    let account = host.account();
    let filled = Template::new(AGENT.to_owned())
        .with("IMAGE", &image(AGENT_IMAGE, plan.image()))
        .with("USER", &account.service_user())
        .with_fragment("GROUP_ADD", &group_add(account))
        .with_fragment("DOCKER_ENVIRONMENT", &docker_environment(account))
        .with("DOCKER_MOUNT", &docker_mount(account)?)
        .with("HOST", plan.host().as_str())
        .with("LISTEN", LISTEN)
        .with("CHECKOUT", mountable(sources.checkout())?)
        .with("STATE", mountable(sources.state())?)
        .with("CONTROLLER", sources.controller().as_str())
        .with("RESERVED", reserved)
        .with("KEY", mountable(key.path())?)
        .with("KEY_IN_CONTAINER", KEY_IN_CONTAINER)
        .with("RUNTIME", RUNTIME_DIRECTORY)
        .with_fragment("SSH_MOUNT", &ssh_mount(sources)?);
    Ok(filled.0)
}

fn agent_document(
    plan: &InstallPlan,
    host: &HostIdentity,
    side: &str,
) -> Result<String, ValueError> {
    let head = format!("services:\n{side}{}", agent_text(plan, host)?);
    Ok(format!("{head}{}", volumes(host.account())))
}

/// The `AEGIS_AGENTS` list: the agent install installs on this host, reached by its full `MagicDNS`
/// name (the controller's tailnet), then the ones of other hosts.
fn agents_of(plan: &InstallPlan, setup: &ControllerSetup) -> Result<String, ValueError> {
    let agent = node_of(plan, &StackName::new("agent")?)?;
    let tailnet = plan.sources().controller().tailnet()?;
    let url = AgentUrl::new(format!("https://{agent}.{tailnet}:{PORT}"))?;
    let local = AgentEndpoint::new(plan.host().clone(), url);
    let others = setup.agents().into_iter();
    let entries = std::iter::once(&local)
        .chain(others)
        .map(AgentEndpoint::entry);
    Ok(entries.collect::<Vec<_>>().join(","))
}

fn controller_document(
    plan: &InstallPlan,
    setup: &ControllerSetup,
    rendering: &Rendering<'_>,
) -> Result<String, ValueError> {
    let name = StackName::new("controller")?;
    let side = sidecar(&node_of(plan, &name)?, rendering.images);
    let account = rendering.host.account();
    let filled = Template::new(CONTROLLER.to_owned())
        .with("IMAGE", &image(CONTROLLER_IMAGE, plan.image()))
        .with("USER", &account.service_user())
        .with("ENV_FILE", CONTROLLER_ENV)
        .with("TAGS", &setup.enroll_tags())
        .with("REPO", plan.sources().repo().as_str())
        .with("WORKDIR", CONTROLLER_WORKDIR)
        .with("AGENTS", &agents_of(plan, setup)?)
        .with("LISTEN", LISTEN)
        .with_fragment("OPERATORS", &operators_line(setup))
        .with_fragment("SSH_MOUNT", &ssh_mount(plan.sources())?);
    let text = filled.0;
    let head = format!("services:\n{side}{text}");
    Ok(format!("{head}{}", volumes(account)))
}

fn compose_file(directory: &str, text: String) -> Result<PlannedFile, ValueError> {
    Ok(PlannedFile {
        path: RepoPath::new(format!("{directory}/compose.yaml"))?,
        content: Content::Plain(FileText::new(text)),
        existing: Existing::Replace,
    })
}

fn node_of(plan: &InstallPlan, stack: &StackName) -> Result<HostName, ValueError> {
    HostName::new(format!("{}-aegis-{stack}", plan.host()))
}

/// What every stack of an install is rendered with: its sidecar images and the host's identity.
struct Rendering<'host> {
    images: &'host SidecarImages,
    host: &'host HostIdentity,
}

fn agent_stack(plan: &InstallPlan, rendering: &Rendering<'_>) -> Result<RenderedStack, ValueError> {
    let (images, host) = (rendering.images, rendering.host);
    let name = StackName::new("agent")?;
    let side = sidecar(&node_of(plan, &name)?, images);
    let file = compose_file("aegis/agent", agent_document(plan, host, &side)?)?;
    let identity = Identity {
        project: ProjectName::for_stack(&name)?,
        name,
        role: AegisRole::Agent,
    };
    Ok(RenderedStack {
        identity,
        files: PlannedFiles(vec![file]),
        images: images.clone(),
    })
}

fn controller_stack(
    plan: &InstallPlan,
    setup: &ControllerSetup,
    rendering: &Rendering<'_>,
) -> Result<RenderedStack, ValueError> {
    let images = rendering.images;
    let name = StackName::new("controller")?;
    let document = controller_document(plan, setup, rendering)?;
    let compose = compose_file("aegis/controller", document)?;
    let env = PlannedFile {
        path: RepoPath::new(format!("aegis/controller/{CONTROLLER_ENV}"))?,
        content: Content::Encrypted(setup.credentials().clone()),
        existing: Existing::Keep,
    };
    let identity = Identity {
        project: ProjectName::for_stack(&name)?,
        name,
        role: AegisRole::Controller,
    };
    Ok(RenderedStack {
        identity,
        files: PlannedFiles(vec![compose, env]),
        images: images.clone(),
    })
}

/// The stacks `plan` installs, whose sidecars run `images`.
///
/// # Errors
///
/// Returns a [`ValueError`] when a value derived from the plan cannot be used in a compose file.
pub fn stacks(
    plan: &InstallPlan,
    images: &SidecarImages,
    host: &HostIdentity,
) -> Result<Stacks, ValueError> {
    let rendering = Rendering { images, host };
    let mut rendered = Vec::new();
    if let ControllerChoice::Install(setup) = plan.controller() {
        rendered.push(controller_stack(plan, setup, &rendering)?);
    }
    rendered.push(agent_stack(plan, &rendering)?);
    Ok(Stacks(rendered))
}

#[cfg(test)]
mod tests {
    use super::escaped;

    #[test]
    fn a_scalar_escapes_quotes_backslashes_and_interpolation() {
        assert_eq!(escaped(r#"a"b\c$d"#), r#"a\"b\\c$$d"#);
    }
}
