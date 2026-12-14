//! A [`ComposeRunner`] that adds a tailscale sidecar, and Caddy for HTTPS routes, for each tailnet
//! node of a stack.
//!
//! For each node it looks into the sidecar's state volume, asks the controller to enrol the node (a
//! key is minted only while the volume is empty), renders the override onto the volatile
//! [`SecretStore`] and merges it as one more compose file. The key reaches Compose in an environment variable, never
//! in a file or an argument, and the workspace is removed once Compose returns.

use crate::sidecar_guard;
use aegis_application::{
    ComposeError, ComposeRunner, DeployRequest, Enrolled, EnrollmentRequest, Exposure, ExtraFiles,
    Grant, KeyUse, Reason, SecretStore, SidecarEnroller, SidecarIdentity, SidecarSpec, Slot,
    StateLocation, StateProbe, TaggedNode, key_variable_of, state_volume_of,
};
use aegis_domain::{HostPath, ProjectName, Secret, SlotName, StackName, TailnetNode};

/// The ports a sidecar deploy works through.
#[derive(Debug)]
pub struct SidecarPorts<Probe, Desk, Store> {
    probe: Probe,
    desk: Desk,
    store: Store,
}

impl<Probe, Desk, Store> SidecarPorts<Probe, Desk, Store> {
    /// Look into the state volume with `probe`, enrol through `desk` and keep the override in
    /// `store`.
    #[must_use]
    pub const fn new(probe: Probe, desk: Desk, store: Store) -> Self {
        Self { probe, desk, store }
    }
}

/// Runs `runner` after adding the sidecar of the stack it deploys, when the stack exposes one.
#[derive(Debug)]
pub struct SidecarCompose<Runner, Probe, Desk, Store> {
    runner: Runner,
    ports: SidecarPorts<Probe, Desk, Store>,
}

impl<Runner, Probe, Desk, Store> SidecarCompose<Runner, Probe, Desk, Store> {
    /// Add the sidecar through `ports`, then run `runner`.
    #[must_use]
    pub const fn new(runner: Runner, ports: SidecarPorts<Probe, Desk, Store>) -> Self {
        Self { runner, ports }
    }
}

fn failure(step: &str, cause: &impl std::fmt::Display) -> ComposeError {
    ComposeError::new(Reason::new(&format!("{step}: {cause}")))
}

/// Whether the override gives the sidecar a key, which it does when one was minted.
const fn key_use(grant: &Grant) -> KeyUse {
    match grant.enrolled() {
        Enrolled::Minted(_) => KeyUse::Fresh,
        Enrolled::AlreadyEnrolled => KeyUse::Reused,
    }
}

impl<Probe, Desk, Store> SidecarPorts<Probe, Desk, Store>
where
    Probe: StateProbe + Sync,
    Desk: SidecarEnroller + Sync,
    Store: SecretStore + Sync,
{
    async fn grant(
        &self,
        request: &DeployRequest,
        asked: &TaggedNode,
    ) -> Result<Grant, ComposeError> {
        let project = request.target().project();
        let hostname = asked.node().hostname();
        let volume = state_volume_of(hostname)
            .map_err(|error| failure("cannot name the state volume", &error))?;
        let location = StateLocation::new(project.clone(), volume);
        let location = location.with_images(asked.images().clone());
        let state = self.probe.probe(&location).await;
        let state = state.map_err(|error| failure("cannot check the sidecar state", &error))?;
        let stack = StackName::new(project.stack_name())
            .map_err(|error| failure("cannot name the stack", &error))?;
        let identity = SidecarIdentity::new(stack, hostname.clone());
        let asked = EnrollmentRequest::new(identity, asked.tags().clone(), state);
        let granted = self.desk.enroll(&asked).await;
        granted.map_err(|error| failure("cannot enrol the sidecar", &error))
    }

    async fn place(&self, slot: &Slot, text: &str) -> Result<HostPath, ComposeError> {
        let placed = self.store.place(slot, &Secret::new(text)).await;
        placed.map_err(|error| failure("cannot keep the sidecar override", &error))
    }

    /// `request` with the override of `asked` merged in, and its key in the environment.
    async fn add_node(
        &self,
        request: &DeployRequest,
        asked: &TaggedNode,
    ) -> Result<DeployRequest, ComposeError> {
        let grant = self.grant(request, asked).await?;
        let spec = SidecarSpec::new(asked.node(), grant.tailnet().clone())
            .with_images(asked.images().clone());
        let rendered = spec.render(key_use(&grant));
        let hostname = asked.node().hostname();
        sidecar_guard::check(
            rendered.compose().as_str(),
            hostname,
            asked.node().tunnel_mode(),
        )
        .map_err(|error| failure("the sidecar override is outside its allowlist", &error))?;
        let slot = slot_of(request.target().project(), asked.node())?;
        let path = self.place(&slot, rendered.compose().as_str()).await?;
        let merged = with_file(request, path);
        Ok(with_minted_key(&merged, asked.node(), &grant))
    }
}

/// The slot that keeps the override of `node`.
fn slot_of(project: &ProjectName, node: &TailnetNode) -> Result<Slot, ComposeError> {
    let name = SlotName::new(format!("sidecar-{}.yaml", node.hostname()))
        .map_err(|error| failure("slot", &error))?;
    Ok(Slot::new(project.clone(), name))
}

/// `request` with the sidecar override of every node of `exposure` merged in.
async fn prepare<Probe, Desk, Store>(
    ports: &SidecarPorts<Probe, Desk, Store>,
    request: &DeployRequest,
    exposure: &Exposure,
) -> Result<DeployRequest, ComposeError>
where
    Probe: StateProbe + Sync,
    Desk: SidecarEnroller + Sync,
    Store: SecretStore + Sync,
{
    let mut ready = request.clone();
    for asked in exposure.each() {
        ready = ports.add_node(&ready, &asked).await?;
    }
    Ok(ready)
}

fn with_file(request: &DeployRequest, path: HostPath) -> DeployRequest {
    let extras = request.extras();
    let mut files = extras.files().as_slice().to_vec();
    files.push(path);
    let merged = extras.clone().with_files(ExtraFiles::new(files));
    request.clone().with_extras(merged)
}

fn with_minted_key(request: &DeployRequest, node: &TailnetNode, grant: &Grant) -> DeployRequest {
    let extras = request.extras();
    let environment = extras.environment().clone();
    let variable = key_variable_of(node.hostname());
    let environment = match grant.enrolled() {
        Enrolled::Minted(key) => environment.with_variable(&variable, key.expose()),
        Enrolled::AlreadyEnrolled => environment,
    };
    let merged = extras.clone().with_environment(environment);
    request.clone().with_extras(merged)
}

impl<Runner, Probe, Desk, Store> SidecarCompose<Runner, Probe, Desk, Store>
where
    Runner: ComposeRunner + Sync,
    Probe: StateProbe + Sync,
    Desk: SidecarEnroller + Sync,
    Store: SecretStore + Sync,
{
    async fn expose(
        &self,
        request: &DeployRequest,
        exposure: &Exposure,
    ) -> Result<(), ComposeError> {
        let prepared = prepare(&self.ports, request, exposure).await;
        let outcome = match &prepared {
            Ok(ready) => self.runner.converge(ready).await,
            Err(error) => Err(error.clone()),
        };
        let removed = self.ports.store.discard(request.target().project()).await;
        outcome?;
        removed.map_err(|error| failure("cannot remove the sidecar override", &error))
    }
}

impl<Runner, Probe, Desk, Store> ComposeRunner for SidecarCompose<Runner, Probe, Desk, Store>
where
    Runner: ComposeRunner + Sync,
    Probe: StateProbe + Sync,
    Desk: SidecarEnroller + Sync,
    Store: SecretStore + Sync,
{
    async fn converge(&self, request: &DeployRequest) -> Result<(), ComposeError> {
        match request.target().exposure() {
            Some(exposure) => self.expose(request, exposure).await,
            None => self.runner.converge(request).await,
        }
    }
}
