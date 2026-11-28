//! The validation rules for a loaded stack: mounts, builds and encrypted secret files.

use aegis_domain::{
    Access, AegisRole, Build, DeclaredPath, DesiredState, EnvFile, FileReference, FileRole, Host,
    Hosts, Line, Location, Mount, Networking, Presence, Problem, Reach, ReferenceKind, Rejection,
    Rejections, RepoPath, Service, ServiceName, Stack, Stacks, TailnetTag, ValueError, Violation,
    Violations, VolumeName,
};

use crate::loader::unreadable;
use crate::outcome::Outcome;
use crate::sidecar::{is_sidecar_service, is_sidecar_volume};
use crate::source::RepoSource;

const COMPOSE_FILE: &str = "compose.yaml";
const POLICY_FILE: &str = "aegis.toml";

/// Tells whether a file's text is SOPS-encrypted. It checks the format only and never decrypts.
pub trait EncryptionCheck {
    /// Whether `text`, the contents of `file`, carries SOPS metadata.
    fn is_encrypted(&self, file: &RepoPath, text: &str) -> bool;
}

/// The two ports the rules need.
#[derive(Clone, Copy)]
struct Ports<'ports> {
    source: &'ports dyn RepoSource,
    check: &'ports dyn EncryptionCheck,
}

/// A stack being checked and where it lives.
struct Context<'ctx> {
    ports: Ports<'ctx>,
    stack: &'ctx Stack,
    dir: RepoPath,
}

/// A file a compose file points at.
struct Reference<'file> {
    path: &'file RepoPath,
    role: FileRole,
    presence: Presence,
}

/// The stacks that passed and the ones that did not.
struct Judged {
    kept: Stacks,
    rejected: Rejections,
}

/// Check every stack of `outcome` against the rules and move the failing ones to its rejections.
///
/// Stacks that were already rejected stay rejected, so the result lists every problem found.
#[must_use]
pub fn validate_desired_state(
    outcome: &Outcome,
    source: &dyn RepoSource,
    check: &dyn EncryptionCheck,
) -> Outcome {
    let ports = Ports { source, check };
    let state = outcome.state();
    let mut hosts = Vec::new();
    let mut rejected: Vec<Rejection> = Vec::new();
    for host in state.hosts() {
        let result = judge_host(ports, host);
        hosts.push(Host::new(host.name().clone(), result.kept));
        rejected.extend(result.rejected);
    }
    let reserved = judge(ports, &RepoPath::reserved_root(), state.reserved());
    rejected.extend(reserved.rejected);
    let validated = DesiredState::new(Hosts::new(hosts), reserved.kept);
    let earlier = outcome.rejected().iter().cloned();
    Outcome::new(validated, earlier.chain(rejected).collect())
}

fn judge_host(ports: Ports<'_>, host: &Host) -> Judged {
    let dir = RepoPath::hosts_root().listed(host.name().as_str());
    judge(ports, &dir, host.stacks())
}

fn judge(ports: Ports<'_>, parent: &RepoPath, stacks: &Stacks) -> Judged {
    let mut kept = Vec::new();
    let mut rejected = Vec::new();
    for stack in stacks {
        let dir = parent.listed(stack.name().as_str());
        match judge_stack(Context { ports, stack, dir }) {
            Ok(stack) => kept.push(stack.clone()),
            Err(rejection) => rejected.push(rejection),
        }
    }
    Judged {
        kept: Stacks::new(kept),
        rejected: Rejections::new(rejected),
    }
}

fn judge_stack(context: Context<'_>) -> Result<&Stack, Rejection> {
    let violations = stack_violations(&context);
    if violations.is_empty() {
        return Ok(context.stack);
    }
    Err(Rejection::new(context.dir, Violations::new(violations)))
}

fn stack_violations(context: &Context<'_>) -> Vec<Violation> {
    let mut found = Vec::new();
    for service in context.stack.compose().services() {
        found.extend(mount_violations(context, service));
        found.extend(build_violations(context, service));
    }
    found.extend(file_violations(context));
    found.extend(exposure_violations(context));
    found
}

/// An exposed service the compose file lacks, a node service that sets its own network, and the
/// services and volumes the sidecar would collide with.
fn exposure_violations(context: &Context<'_>) -> Vec<Violation> {
    let Some(exposed) = context.stack.policy().tailnet_service() else {
        return Vec::new();
    };
    let services = context.stack.compose().services();
    let mut found = Vec::new();
    match services.iter().find(|service| service.name() == exposed) {
        None => {
            let problem = Problem::UnknownExposedService {
                service: exposed.clone(),
            };
            found.push(context.violation(exposed.as_str(), problem));
        }
        Some(service) => found.extend(own_network(context, service)),
    }
    found.extend(tag_violations(context));
    found.extend(reserved_services(context));
    found.extend(reserved_volumes(context));
    found
}

/// A tailnet node needs at least one tag, and none of them may be an Aegis role tag.
fn tag_violations(context: &Context<'_>) -> Vec<Violation> {
    let tags = context.stack.policy().tailnet_tags();
    if tags.is_empty() {
        return vec![context.policy_violation(Problem::MissingTailnetTags)];
    }
    let reserved = tags.iter().filter(|tag| AegisRole::is_role_tag(tag));
    let problem = |tag: &TailnetTag| Problem::ReservedTailnetTag { tag: tag.clone() };
    reserved
        .map(|tag| context.policy_violation(problem(tag)))
        .collect()
}

/// A service that joins the node's network namespace and sets a network of its own.
fn own_network(context: &Context<'_>, service: &Service) -> Option<Violation> {
    let joins = matches!(context.stack.policy().reach(), Some(Reach::Raw(_)));
    let own = service.networking() == Networking::Own;
    (joins && own).then(|| {
        let problem = Problem::OwnNetworkOnNodeService {
            service: service.name().clone(),
        };
        context.violation(service.name().as_str(), problem)
    })
}

fn reserved_services(context: &Context<'_>) -> Vec<Violation> {
    let services = context.stack.compose().services().iter();
    let reserved = services.filter(|service| is_sidecar_service(service.name().as_str()));
    let violation = |service: &Service| {
        let problem = Problem::ReservedSidecarService {
            service: service.name().clone(),
        };
        context.violation(service.name().as_str(), problem)
    };
    reserved.map(violation).collect()
}

fn reserved_volumes(context: &Context<'_>) -> Vec<Violation> {
    let volumes = context.stack.compose().volumes().iter();
    let reserved = volumes.filter(|volume| is_sidecar_volume(volume.as_str()));
    let violation = |volume: &VolumeName| {
        let problem = Problem::ReservedSidecarVolume {
            volume: volume.clone(),
        };
        context.violation(volume.as_str(), problem)
    };
    reserved.map(violation).collect()
}

impl Context<'_> {
    fn policy_violation(&self, problem: Problem) -> Violation {
        let file = self.dir.listed(POLICY_FILE);
        Violation::new(Location::file(file), problem)
    }

    fn violation(&self, needle: &str, problem: Problem) -> Violation {
        let text = self.stack.compose_source().as_str();
        let file = self.dir.listed(COMPOSE_FILE);
        Violation::new(Location::file(file).at(Line::of(text, needle)), problem)
    }

    /// `relative`, a path from the compose file, resolved inside the stack directory.
    fn resolve(&self, relative: &RepoPath) -> Result<RepoPath, Violation> {
        let invalid =
            |reason: ValueError| self.violation(relative.as_str(), invalid_compose_path(&reason));
        self.dir.within(relative).map_err(invalid)
    }

    fn lookup(&self, full: &RepoPath) -> Result<bool, Violation> {
        let found = self.ports.source.contains(full);
        found.map_err(|error| unreadable(&error))
    }

    /// Whether `relative` exists in the repository.
    fn present(&self, relative: &RepoPath) -> Result<bool, Violation> {
        self.lookup(&self.resolve(relative)?)
    }
}

fn invalid_compose_path(reason: &ValueError) -> Problem {
    Problem::InvalidCompose {
        reason: reason.to_string(),
    }
}

fn mount_violations(context: &Context<'_>, service: &Service) -> Vec<Violation> {
    let mut found = Vec::new();
    for mount in service.mounts() {
        found.extend(undeclared_volume(context, service.name(), mount));
        found.extend(relative_mount(context, service.name(), mount));
    }
    found
}

fn undeclared_volume(
    context: &Context<'_>,
    service: &ServiceName,
    mount: &Mount,
) -> Option<Violation> {
    let Mount::Named { volume, .. } = mount else {
        return None;
    };
    if context
        .stack
        .compose()
        .volumes()
        .iter()
        .any(|known| known == volume)
    {
        return None;
    }
    let problem = Problem::UndeclaredVolume {
        service: service.clone(),
        volume: volume.clone(),
    };
    Some(context.violation(volume.as_str(), problem))
}

fn relative_mount(context: &Context<'_>, service: &ServiceName, mount: &Mount) -> Vec<Violation> {
    let Mount::Relative { source, access, .. } = mount else {
        return Vec::new();
    };
    let service = service.clone();
    let source_path = source.clone();
    let mut found = Vec::new();
    if *access != Access::ReadOnly {
        let problem = Problem::WritableRelativeMount {
            service: service.clone(),
            source: source_path.clone(),
        };
        found.push(context.violation(source.as_str(), problem));
    }
    let missing = Problem::MissingMountSource {
        service,
        source: source_path,
    };
    found.extend(absent(context, source, missing));
    found
}

/// A violation for `problem` when `path` is not in the repository, or when reading it fails.
fn absent(context: &Context<'_>, path: &RepoPath, problem: Problem) -> Option<Violation> {
    match context.present(path) {
        Ok(true) => None,
        Ok(false) => Some(context.violation(path.as_str(), problem)),
        Err(violation) => Some(violation),
    }
}

fn build_violations(context: &Context<'_>, service: &Service) -> Vec<Violation> {
    let Some(build) = service.source().build() else {
        return Vec::new();
    };
    let mut found = escaping_paths(context, service.name(), build);
    found.extend(missing_context(context, service.name(), build));
    found
}

/// The build context, the Dockerfile and the extra contexts that leave the stack directory.
fn escaping_paths(context: &Context<'_>, service: &ServiceName, build: &Build) -> Vec<Violation> {
    let context_path = Some(build.context()).filter(|path| path.inside_stack().is_none());
    let escaping_dockerfile = context_path.is_none() && build.dockerfile_escapes();
    let dockerfile = build.dockerfile().filter(|_| escaping_dockerfile);
    let extra = build
        .additional_contexts()
        .iter()
        .filter(|path| path.inside_stack().is_none());
    let outside = |path: &DeclaredPath| {
        let problem = Problem::BuildOutsideStack {
            service: service.clone(),
            path: path.clone(),
        };
        context.violation(path.as_str(), problem)
    };
    let paths = context_path.into_iter().chain(dockerfile).chain(extra);
    paths.map(outside).collect()
}

fn missing_context(
    context: &Context<'_>,
    service: &ServiceName,
    build: &Build,
) -> Option<Violation> {
    let inside = build.context_inside_stack()?;
    let problem = Problem::MissingBuildContext {
        service: service.clone(),
        context: inside.clone(),
    };
    absent(context, &inside, problem)
}

fn file_violations(context: &Context<'_>) -> Vec<Violation> {
    let compose = context.stack.compose();
    let mut found = Vec::new();
    let env_files = compose.services().iter().flat_map(Service::env_files);
    found.extend(env_files.filter_map(|file| secret_violation(context, &env_reference(file))));
    found.extend(implicit_env_violation(context));
    for file in compose.secret_files() {
        let reference = Reference {
            path: file.path(),
            role: FileRole::Secret,
            presence: Presence::Required,
        };
        found.extend(secret_violation(context, &reference));
    }
    found.extend(
        compose
            .referenced_files()
            .iter()
            .filter_map(|file| reference_violation(context, file)),
    );
    found
}

fn reference_violation(context: &Context<'_>, file: &FileReference) -> Option<Violation> {
    let path = file.path();
    if file.kind() != ReferenceKind::Config {
        let problem = Problem::UnvalidatedInclude { path: path.clone() };
        return Some(context.violation(path.as_str(), problem));
    }
    let problem = Problem::MissingFile {
        role: FileRole::Referenced,
        path: path.clone(),
    };
    absent(context, path, problem)
}

const fn env_reference(env_file: &EnvFile) -> Reference<'_> {
    Reference {
        path: env_file.path(),
        role: FileRole::EnvFile,
        presence: env_file.presence(),
    }
}

/// A violation when the file is missing (and required) or readable but not SOPS-encrypted.
fn secret_violation(context: &Context<'_>, reference: &Reference<'_>) -> Option<Violation> {
    let needle = reference.path.as_str();
    let full = match context.resolve(reference.path) {
        Ok(full) => full,
        Err(violation) => return Some(violation),
    };
    let present = match context.lookup(&full) {
        Ok(present) => present,
        Err(violation) => return Some(violation),
    };
    if !present {
        let problem = Problem::MissingFile {
            role: reference.role,
            path: reference.path.clone(),
        };
        return (reference.presence == Presence::Required)
            .then(|| context.violation(needle, problem));
    }
    let text = match context.ports.source.read_file(&full) {
        Ok(text) => text,
        Err(error) => return Some(unreadable(&error)),
    };
    let problem = Problem::NotEncrypted {
        path: reference.path.clone(),
    };
    (!context.ports.check.is_encrypted(&full, &text)).then(|| context.violation(needle, problem))
}

/// Compose reads a `.env` next to the compose file on its own, so it must be encrypted too unless
/// a service already lists it.
fn implicit_env_violation(context: &Context<'_>) -> Option<Violation> {
    let path = RepoPath::new(".env").ok()?;
    let listed = context
        .stack
        .compose()
        .services()
        .iter()
        .flat_map(Service::env_files)
        .any(|file| file.path().as_str().trim_start_matches("./") == ".env");
    if listed {
        return None;
    }
    let reference = Reference {
        path: &path,
        role: FileRole::EnvFile,
        presence: Presence::Optional,
    };
    secret_violation(context, &reference)
}
