//! The safe self-upgrade of the agent.
//!
//! The agent never recreates itself in the middle of a reconcile. It starts a detached helper
//! ([`Hosting::hand_off`]), and the helper runs [`Upgrade`]: bring the new stack up, wait until its
//! containers are healthy and, when they are not, put the previous images back.

use std::future::Future;
use std::time::Duration;

use aegis_domain::{ProjectName, ServiceName};

use crate::clock::Clock;
use crate::deploy::{ComposeRunner, DeployRequest};
use crate::source::Reason;

/// How long the helper waits between two health probes.
pub const PROBE_INTERVAL: Duration = Duration::from_secs(5);

/// How many probes the helper makes before it gives up: 24 probes, 5 seconds apart, are 120
/// seconds.
pub const PROBE_ATTEMPTS: u32 = 24;

/// How many probes in a row must find every container healthy.
pub const HEALTHY_STREAK: u32 = 3;

/// An image reference as Compose names it, such as `ghcr.io/jaoppb/aegis-agent:0.2.0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageReference(String);

impl ImageReference {
    /// The reference `text`.
    #[must_use]
    pub fn new<Text: Into<String>>(text: Text) -> Self {
        Self(text.into())
    }

    /// The reference as Docker takes it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The image a service of a project runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceImage {
    service: ServiceName,
    image: ImageReference,
}

impl ServiceImage {
    /// `service` runs `image`.
    #[must_use]
    pub const fn new(service: ServiceName, image: ImageReference) -> Self {
        Self { service, image }
    }

    /// The service.
    #[must_use]
    pub const fn service(&self) -> &ServiceName {
        &self.service
    }

    /// The image the service runs.
    #[must_use]
    pub const fn image(&self) -> &ImageReference {
        &self.image
    }
}

/// The images of every service of a project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Images(Vec<ServiceImage>);

impl Images {
    /// The images, one per service.
    #[must_use]
    pub const fn new(images: Vec<ServiceImage>) -> Self {
        Self(images)
    }

    /// The images.
    #[must_use]
    pub fn as_slice(&self) -> &[ServiceImage] {
        &self.0
    }
}

impl FromIterator<ServiceImage> for Images {
    fn from_iter<Source: IntoIterator<Item = ServiceImage>>(source: Source) -> Self {
        Self(source.into_iter().collect())
    }
}

/// What one probe finds in the containers of a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    /// Every container runs, none restarted and every health check passes.
    Healthy,
    /// The containers are still starting.
    Pending,
    /// A container exited, restarts or fails its health check.
    Failed(Reason),
}

/// How an upgrade ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Upgraded {
    /// The new containers are healthy.
    Healthy,
    /// The new containers were not healthy, and the previous images run again.
    RolledBack(Reason),
}

/// The containers of a Compose project, as the helper inspects and repairs them.
pub trait Containers {
    /// The image each service of `project` runs now.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when Docker cannot be asked.
    fn images(&self, project: &ProjectName) -> impl Future<Output = Result<Images, Reason>> + Send;

    /// How healthy the containers of `project` are.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when Docker cannot be asked.
    fn health(&self, project: &ProjectName) -> impl Future<Output = Result<Health, Reason>> + Send;

    /// Bring the stack of `request` up with every service on its image from `images`.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when Compose cannot be run or reports a failure.
    fn pin(
        &self,
        request: &DeployRequest,
        images: &Images,
    ) -> impl Future<Output = Result<(), Reason>> + Send;
}

/// What the agent needs to know about itself, and the way to start the helper.
pub trait Hosting {
    /// The Compose project the agent itself runs in, or `None` when it does not run in a Compose
    /// project, such as outside Docker.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when Docker cannot be asked.
    fn project(&self) -> impl Future<Output = Result<Option<ProjectName>, Reason>> + Send;

    /// Start a detached helper that upgrades the stack of `request`, and return at once. Starting
    /// it again while it runs does nothing.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when the helper cannot be started.
    fn hand_off(&self, request: &DeployRequest) -> impl Future<Output = Result<(), Reason>> + Send;
}

/// Brings a stack up, waits for it to be healthy and rolls it back when it is not.
#[derive(Debug)]
pub struct Upgrade<Compose, Boxes, Time> {
    compose: Compose,
    containers: Boxes,
    clock: Time,
}

impl<Compose, Boxes, Time> Upgrade<Compose, Boxes, Time> {
    /// An upgrade that deploys with `compose`, inspects with `containers` and waits on `clock`.
    #[must_use]
    pub const fn new(compose: Compose, containers: Boxes, clock: Time) -> Self {
        Self {
            compose,
            containers,
            clock,
        }
    }
}

impl<Compose, Boxes, Time> Upgrade<Compose, Boxes, Time>
where
    Compose: ComposeRunner + Sync,
    Boxes: Containers + Sync,
    Time: Clock + Sync,
{
    /// Upgrade the stack of `request`.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when the previous images cannot be read, or cannot be put back after
    /// a failed upgrade.
    pub async fn run(&self, request: &DeployRequest) -> Result<Upgraded, Reason> {
        let project = request.target().project();
        let before = self.containers.images(project).await?;
        let deployed = self.compose.converge(request).await;
        let verdict = match deployed {
            Ok(()) => await_healthy(&self.containers, &self.clock, project).await,
            Err(error) => Err(error.reason().clone()),
        };
        match verdict {
            Ok(()) => Ok(Upgraded::Healthy),
            Err(reason) => self
                .containers
                .pin(request, &before)
                .await
                .map(|()| Upgraded::RolledBack(reason)),
        }
    }
}

/// How many probes in a row found the containers healthy.
#[derive(Debug, Clone, Copy, Default)]
struct Streak(u32);

impl Streak {
    fn after(self, health: Health) -> Result<Self, Reason> {
        match health {
            Health::Healthy => Ok(Self(self.0.saturating_add(1))),
            Health::Pending => Ok(Self(0)),
            Health::Failed(reason) => Err(reason),
        }
    }

    const fn is_enough(self) -> bool {
        self.0 >= HEALTHY_STREAK
    }
}

/// What a watch probes, and how it waits between probes.
struct Watch<'watch, Boxes, Time> {
    containers: &'watch Boxes,
    clock: &'watch Time,
    project: &'watch ProjectName,
}

impl<Boxes: Containers + Sync, Time: Clock + Sync> Watch<'_, Boxes, Time> {
    /// One probe, and a pause before the next one unless the streak is long enough.
    async fn probe(&self, streak: Streak) -> Result<Streak, Reason> {
        let streak = streak.after(self.containers.health(self.project).await?)?;
        pause_unless(self.clock, streak).await;
        Ok(streak)
    }
}

/// Probe the containers of `project` until every one is healthy for long enough, a probe fails or
/// the attempts run out.
///
/// # Errors
///
/// Returns the [`Reason`] a probe found, or that the containers were not healthy in time.
pub async fn await_healthy<Boxes: Containers + Sync, Time: Clock + Sync>(
    containers: &Boxes,
    clock: &Time,
    project: &ProjectName,
) -> Result<(), Reason> {
    let watching = Watch {
        containers,
        clock,
        project,
    };
    let mut streak = Streak::default();
    let mut left = PROBE_ATTEMPTS;
    while !streak.is_enough() && left > 0 {
        streak = watching.probe(streak).await?;
        left = left.saturating_sub(1);
    }
    let reason = "the new containers were not healthy before the deadline";
    streak
        .is_enough()
        .then_some(())
        .ok_or_else(|| Reason::new(&reason))
}

/// Wait one probe interval, unless the streak is long enough.
async fn pause_unless<Time: Clock + Sync>(clock: &Time, streak: Streak) {
    if streak.is_enough() {
        return;
    }
    let pause = clock.timeout(PROBE_INTERVAL, std::future::pending::<()>());
    pause.await.ok();
}
