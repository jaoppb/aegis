//! Binds the requests of an agent to the host it serves and to what the desired state says that
//! host runs.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Instant;

use aegis_api::version_1::{ProblemKind, RefusalReason};
use aegis_application::{
    Caller, EnrollmentRequest, Event, Events, Exceeded, Goal, Minting, Misplaced, StateVolume,
    TailnetCause, TailnetEvent, check_enrollment, knows_stack, node_count, purges_node,
};
use aegis_domain::{DesiredState, HostName, NodeLabel, StackName};
use axum::http::StatusCode;

use super::Shared;
use super::vigil::Who;
use crate::api::refusal::Refusal;
use crate::logging::Tracing;

/// The controller's way of binding a request to its caller: shared with the routes of the sidecar
/// enrolment and of the node deletion, which are built beside the [`super::Hub`].
#[derive(Debug, Clone)]
pub struct Binding {
    shared: Arc<Shared>,
}

impl Binding {
    pub(super) const fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }

    /// The host the calling agent serves: its name on the tailnet, which must be a host the
    /// controller has an agent for.
    pub(in crate::api) fn host_of(&self, caller: &Caller) -> Result<HostName, Refusal> {
        self.shared.host_of(caller)
    }

    /// Let `request` of the agent of `host` through when the desired state places its stack on
    /// the host, and the key limits allow a mint. The refusals are remembered for the status. Answers the key
    /// reserved for a mint, if any.
    pub(in crate::api) fn admit_enrollment(
        &self,
        host: &HostName,
        request: &EnrollmentRequest,
    ) -> Result<Option<Minting>, Refusal> {
        let stack = request.stack();
        let judged = self.with_goal(|goal| judge(goal, host, request))?;
        let who = Who::new(host, judged.known.as_ref());
        judged
            .checked
            .map_err(|misplaced| self.misplaced(who, misplaced))?;
        match request.state() {
            StateVolume::Empty => {
                let minting = minting_of(host, stack, judged.nodes);
                self.reserve(who, minting.clone()).map(|()| Some(minting))
            }
            StateVolume::Populated => Ok(None),
        }
    }

    /// Say on the controller's log why the mint for the node of `request` failed: the host, stack,
    /// node and the closed cause, never what Tailscale answered.
    pub(in crate::api) fn mint_failed(
        &self,
        host: &HostName,
        request: &EnrollmentRequest,
        cause: TailnetCause,
    ) {
        Tracing.record(&Event::Tailnet(TailnetEvent::MintFailed {
            host: host.clone(),
            stack: request.stack().clone(),
            node: request.node().clone(),
            cause,
        }));
    }

    /// Say why deleting the node `node` of `host` failed.
    pub(in crate::api) fn purge_failed(
        &self,
        host: &HostName,
        node: &NodeLabel,
        cause: TailnetCause,
    ) {
        Tracing.record(&Event::Tailnet(TailnetEvent::PurgeFailed {
            host: host.clone(),
            node: node.clone(),
            cause,
        }));
    }

    /// Take back the key reserved for `minting`: Tailscale refused the mint, so the failure must
    /// not use up the allowance of the retry that follows the fix.
    pub(in crate::api) fn release(&self, minting: &Minting) {
        self.shared.vigil().limiter().release(minting);
    }

    /// Let the agent of `host` delete the node `node` when the desired state marks a stack of
    /// that host purged with a node of that hostname, and no other or
    /// rejected stack still holds the name (see [`purges_node`]).
    pub(in crate::api) fn admit_deletion(
        &self,
        host: &HostName,
        node: &NodeLabel,
    ) -> Result<(), Refusal> {
        let purged = self.with_goal(|goal| purges_node(goal.outcome(), host, node))?;
        purged.then_some(()).ok_or_else(|| self.not_purged(host))
    }

    fn with_goal<Answer>(&self, ask: impl FnOnce(&Goal) -> Answer) -> Result<Answer, Refusal> {
        let book = self.shared.book();
        let answer = book.fleet.goal().map(ask).ok_or_else(unloaded);
        drop(book);
        answer
    }

    fn reserve(&self, who: Who<'_>, minting: Minting) -> Result<(), Refusal> {
        let reserved = self
            .shared
            .vigil()
            .limiter()
            .reserve(minting, Instant::now());
        reserved.map_err(|exceeded| self.exceeded(who, &exceeded))
    }

    fn exceeded(&self, who: Who<'_>, exceeded: &Exceeded) -> Refusal {
        self.note(who, RefusalReason::RateLimited);
        Refusal::new(
            StatusCode::TOO_MANY_REQUESTS,
            ProblemKind::RateLimited,
            exceeded,
        )
        .retry_after(exceeded.retry_after())
    }

    fn misplaced(&self, who: Who<'_>, misplaced: Misplaced) -> Refusal {
        let (reason, kind) = match misplaced {
            Misplaced::NotPlaced => (RefusalReason::NotPlaced, ProblemKind::NotPlaced),
            Misplaced::WrongTags => (RefusalReason::WrongTags, ProblemKind::WrongTags),
        };
        self.note(who, reason);
        Refusal::new(StatusCode::FORBIDDEN, kind, &misplaced)
    }

    fn not_purged(&self, host: &HostName) -> Refusal {
        self.note(Who::new(host, None), RefusalReason::NotPurged);
        Refusal::new(
            StatusCode::FORBIDDEN,
            ProblemKind::NotPurged,
            &"the desired state does not let this host delete that node",
        )
    }

    fn note(&self, who: Who<'_>, reason: RefusalReason) {
        self.shared.vigil().refuse(who, reason);
    }
}

fn minting_of(host: &HostName, stack: &StackName, nodes: NonZeroU32) -> Minting {
    Minting::new(host.clone(), stack.clone()).across(nodes)
}

/// What the desired state says of a request for a node: the stack when the host has it at all, and
/// whether the request matches it.
struct Judged {
    known: Option<StackName>,
    nodes: NonZeroU32,
    checked: Result<(), Misplaced>,
}

fn judge(goal: &Goal, host: &HostName, request: &EnrollmentRequest) -> Judged {
    let state = state_of(goal);
    Judged {
        known: knows_stack(state, host, request.stack()).then(|| request.stack().clone()),
        nodes: node_count(state, host, request.stack()),
        checked: check_enrollment(state, host, request),
    }
}

const fn state_of(goal: &Goal) -> &DesiredState {
    goal.outcome().state()
}

fn unloaded() -> Refusal {
    Refusal::new(
        StatusCode::SERVICE_UNAVAILABLE,
        ProblemKind::NotReady,
        &"no commit has loaded yet",
    )
}
