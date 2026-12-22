//! `POST /v1/enrollments`: the controller's side, which answers an agent's enrolment request, and
//! the client an agent uses to ask it.

use super::documented::{AgentCalls, BadGateway, Malformed, RateLimited};
use std::sync::Arc;

use aegis_api::version_1::{
    ENROLLMENTS_PATH, EnrollRequest, EnrollResponse, ProblemKind, SidecarVolume,
};
use aegis_application::{
    EnrollError, Enrolled, Enroller, EnrollmentRequest, Grant, Minting, SidecarEnroller,
    SidecarIdentity, StateVolume, TagError, TailnetCause,
};
use aegis_domain::{HostName, NodeLabel, StackName, TailnetTag, TailnetTags, ValueError};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};

use super::controller::mint_failed;
use super::extract::{Calling, Sent};
use super::refusal::{Refusal, malformed, tailnet_failed};
use super::server::ServeError;
use super::{Binding, ClientError};
use crate::secret_variable::SecretVariable;
use crate::tailscale::{ClientId, ClientSecret, OAuthCredentials, StackNodes, TailscaleApi};

/// What the enrolment handler works with: who answers, and how a request is bound to its caller.
pub(super) struct Gated<Enrol> {
    enroller: Enrol,
    binding: Binding,
}

/// The `POST /v1/enrollments` route: answer an agent's request with `enroller`.
///
/// `binding` first checks the request against the caller's host and the desired state. The route
/// is meant to be served behind the tag check of the controller.
pub fn enroll_routes<Enrol>(enroller: Enrol, binding: Binding) -> Router
where
    Enrol: SidecarEnroller + Send + Sync + 'static,
{
    Router::new()
        .route(ENROLLMENTS_PATH, post(enroll::<Enrol>))
        .with_state(Arc::new(Gated { enroller, binding }))
}

/// Why an enrolment did not complete. What Tailscale answered is never part of it: the kind says
/// that Tailscale failed, and the text stays out of the body.
fn refusal_of(error: &EnrollError) -> Refusal {
    match error {
        EnrollError::Tags(TagError::Empty) => malformed(&TagError::Empty),
        EnrollError::Tags(tags) => {
            Refusal::new(StatusCode::FORBIDDEN, ProblemKind::TagNotAllowed, tags)
        }
        EnrollError::Mint(failure) | EnrollError::Tailnet(failure) => {
            tailnet_failed(failure.cause())
        }
        EnrollError::Controller(_) => tailnet_failed(TailnetCause::Other),
    }
}

/// Report a failed enrolment on the controller's log, then refuse it.
fn failed(host: &HostName, request: &EnrollmentRequest, error: &EnrollError) -> Refusal {
    if let EnrollError::Mint(failure) = error {
        mint_failed(host, request, failure.cause());
    }
    refusal_of(error)
}

fn release(binding: &Binding, reserved: Option<&Minting>) {
    if let Some(minting) = reserved {
        binding.release(minting);
    }
}

const fn volume_of(volume: SidecarVolume) -> StateVolume {
    match volume {
        SidecarVolume::Empty => StateVolume::Empty,
        SidecarVolume::Populated => StateVolume::Populated,
    }
}

const fn wire_volume(volume: StateVolume) -> SidecarVolume {
    match volume {
        StateVolume::Empty => SidecarVolume::Empty,
        StateVolume::Populated => SidecarVolume::Populated,
    }
}

fn tags_of(names: &[String]) -> Result<TailnetTags, ValueError> {
    let tags = names.iter().map(TailnetTag::new);
    tags.collect::<Result<Vec<_>, _>>().map(TailnetTags::new)
}

fn request_of(request: &EnrollRequest) -> Result<EnrollmentRequest, ValueError> {
    let node = NodeLabel::new(request.hostname())?;
    let stack = StackName::new(request.stack())?;
    let tags = tags_of(request.tags())?;
    let identity = SidecarIdentity::new(stack, node);
    Ok(EnrollmentRequest::new(
        identity,
        tags,
        volume_of(request.state()),
    ))
}

fn response_of(grant: &Grant) -> EnrollResponse {
    let key = match grant.enrolled() {
        Enrolled::Minted(key) => Some(key.expose().to_owned()),
        Enrolled::AlreadyEnrolled => None,
    };
    EnrollResponse::new(grant.tailnet().as_str(), key)
}

#[utoipa::path(
    post,
    path = ENROLLMENTS_PATH,
    operation_id = "enroll",
    tag = "agent",
    request_body = EnrollRequest,
    responses(
        (status = 200, description = "The node is enrolled; a new sidecar key is in the body unless it already was.", body = EnrollResponse),
        AgentCalls, Malformed, RateLimited, BadGateway,
    ),
)]
pub(super) async fn enroll<Enrol>(
    State(gated): State<Arc<Gated<Enrol>>>,
    caller: Calling,
    sent: Sent<EnrollRequest>,
) -> Result<Json<EnrollResponse>, Refusal>
where
    Enrol: SidecarEnroller + Send + Sync + 'static,
{
    let host = gated.binding.host_of(&caller.into_inner())?;
    let request = request_of(&sent.into_inner()).map_err(|error| malformed(&error))?;
    let reserved = gated.binding.admit_enrollment(&host, &request)?;
    let grant = gated.enroller.enroll(&request).await;
    let grant = grant.map_err(|error| failed(&host, &request, &error));
    let grant = grant.inspect_err(|_| release(&gated.binding, reserved.as_ref()))?;
    Ok(Json(response_of(&grant)))
}

/// Asks the controller to enrol a node. Authentication is the agent's tailnet identity.
#[derive(Debug, Clone)]
pub struct ControllerDesk {
    client: super::ApiClient,
}

impl ControllerDesk {
    /// A desk that asks the controller `client` calls.
    #[must_use]
    pub const fn new(client: super::ApiClient) -> Self {
        Self { client }
    }
}

fn reason_of(error: &ClientError) -> aegis_application::Reason {
    match error {
        ClientError::Refused(problem) => aegis_application::Reason::new(problem),
        ClientError::Transport(_) | ClientError::TooLarge | ClientError::Undecodable => {
            aegis_application::Reason::new(&"the call failed")
        }
    }
}

fn controller_failure(error: &ClientError) -> EnrollError {
    EnrollError::Controller(reason_of(error))
}

fn grant_of(response: &EnrollResponse) -> Result<Grant, EnrollError> {
    let tailnet = aegis_domain::TailnetName::new(response.tailnet()).map_err(|_| {
        EnrollError::Controller(aegis_application::Reason::new(
            &"the controller sent an invalid tailnet name",
        ))
    })?;
    let enrolled = response.key().map_or(Enrolled::AlreadyEnrolled, |key| {
        Enrolled::Minted(aegis_application::AuthKey::new(key))
    });
    Ok(Grant::new(tailnet, enrolled))
}

impl SidecarEnroller for ControllerDesk {
    async fn enroll(&self, request: &EnrollmentRequest) -> Result<Grant, EnrollError> {
        let tags = request.tags().iter().map(ToString::to_string).collect();
        let node = request.node().as_str();
        let wire = EnrollRequest::new(node, tags, wire_volume(request.state()))
            .for_stack(request.stack().as_str());
        let answer = self.client.enroll(&wire).await;
        grant_of(&answer.map_err(|error| controller_failure(&error))?)
    }
}

impl aegis_application::NodeDeleter for ControllerDesk {
    async fn delete_node(&self, node: &NodeLabel) -> Result<(), aegis_application::Reason> {
        let deleted = self.client.delete_node(node).await;
        deleted.map_err(|error| reason_of(&error))
    }
}

/// The variable that holds the id of the Tailscale OAuth client.
pub const CLIENT_ID_VAR: &str = "AEGIS_TS_CLIENT_ID";
/// The variable that holds the secret of the Tailscale OAuth client.
pub const CLIENT_SECRET_VAR: &str = "AEGIS_TS_CLIENT_SECRET";
/// The variable that names the file that holds the id of the Tailscale OAuth client.
const CLIENT_ID_FILE_VAR: &str = "AEGIS_TS_CLIENT_ID_FILE";
/// The variable that names the file that holds the secret of the Tailscale OAuth client.
const CLIENT_SECRET_FILE_VAR: &str = "AEGIS_TS_CLIENT_SECRET_FILE";
const TAGS_VAR: &str = "AEGIS_ENROLL_TAGS";

/// The variables a controller refuses to start without, besides `AEGIS_LISTEN`.
pub const CONTROLLER_REQUIRED: [&str; 3] = [CLIENT_ID_VAR, CLIENT_SECRET_VAR, TAGS_VAR];

fn required(name: &'static str) -> Result<String, ServeError> {
    std::env::var(name).map_err(|_| ServeError::Missing(name))
}

/// The ACL tags of `AEGIS_ENROLL_TAGS`, comma-separated: the only tags a stack's node may carry.
fn allowed_tags(variable: &str) -> Result<TailnetTags, ServeError> {
    TailnetTags::parse_list(variable).map_err(|error| ServeError::Invalid {
        variable: TAGS_VAR,
        cause: error.to_string(),
    })
}

/// The Tailscale side of a controller: what mints the keys and what deletes the nodes, configured
/// from its environment, and not yet bound to a [`Binding`].
#[derive(Debug)]
pub(super) struct EnrollDesks {
    enroller: Enroller<TailscaleApi, TailscaleApi>,
    removing: StackNodes,
    api: TailscaleApi,
    allowed: TailnetTags,
}

impl EnrollDesks {
    /// What reads the approvals of the tailnet with the same OAuth client.
    pub(super) fn approvals(&self) -> aegis_application::Approvals<TailscaleApi> {
        aegis_application::Approvals::new(self.api.clone())
    }

    /// What sets the tags of the devices that differ from git, with the same OAuth client and
    /// within the same tags.
    pub(super) fn tagging(&self) -> aegis_application::Tagging<TailscaleApi> {
        aegis_application::Tagging::new(self.api.clone(), self.allowed.clone())
    }

    /// The Tailscale client that names the tailnet.
    pub(super) fn tailnet_reader(&self) -> TailscaleApi {
        self.api.clone()
    }

    /// The `POST /v1/enrollments` and `DELETE /v1/nodes/{hostname}` routes, which check each
    /// request with `binding`.
    pub(super) fn routes(self, binding: &Binding) -> Router {
        let enroll = enroll_routes(self.enroller, binding.clone());
        enroll.merge(super::node_routes(self.removing, binding.clone()))
    }
}

/// The Tailscale OAuth client is in `AEGIS_TS_CLIENT_ID` and `AEGIS_TS_CLIENT_SECRET`, or in the
/// files `AEGIS_TS_CLIENT_ID_FILE` and `AEGIS_TS_CLIENT_SECRET_FILE` name (a systemd credential), and the tags a stack's node may carry are in
/// `AEGIS_ENROLL_TAGS`.
///
/// # Errors
///
/// Returns a [`ServeError`] when a variable is missing or invalid, or the Tailscale client cannot
/// be built.
pub(super) fn enroll_desks_from_env() -> Result<EnrollDesks, ServeError> {
    let credentials = OAuthCredentials::new(
        ClientId::new(SecretVariable::new(CLIENT_ID_VAR, CLIENT_ID_FILE_VAR).in_environment()?),
        ClientSecret::new(
            SecretVariable::new(CLIENT_SECRET_VAR, CLIENT_SECRET_FILE_VAR).in_environment()?,
        ),
    );
    let allowed = allowed_tags(&required(TAGS_VAR)?)?;
    let api = TailscaleApi::new(credentials).map_err(|error| ServeError::Invalid {
        variable: CLIENT_ID_VAR,
        cause: error.to_string(),
    })?;
    let removing = api.clone().for_stack_nodes(allowed.clone());
    let enroller = Enroller::new(api.clone(), api.clone(), allowed.clone());
    Ok(EnrollDesks {
        enroller,
        removing,
        api,
        allowed,
    })
}

#[cfg(test)]
mod tests {
    use aegis_application::{Reason, TailnetError};

    use super::*;

    fn hides(error: &EnrollError) -> bool {
        let refusal = refusal_of(error);
        let problem = refusal.problem();
        let failed = problem.kind() == ProblemKind::TailnetFailed && problem.status() == 502;
        failed && !problem.detail().contains("tskey")
    }

    #[test]
    fn what_tailscale_answered_to_a_mint_never_reaches_the_body() {
        let said = TailnetError::Rejected(Reason::new(&"tskey-secret-text"));
        assert!(hides(&EnrollError::Mint(said.clone())));
        assert!(hides(&EnrollError::Tailnet(said)));
        let relayed = EnrollError::Controller(Reason::new(&"tskey-secret-text"));
        assert!(hides(&relayed));
    }

    #[test]
    fn a_tag_a_node_may_not_carry_is_forbidden_and_names_the_tag() {
        let tag = TailnetTag::new("tag:admin").unwrap();
        let refusal = refusal_of(&EnrollError::Tags(TagError::NotAllowed(tag)));
        let problem = refusal.problem();
        assert_eq!(problem.kind(), ProblemKind::TagNotAllowed);
        assert_eq!(problem.status(), 403);
        assert!(problem.detail().contains("tag:admin"));
    }

    #[test]
    fn a_node_without_a_tag_is_a_malformed_request() {
        let refusal = refusal_of(&EnrollError::Tags(TagError::Empty));
        assert_eq!(refusal.problem().kind(), ProblemKind::MalformedRequest);
        assert_eq!(refusal.problem().status(), 400);
    }
}
