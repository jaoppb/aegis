//! The rules that read the reserved `aegis/agent` and `aegis/controller` stacks against the fleet.
//!
//! The agent mounts every backup destination, and the controller's push, secret and webhook
//! settings fit together.

use aegis_domain::{
    Access, DesiredState, HostName, HostPath, Line, Location, Mount, Problem, RepoPath, SecretFile,
    Service, Setting, Stack, StackName, VariableName, VariableValue, Violation,
};

const COMPOSE_FILE: &str = "compose.yaml";
const AGENT: &str = "agent";
const CONTROLLER: &str = "controller";
const BACKUP_IMAGE: &str = "AEGIS_BACKUP_IMAGE";
const PUSH_SETTINGS: [&str; 3] = [
    "AEGIS_PUSH_URL",
    "AEGIS_PUSH_WORKDIR",
    "AEGIS_GITHUB_TOKEN_FILE",
];
const SECRET_FILES: [&str; 2] = ["AEGIS_GITHUB_TOKEN_FILE", "AEGIS_WEBHOOK_SECRET_FILE"];
const WEBHOOK_LISTEN: &str = "AEGIS_WEBHOOK_LISTEN";
const WEBHOOK_SECRETS: [&str; 2] = ["AEGIS_WEBHOOK_SECRET", "AEGIS_WEBHOOK_SECRET_FILE"];
const SECRETS_DIRECTORY: &str = "/run/secrets/";

/// A reserved stack being checked against the fleet.
struct Reserved<'ctx> {
    state: &'ctx DesiredState,
    stack: &'ctx Stack,
    dir: RepoPath,
}

/// A stack of a host that backs up.
struct Backed<'ctx> {
    host: &'ctx HostName,
    stack: &'ctx StackName,
    destination: &'ctx HostPath,
}

/// What `stack`, a stack of the reserved `aegis/` directory, gets wrong against the fleet of
/// `state`. Only `agent` and `controller` have rules.
#[must_use]
pub fn fleet_violations(state: &DesiredState, stack: &Stack) -> Vec<Violation> {
    let dir = RepoPath::reserved_root().listed(stack.name().as_str());
    let context = Reserved { state, stack, dir };
    match stack.name().as_str() {
        AGENT => agent_violations(&context),
        CONTROLLER => controller_violations(&context),
        _ => Vec::new(),
    }
}

impl Reserved<'_> {
    fn violation(&self, needle: &str, problem: Problem) -> Violation {
        let text = self.stack.compose_source().as_str();
        let file = self.dir.listed(COMPOSE_FILE);
        Violation::new(
            Location::file(file).on_line(Line::locating(text, needle)),
            problem,
        )
    }

    fn services(&self) -> impl Iterator<Item = &Service> {
        self.stack.compose().services().iter()
    }

    fn value_of(&self, name: &str) -> Option<&VariableValue> {
        let mut settings = self.services().flat_map(Service::environment);
        let found = settings.find(|setting| setting.name().as_str() == name);
        found
            .map(Setting::value)
            .filter(|value| !value.as_str().is_empty())
    }

    fn is_set(&self, name: &str) -> bool {
        self.value_of(name).is_some()
    }

    /// Whether a service reads an `env_file`, whose encrypted contents are not visible here.
    fn reads_env_file(&self) -> bool {
        self.services()
            .any(|service| !service.env_files().is_empty())
    }
}

fn backed_up(state: &DesiredState) -> Vec<Backed<'_>> {
    let hosts = state.hosts().iter();
    let stacks = hosts.flat_map(|host| host.stacks().iter().map(move |stack| (host, stack)));
    stacks
        .filter_map(|pair| backed(pair.0.name(), pair.1))
        .collect()
}

fn backed<'ctx>(host: &'ctx HostName, stack: &'ctx Stack) -> Option<Backed<'ctx>> {
    let backup = stack.policy().backup()?;
    Some(Backed {
        host,
        stack: stack.name(),
        destination: backup.destination(),
    })
}

fn agent_violations(context: &Reserved<'_>) -> Vec<Violation> {
    let backed = backed_up(context.state);
    let unmounted = backed.iter().filter(|each| !is_mounted(context, each));
    let mut found: Vec<Violation> = unmounted
        .map(|each| unmounted_destination(context, each))
        .collect();
    found.extend(missing_image(context, &backed));
    found
}

fn unmounted_destination(context: &Reserved<'_>, backed: &Backed<'_>) -> Violation {
    let problem = Problem::UnmountedBackupDestination {
        host: backed.host.clone(),
        stack: backed.stack.clone(),
        destination: backed.destination.clone(),
    };
    context.violation("volumes", problem)
}

fn missing_image(context: &Reserved<'_>, backed: &[Backed<'_>]) -> Option<Violation> {
    let first = backed.first()?;
    if context.is_set(BACKUP_IMAGE) {
        return None;
    }
    let problem = Problem::MissingBackupImage {
        host: first.host.clone(),
        stack: first.stack.clone(),
    };
    Some(context.violation("environment", problem))
}

/// Whether a service mounts the destination, or a directory above it, writable at the same path.
fn is_mounted(context: &Reserved<'_>, backed: &Backed<'_>) -> bool {
    let mut mounts = context
        .services()
        .flat_map(|service| service.mounts().iter());
    mounts.any(|mount| mounts_at_same_path(mount, backed.destination))
}

fn mounts_at_same_path(mount: &Mount, destination: &HostPath) -> bool {
    let Mount::HostPath {
        source,
        target,
        access: Access::ReadWrite,
    } = mount
    else {
        return false;
    };
    source.covers(destination) && source.as_str() == target.as_str()
}

fn controller_violations(context: &Reserved<'_>) -> Vec<Violation> {
    let mut found = push_violations(context);
    found.extend(secret_file_violations(context));
    found.extend(webhook_violation(context));
    found
}

/// The push settings are all set or none.
fn push_violations(context: &Reserved<'_>) -> Vec<Violation> {
    if !PUSH_SETTINGS.iter().any(|name| context.is_set(name)) {
        return Vec::new();
    }
    let missing = PUSH_SETTINGS.iter().filter(|name| !context.is_set(name));
    missing
        .filter_map(|name| missing_push_setting(context, name))
        .collect()
}

fn missing_push_setting(context: &Reserved<'_>, name: &str) -> Option<Violation> {
    let missing = VariableName::new(name).ok()?;
    Some(context.violation("environment", Problem::IncompletePushSettings { missing }))
}

fn secret_file_violations(context: &Reserved<'_>) -> Vec<Violation> {
    let named = SECRET_FILES
        .iter()
        .filter_map(|name| Some((*name, context.value_of(name)?)));
    let unreachable = named.filter(|pair| !is_reachable(context, pair.1.as_str()));
    unreachable
        .filter_map(|pair| unmounted_secret_file(context, pair.0, pair.1))
        .collect()
}

fn unmounted_secret_file(
    context: &Reserved<'_>,
    name: &str,
    path: &VariableValue,
) -> Option<Violation> {
    let variable = VariableName::new(name).ok()?;
    let problem = Problem::UnmountedSecretFile {
        variable,
        path: path.clone(),
    };
    Some(context.violation(name, problem))
}

/// Whether a path is below a mount target or is a declared secret under `/run/secrets`. A path
/// that interpolates a variable cannot be told and passes.
fn is_reachable(context: &Reserved<'_>, path: &str) -> bool {
    path.contains('$') || is_declared_secret(context, path) || is_below_mount(context, path)
}

fn is_declared_secret(context: &Reserved<'_>, path: &str) -> bool {
    let Some(name) = path.strip_prefix(SECRETS_DIRECTORY) else {
        return false;
    };
    let compose = context.stack.compose();
    let files = compose.secret_files().iter().map(SecretFile::name);
    let mut declared = files.chain(compose.variable_secrets().iter());
    declared.any(|secret| secret.as_str() == name)
}

fn is_below_mount(context: &Reserved<'_>, path: &str) -> bool {
    let mut mounts = context
        .services()
        .flat_map(|service| service.mounts().iter());
    mounts.any(|mount| is_below(mount.target().as_str(), path))
}

fn is_below(directory: &str, path: &str) -> bool {
    let root = directory.trim_end_matches('/');
    let rest = path.strip_prefix(root);
    rest.is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
}

/// A webhook listener needs its secret, in the environment, in a `_FILE`, or in an `env_file`.
fn webhook_violation(context: &Reserved<'_>) -> Option<Violation> {
    if !context.is_set(WEBHOOK_LISTEN) || context.reads_env_file() {
        return None;
    }
    if WEBHOOK_SECRETS.iter().any(|name| context.is_set(name)) {
        return None;
    }
    Some(context.violation(WEBHOOK_LISTEN, Problem::WebhookWithoutSecret))
}
