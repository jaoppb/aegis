//! `DELETE /v1/nodes/{hostname}`: the controller's side, which removes the tailnet node of a
//! purged stack, and the agent's [`NodeDeleter`] that asks for it. The agent holds no Tailscale
//! credentials: the controller does the call.

use super::documented::{AgentCalls, BadGateway, Conflict, Malformed};
use std::sync::Arc;

use aegis_api::version_1::{NODE_PATH, ProblemKind};
use aegis_application::TailnetError;
use aegis_domain::{HostName, NodeLabel};
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::delete;

use super::Binding;
use super::extract::{Calling, Named};
use super::refusal::{Refusal, malformed, tailnet_failed};
use crate::tailscale::StackNodes;

/// What the deletion handler works with: what deletes the node, and how a request is bound to its
/// caller.
pub(super) struct Removal {
    remover: StackNodes,
    binding: Binding,
}

/// The `DELETE /v1/nodes/{hostname}` route: delete the stack node with `remover`.
///
/// `remover` refuses any device a stack may not own, and `binding` first checks that the desired
/// state marks a stack of the caller's host purged for that node and no other or rejected stack
/// still holds the name. The route is meant to be served behind the tag check of the controller.
pub fn node_routes(remover: StackNodes, binding: Binding) -> Router {
    Router::new()
        .route(NODE_PATH, delete(remove))
        .with_state(Arc::new(Removal { remover, binding }))
}

/// What a removal that failed comes to. A node that is not there is as deleted as one that just
/// was, so the agent of any version reads the answer as done. What Tailscale answered is never
/// part of a refusal.
fn unsettled(error: &TailnetError) -> Result<StatusCode, Refusal> {
    match error {
        TailnetError::NoSuchDevice => Ok(StatusCode::NO_CONTENT),
        TailnetError::AmbiguousHostname => Err(Refusal::new(
            StatusCode::CONFLICT,
            ProblemKind::AmbiguousNode,
            &"the hostname matches several nodes, so none was deleted",
        )),
        TailnetError::InsecureBase
        | TailnetError::Refused(_)
        | TailnetError::Rejected(_)
        | TailnetError::Unavailable(_) => Err(tailnet_failed(error.cause())),
    }
}

/// Say on the controller's log why a removal failed, when Tailscale was the cause.
fn report(binding: &Binding, host: &HostName, label: &NodeLabel, error: &TailnetError) {
    match error {
        TailnetError::NoSuchDevice | TailnetError::AmbiguousHostname => {}
        failure => binding.purge_failed(host, label, failure.cause()),
    }
}

fn label_of(hostname: &str) -> Result<NodeLabel, Refusal> {
    NodeLabel::new(hostname).map_err(|error| malformed(&error))
}

fn device_of(label: &NodeLabel) -> Result<HostName, Refusal> {
    HostName::new(label.as_str()).map_err(|error| malformed(&error))
}

#[utoipa::path(
    delete,
    path = NODE_PATH,
    operation_id = "delete_node",
    tag = "agent",
    params(("hostname" = String, Path, description = "The tailnet hostname of the node.")),
    responses(
        (status = 204, description = "The node is deleted, or was already gone."),
        AgentCalls, Malformed, Conflict, BadGateway,
    ),
)]
pub(super) async fn remove(
    State(removal): State<Arc<Removal>>,
    caller: Calling,
    hostname: Named<String>,
) -> Result<StatusCode, Refusal> {
    let host = removal.binding.host_of(&caller.into_inner())?;
    let label = label_of(&hostname.into_inner())?;
    removal.binding.admit_deletion(&host, &label)?;
    let device = device_of(&label)?;
    let outcome = removal.remover.remove(&device).await;
    let failure = outcome.as_ref().err();
    failure.inspect(|error| report(&removal.binding, &host, &label, error));
    outcome.map_or_else(|error| unsettled(&error), |()| Ok(StatusCode::NO_CONTENT))
}

#[cfg(test)]
mod tests {
    use aegis_application::Reason;

    use super::*;

    #[test]
    fn a_node_that_is_already_gone_counts_as_deleted() {
        let gone = unsettled(&TailnetError::NoSuchDevice).unwrap();
        assert_eq!(gone, StatusCode::NO_CONTENT);
    }

    fn hides(failure: &TailnetError) -> bool {
        let refusal = unsettled(failure).unwrap_err();
        let problem = refusal.problem();
        let failed = problem.kind() != ProblemKind::AmbiguousNode && problem.status() == 502;
        failed && !problem.detail().contains("tskey")
    }

    #[test]
    fn what_tailscale_answered_never_reaches_the_body() {
        let said = Reason::new(&"tskey-secret-text");
        assert!(hides(&TailnetError::Rejected(said.clone())));
        assert!(hides(&TailnetError::Unavailable(said)));
    }

    #[test]
    fn several_nodes_of_one_name_are_a_conflict() {
        let refusal = unsettled(&TailnetError::AmbiguousHostname).unwrap_err();
        assert_eq!(refusal.problem().kind(), ProblemKind::AmbiguousNode);
        assert_eq!(refusal.problem().status(), 409);
    }
}
