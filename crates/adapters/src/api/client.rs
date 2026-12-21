//! The client side of the `/v1` API.

use aegis_api::version_1::{
    ArchiveListing, ControllerStatus, ENROLLMENTS_PATH, EVENTS_QUERY, EnrollRequest,
    EnrollResponse, FLEET_PATH, HEALTH_PATH, Health, MARKERS_PATH, MAX_REPLY_BYTES, MarkerListing,
    NODE_GONE, Problem, ProblemKind, RECONCILIATIONS_PATH, ReconcileRequest, Restoration,
    SYNCS_PATH, StatusReport, SyncRequest, SyncResponse, UPDATES_PATH, UpdatesStatus, WAIT_HEADER,
    host_marker_path, host_markers_path, host_status_path, host_syncs_path, marker_path, node_path,
};
use std::time::Duration;

use reqwest::{Response, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;

use aegis_domain::{HostName, NodeLabel, ProjectName};

use super::volume_route::VolumeRoute;
use crate::http::BaseUrl;

/// How long a reconcile may take: pulling images and starting stacks takes far longer than the
/// default request timeout.
const RECONCILE_TIMEOUT: Duration = Duration::from_secs(600);

/// How long a sync may take: the controller waits for every agent, and each may take as long as a
/// reconcile, plus the time to fetch the repository.
const SYNC_TIMEOUT: Duration = Duration::from_mins(11);

/// How long a restore or the download of an archive may take: the volume can be large.
const TRANSFER_TIMEOUT: Duration = Duration::from_hours(4);

/// The most bytes of a refusal that are read: a problem body is far smaller.
const MAX_PROBLEM_BYTES: usize = 16 * 1024;

/// The most bytes that are kept of the plain-text reason of a server older than 0.4.0.
const MAX_REASON_BYTES: usize = 1024;

/// A call to the API failed.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The request could not be made or the answer could not be read.
    #[error("the request failed: {0}")]
    Transport(#[from] reqwest::Error),
    /// The server refused the request, for example because the caller lacks the ACL tag, and
    /// said why in a problem that holds no secrets. A server older than 0.4.0 answers plain text
    /// or nothing, which is kept as the detail of a [`ProblemKind::Unknown`] problem.
    #[error("the server answered {0}")]
    Refused(Problem),
    /// The answer is larger than the client reads, so it was dropped unread.
    #[error("the answer is larger than {MAX_REPLY_BYTES} bytes")]
    TooLarge,
    /// The answer is not the JSON that was expected.
    #[error("the answer cannot be read")]
    Undecodable,
}

impl ClientError {
    /// The status the server refused the request with, when it answered at all.
    #[must_use]
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            Self::Refused(problem) => StatusCode::from_u16(problem.status()).ok(),
            Self::Transport(_) | Self::TooLarge | Self::Undecodable => None,
        }
    }
}

/// Calls a controller or an agent. Authentication is the caller's tailnet identity, so the client
/// carries no credentials.
#[derive(Debug, Clone)]
pub struct ApiClient {
    http: reqwest::Client,
    base: BaseUrl,
}

impl ApiClient {
    /// A client for the server at `base`.
    ///
    /// # Errors
    ///
    /// Returns a [`ClientError`] when the HTTP client cannot be built.
    pub fn new(base: BaseUrl) -> Result<Self, ClientError> {
        let http = BaseUrl::client()?;
        Ok(Self { http, base })
    }

    /// Ask the server for what it reports.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`].
    pub async fn controller_status(&self) -> Result<ControllerStatus, ClientError> {
        let response = BaseUrl::send(self.http.get(self.base.join(FLEET_PATH))).await?;
        Ok(explained(response).await?.json().await?)
    }

    /// Like [`ApiClient::controller_status`], with the newest `events` events of each host.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`].
    pub async fn controller_status_with(
        &self,
        events: usize,
    ) -> Result<ControllerStatus, ClientError> {
        let path = format!("{FLEET_PATH}?{EVENTS_QUERY}={events}");
        let response = BaseUrl::send(self.http.get(self.base.join(&path))).await?;
        Ok(explained(response).await?.json().await?)
    }

    /// Ask an agent for the commits it rolled back and will not try again.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`].
    pub async fn markers(&self) -> Result<MarkerListing, ClientError> {
        let response = BaseUrl::send(self.http.get(self.base.join(MARKERS_PATH))).await?;
        Ok(explained(response).await?.json().await?)
    }

    /// Tell an agent to forget the marker of `project`.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`]; the agent answers `404` for a project without a marker.
    pub async fn clear_marker(&self, project: &ProjectName) -> Result<(), ClientError> {
        let url = self.base.join(&marker_path(project.as_str()));
        explained(BaseUrl::send(self.http.delete(url)).await?)
            .await
            .map(drop)
    }

    /// Ask the controller for the markers of the agent of `host`.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`]; the controller answers `404` for a host without an
    /// agent and `502` when the agent cannot be reached.
    pub async fn host_markers(&self, host: &HostName) -> Result<MarkerListing, ClientError> {
        let url = self.base.join(&host_markers_path(host.as_str()));
        let response = BaseUrl::send(self.http.get(url)).await?;
        Ok(explained(response).await?.json().await?)
    }

    /// Ask the controller to clear the marker of `project` on `host`.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::host_markers`], and `404` for a project without a marker.
    pub async fn clear_host_marker(
        &self,
        host: &HostName,
        project: &ProjectName,
    ) -> Result<(), ClientError> {
        let url = self
            .base
            .join(&host_marker_path(host.as_str(), project.as_str()));
        explained(BaseUrl::send(self.http.delete(url)).await?)
            .await
            .map(drop)
    }

    /// Ask the controller what its last look at the registries found.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`]; the controller answers `403` to a caller that is no
    /// operator.
    pub async fn updates(&self) -> Result<UpdatesStatus, ClientError> {
        let response = BaseUrl::send(self.http.get(self.base.join(UPDATES_PATH))).await?;
        Ok(explained(response).await?.json().await?)
    }

    /// Ask the server for its health.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Refused`] when the server refuses the caller, and
    /// [`ClientError::Transport`] when the call or the answer fails.
    pub async fn health(&self) -> Result<Health, ClientError> {
        let response = BaseUrl::send(self.http.get(self.base.join(HEALTH_PATH))).await?;
        Ok(explained(response).await?.json().await?)
    }

    /// Tell an agent to converge its host to `request`'s commit, and read what it did. The answer
    /// is read up to [`MAX_REPLY_BYTES`], and no more is kept.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`], and [`ClientError::TooLarge`] for an answer beyond the
    /// cap.
    pub async fn reconcile(&self, request: &ReconcileRequest) -> Result<StatusReport, ClientError> {
        let call = self
            .http
            .post(self.base.join(RECONCILIATIONS_PATH))
            .json(request);
        let response = explained(BaseUrl::send(call.timeout(RECONCILE_TIMEOUT)).await?).await?;
        capped_json(response).await
    }

    /// Ask the controller to sync `host`, or every host when `host` is `None`, now, and wait for
    /// what the agents did.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`]; the controller answers `409` when no commit has loaded
    /// and `502` when the repository cannot be fetched.
    pub async fn sync(
        &self,
        host: Option<&HostName>,
        request: &SyncRequest,
    ) -> Result<SyncResponse, ClientError> {
        let path = host.map_or_else(
            || SYNCS_PATH.to_owned(),
            |name| host_syncs_path(name.as_str()),
        );
        let call = self.http.post(self.base.join(&path)).json(request);
        let response = explained(BaseUrl::send(call.timeout(SYNC_TIMEOUT)).await?).await?;
        Ok(response.json().await?)
    }

    /// Send the controller what an agent did.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`].
    pub async fn report_status(&self, report: &StatusReport) -> Result<(), ClientError> {
        let url = self.base.join(&host_status_path(report.host()));
        explained(BaseUrl::send(self.http.put(url).json(report)).await?)
            .await
            .map(drop)
    }

    /// Ask the controller to enrol the node of `request`.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`].
    pub async fn enroll(&self, request: &EnrollRequest) -> Result<EnrollResponse, ClientError> {
        let response = self.post(ENROLLMENTS_PATH, request).await?;
        Ok(response.json().await?)
    }

    /// Ask the controller to delete the tailnet node `hostname`. A node that does not exist
    /// counts as deleted: the controller answers `204` for it, and one older than 0.4.0 a `404`
    /// with a text of its own. Any other `404` is a refusal.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`].
    pub async fn delete_node(&self, hostname: &NodeLabel) -> Result<(), ClientError> {
        let url = self.base.join(&node_path(hostname.as_str()));
        let response = BaseUrl::send(self.http.delete(url)).await?;
        match response.status() {
            StatusCode::NOT_FOUND => gone(response).await,
            _ => explained(response).await.map(drop),
        }
    }

    /// List the archives of a volume, newest first, and say whether the volume holds data.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`].
    pub async fn archives(&self, route: &VolumeRoute) -> Result<ArchiveListing, ClientError> {
        let response = BaseUrl::send(self.http.get(self.base.join(&route.archives()))).await?;
        Ok(explained(response).await?.json().await?)
    }

    /// Start the download of the archive `name` of a volume, still encrypted; the caller reads the
    /// body in chunks.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::archives`].
    pub async fn archive(&self, route: &VolumeRoute, name: &str) -> Result<Response, ClientError> {
        let call = self.http.get(self.base.join(&route.archive(name)));
        explained(BaseUrl::send(call.timeout(TRANSFER_TIMEOUT)).await?).await
    }

    /// Restore a volume from the plain archive in `upload` and say how it went.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::archives`].
    pub async fn restore(
        &self,
        route: &VolumeRoute,
        upload: Upload,
    ) -> Result<Restoration, ClientError> {
        let call = self.http.post(self.base.join(&route.restorations()));
        let call = call.header(WAIT_HEADER, upload.wait_seconds.to_string());
        let call = call.body(upload.body).timeout(TRANSFER_TIMEOUT);
        let response = explained(BaseUrl::send(call).await?).await?;
        capped_json(response).await
    }

    async fn post<Body: Serialize + Sync>(
        &self,
        path: &str,
        body: &Body,
    ) -> Result<Response, ClientError> {
        let call = self.http.post(self.base.join(path)).json(body);
        explained(BaseUrl::send(call).await?).await
    }
}

/// The JSON of `response`, read up to [`MAX_REPLY_BYTES`]: a body that announces more, or turns out
/// to hold more while it streams, is abandoned without being buffered whole.
async fn capped_json<Body: DeserializeOwned>(mut response: Response) -> Result<Body, ClientError> {
    let announced = response.content_length().unwrap_or(0);
    let cap = u64::try_from(MAX_REPLY_BYTES).unwrap_or(u64::MAX);
    if announced > cap {
        return Err(ClientError::TooLarge);
    }
    let mut body: Vec<u8> = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        keep(&mut body, &chunk)?;
    }
    serde_json::from_slice(&body).map_err(|_| ClientError::Undecodable)
}

/// Add `chunk` to `body`, unless that makes it larger than [`MAX_REPLY_BYTES`].
fn keep(body: &mut Vec<u8>, chunk: &[u8]) -> Result<(), ClientError> {
    let size = body.len().saturating_add(chunk.len());
    (size <= MAX_REPLY_BYTES)
        .then_some(())
        .ok_or(ClientError::TooLarge)?;
    body.extend_from_slice(chunk);
    Ok(())
}

/// A `404` answer about a node: success when a controller older than 0.4.0 says the node is not
/// there, a refusal otherwise.
async fn gone(response: Response) -> Result<(), ClientError> {
    let status = response.status();
    let body = refusal_bytes(response).await;
    if body == NODE_GONE.as_bytes() {
        return Ok(());
    }
    Err(ClientError::Refused(problem_of(status, &body)))
}

/// The archive of a volume as it is uploaded to be restored, and how long the restored stack may
/// take to be healthy.
#[derive(Debug)]
pub struct Upload {
    body: reqwest::Body,
    wait_seconds: u64,
}

impl Upload {
    /// Upload `body`, then wait `wait_seconds` for the stack to be healthy.
    #[must_use]
    pub const fn new(body: reqwest::Body, wait_seconds: u64) -> Self {
        Self { body, wait_seconds }
    }
}

/// `response`, or the refusal with the problem it gave.
async fn explained(response: Response) -> Result<Response, ClientError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = refusal_bytes(response).await;
    Err(ClientError::Refused(problem_of(status, &body)))
}

/// The next chunk of `response`, unless the answer ended, failed or `body` would grow beyond
/// [`MAX_PROBLEM_BYTES`] with it.
async fn next_within(response: &mut Response, body: &[u8]) -> Option<Vec<u8>> {
    let chunk = response.chunk().await.ok().flatten()?;
    let size = body.len().saturating_add(chunk.len());
    (size <= MAX_PROBLEM_BYTES).then(|| chunk.to_vec())
}

/// The body of a refusal, whole unless it is larger than a problem ever is.
async fn refusal_bytes(mut response: Response) -> Vec<u8> {
    let mut body: Vec<u8> = Vec::new();
    while let Some(chunk) = next_within(&mut response, &body).await {
        body.extend_from_slice(&chunk);
    }
    body
}

/// The phrase of `status`, the title of a problem a server did not give one for.
fn title_of(status: StatusCode) -> &'static str {
    status.canonical_reason().unwrap_or_default()
}

/// The problem a refusal answered with `status` holds in `body`. The status is the one of the
/// answer, whatever the body says. A body that is no problem, which is what a server older than
/// 0.4.0 sends, is kept as the detail, cut to a short length, under [`ProblemKind::Unknown`].
fn problem_of(status: StatusCode, body: &[u8]) -> Problem {
    let code = status.as_u16();
    let read = serde_json::from_slice::<Problem>(body);
    read.map_or_else(
        |_| Problem::new(code, title_of(status), ProblemKind::Unknown).saying(&plain_of(body)),
        |sent| Problem::new(code, title_of(status), sent.kind()).saying(sent.detail()),
    )
}

/// The plain text of a refusal, cut to [`MAX_REASON_BYTES`].
fn plain_of(body: &[u8]) -> String {
    let kept = body.get(..MAX_REASON_BYTES).unwrap_or(body);
    String::from_utf8_lossy(kept).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_body_is_read_with_its_kind_and_detail() {
        let body = br#"{"type":"about:blank","title":"Conflict","status":409,"detail":"busy","kind":"busy"}"#;
        let problem = problem_of(StatusCode::CONFLICT, body);
        assert_eq!(problem.kind(), ProblemKind::Busy);
        assert_eq!(problem.detail(), "busy");
        assert_eq!(problem.to_string(), "409 Conflict: busy");
    }

    #[test]
    fn the_plain_text_of_an_older_server_is_kept_as_the_detail() {
        let problem = problem_of(StatusCode::NOT_FOUND, b"the volume has no such archive");
        assert_eq!(problem.kind(), ProblemKind::Unknown);
        assert_eq!(problem.detail(), "the volume has no such archive");
        assert_eq!(problem.status(), 404);
        assert_eq!(problem.title(), "Not Found");
    }

    #[test]
    fn an_empty_body_is_a_problem_with_no_detail() {
        let problem = problem_of(StatusCode::FORBIDDEN, b"");
        assert_eq!(problem.to_string(), "403 Forbidden");
    }

    #[test]
    fn the_status_of_the_answer_wins_over_the_one_in_the_body() {
        let body = br#"{"status":200,"detail":"odd","kind":"internal"}"#;
        let problem = problem_of(StatusCode::INTERNAL_SERVER_ERROR, body);
        assert_eq!(problem.status(), 500);
        assert_eq!(problem.kind(), ProblemKind::Internal);
    }

    #[test]
    fn a_long_plain_reason_is_cut_short() {
        let long = vec![b'x'; MAX_REASON_BYTES + 10];
        let problem = problem_of(StatusCode::BAD_GATEWAY, &long);
        assert_eq!(problem.detail().len(), MAX_REASON_BYTES);
    }
}
