//! The upgrade over fake ports: what is deployed, what is probed and what is put back.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aegis_application::{
    BuiltServices, Clock, ComposeError, ComposeRunner, Containers, DeployRequest, Elapsed, Health,
    ImageReference, Images, PROBE_ATTEMPTS, PROBE_INTERVAL, Reason, ServiceImage, Target, Upgrade,
    Upgraded,
};
use aegis_domain::{CommitSha, ProjectName, RepoPath, ServiceName, StackName};

/// A clock that never waits: every deadline has passed at once.
#[cfg(test)]
struct Instant;

#[cfg(test)]
impl Clock for Instant {
    fn timeout<Work>(
        &self,
        _limit: Duration,
        _work: Work,
    ) -> impl Future<Output = Result<Work::Output, Elapsed>> + Send
    where
        Work: Future + Send,
        Work::Output: Send,
    {
        std::future::ready(Err(Elapsed))
    }
}

/// What a compose runner does.
#[cfg(test)]
#[derive(Clone, Copy)]
enum Deploy {
    Succeeds,
    Fails,
}

/// A compose runner that may fail.
#[cfg(test)]
struct Compose(Deploy);

#[cfg(test)]
impl ComposeRunner for Compose {
    fn converge(
        &self,
        _request: &DeployRequest,
    ) -> impl Future<Output = Result<(), ComposeError>> + Send {
        std::future::ready(match self.0 {
            Deploy::Succeeds => Ok(()),
            Deploy::Fails => Err(ComposeError::new(Reason::new(&"compose broke"))),
        })
    }
}

/// Containers that run `before`, answer the probes of `health` in order (the last one forever)
/// and record what was pinned.
#[cfg(test)]
struct Boxes {
    before: Images,
    health: Mutex<VecDeque<Health>>,
    pinned: Pinned,
}

/// The next answer: the last one stays.
#[cfg(test)]
fn next(queue: &mut VecDeque<Health>) -> Health {
    let last = queue.len() <= 1;
    let taken = if last {
        queue.front().cloned()
    } else {
        queue.pop_front()
    };
    taken.unwrap_or(Health::Pending)
}

#[cfg(test)]
impl Containers for Boxes {
    fn images(
        &self,
        _project: &ProjectName,
    ) -> impl Future<Output = Result<Images, Reason>> + Send {
        std::future::ready(Ok(self.before.clone()))
    }

    fn health(
        &self,
        _project: &ProjectName,
    ) -> impl Future<Output = Result<Health, Reason>> + Send {
        let answer = next(&mut self.health.lock().unwrap());
        std::future::ready(Ok(answer))
    }

    fn pin(
        &self,
        _request: &DeployRequest,
        images: &Images,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        self.pinned.lock().unwrap().push(images.clone());
        std::future::ready(Ok(()))
    }
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn request() -> DeployRequest {
    let stack = StackName::new("agent").unwrap();
    let target = Target::new(
        ProjectName::for_stack(&stack).unwrap(),
        RepoPath::new("aegis/agent").unwrap(),
    );
    DeployRequest::new(
        target,
        CommitSha::new("abcdef1").unwrap(),
        BuiltServices::default(),
    )
}

#[cfg(test)]
fn images(tag: &str) -> Images {
    let service = ServiceName::new("agent").unwrap();
    let image = ImageReference::new(format!("ghcr.io/jaoppb/aegis-agent:{tag}"));
    Images::new(vec![ServiceImage::new(service, image)])
}

#[cfg(test)]
fn upgrade(deploy: Deploy, health: Vec<Health>) -> (Upgrade<Compose, Boxes, Instant>, Pinned) {
    let pinned = Pinned::default();
    let boxes = Boxes {
        before: images("0.1.0"),
        health: Mutex::new(health.into()),
        pinned: Arc::clone(&pinned),
    };
    let compose = Compose(deploy);
    (Upgrade::new(compose, boxes, Instant), pinned)
}

/// What the fake pinned, shared with the test.
#[cfg(test)]
type Pinned = Arc<Mutex<Vec<Images>>>;

#[test]
fn an_upgrade_whose_containers_stay_healthy_is_kept() {
    let (upgrade, pinned) = upgrade(Deploy::Succeeds, vec![Health::Pending, Health::Healthy]);
    let outcome = block_on(upgrade.run(&request())).unwrap();
    assert_eq!(outcome, Upgraded::Healthy);
    assert!(pinned.lock().unwrap().is_empty());
}

#[test]
fn a_failing_container_puts_the_previous_images_back() {
    let failed = Health::Failed(Reason::new(&"agent is restarting"));
    let (upgrade, pinned) = upgrade(Deploy::Succeeds, vec![Health::Pending, failed]);
    let outcome = block_on(upgrade.run(&request())).unwrap();
    let reason = Reason::new(&"agent is restarting");
    assert_eq!(outcome, Upgraded::RolledBack(reason));
    assert_eq!(*pinned.lock().unwrap(), vec![images("0.1.0")]);
}

#[test]
fn containers_that_never_become_healthy_are_rolled_back_at_the_deadline() {
    let (upgrade, pinned) = upgrade(Deploy::Succeeds, vec![Health::Pending]);
    let outcome = block_on(upgrade.run(&request())).unwrap();
    assert!(matches!(outcome, Upgraded::RolledBack(_)));
    assert_eq!(pinned.lock().unwrap().len(), 1);
}

#[test]
fn a_compose_failure_is_rolled_back_without_probing() {
    let (upgrade, pinned) = upgrade(Deploy::Fails, vec![Health::Healthy]);
    let outcome = block_on(upgrade.run(&request())).unwrap();
    assert_eq!(outcome, Upgraded::RolledBack(Reason::new(&"compose broke")));
    assert_eq!(*pinned.lock().unwrap(), vec![images("0.1.0")]);
}

#[test]
fn two_healthy_probes_followed_by_a_pending_one_do_not_make_a_streak() {
    let flapping = vec![Health::Healthy, Health::Healthy, Health::Pending];
    let (upgrade, pinned) = upgrade(Deploy::Succeeds, flapping);
    let outcome = block_on(upgrade.run(&request())).unwrap();
    assert!(matches!(outcome, Upgraded::RolledBack(_)));
    assert_eq!(pinned.lock().unwrap().len(), 1);
}

#[test]
fn the_deadline_is_a_hundred_and_twenty_seconds_of_probes() {
    assert_eq!(PROBE_INTERVAL * PROBE_ATTEMPTS, Duration::from_secs(120));
}
