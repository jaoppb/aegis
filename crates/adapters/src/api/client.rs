//! The client side of the `/v1` API.

use aegis_api::version_1::{
    ArchiveListing, ControllerStatus, ENROLLMENTS_PATH, EVENTS_QUERY, EnrollRequest,
    EnrollResponse, FLEET_PATH, HEALTH_PATH, Health, MAX_REPLY_BYTES, NODE_GONE,
    RECONCILIATIONS_PATH, ReconcileRequest, Restoration, SYNCS_PATH, StatusReport, SyncRequest,
    SyncResponse, UPDATES_PATH, UpdatesStatus, WAIT_HEADER, host_status_path, host_syncs_path,
    node_path,
};
use std::time::Duration;

use reqwest::{Response, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;

use aegis_domain::{HostName, NodeLabel};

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

/// The most bytes of a refusal's reason that are kept.
const MAX_REASON_BYTES: usize = 1024;

/// A call to the API failed.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The request could not be made or the answer could not be read.
    #[error("the request failed: {0}")]
    Transport(#[from] reqwest::Error),
    /// The server refused the request, for example because the caller lacks the ACL tag.
    #[error("the server answered {0}")]
    Rejected(StatusCode),
    /// The server refused a request and said why, in a reason that holds no secrets.
    #[error("the server answered {0}: {1}")]
    Refused(StatusCode, String),
    /// The answer is larger than the client reads, so it was dropped unread.
    #[error("the answer is larger than {MAX_REPLY_BYTES} bytes")]
    TooLarge,
    /// The answer is not the JSON that was expected.
    #[error("the answer cannot be read")]
    Undecodable,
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
        Ok(accepted(response)?.json().await?)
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
        Ok(accepted(response)?.json().await?)
    }

    /// Ask the controller what its last look at the registries found.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`]; the controller answers `403` to a caller that is no
    /// operator.
    pub async fn updates(&self) -> Result<UpdatesStatus, ClientError> {
        let response = BaseUrl::send(self.http.get(self.base.join(UPDATES_PATH))).await?;
        Ok(accepted(response)?.json().await?)
    }

    /// Ask the server for its health.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Rejected`] when the server refuses the caller, and
    /// [`ClientError::Transport`] when the call or the answer fails.
    pub async fn health(&self) -> Result<Health, ClientError> {
        let response = BaseUrl::send(self.http.get(self.base.join(HEALTH_PATH))).await?;
        Ok(accepted(response)?.json().await?)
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
        let response = accepted(BaseUrl::send(call.timeout(RECONCILE_TIMEOUT)).await?)?;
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
        let response = accepted(BaseUrl::send(call.timeout(SYNC_TIMEOUT)).await?)?;
        Ok(response.json().await?)
    }

    /// Send the controller what an agent did.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`].
    pub async fn report_status(&self, report: &StatusReport) -> Result<(), ClientError> {
        let url = self.base.join(&host_status_path(report.host()));
        accepted(BaseUrl::send(self.http.put(url).json(report)).await?).map(drop)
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
    /// counts as deleted, but only when the controller says so: any other `404` is a refusal.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`].
    pub async fn delete_node(&self, hostname: &NodeLabel) -> Result<(), ClientError> {
        let url = self.base.join(&node_path(hostname.as_str()));
        let response = BaseUrl::send(self.http.delete(url)).await?;
        match response.status() {
            StatusCode::NOT_FOUND => gone(response).await,
            _ => accepted(response).map(drop),
        }
    }

    /// List the archives of a volume, newest first, and say whether the volume holds data.
    ///
    /// # Errors
    ///
    /// The same as [`ApiClient::health`]; a refusal carries the reason the server gave.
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
        accepted(BaseUrl::send(call).await?)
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

/// A `404` answer about a node: success when the controller says the node is not there.
async fn gone(response: Response) -> Result<(), ClientError> {
    let status = response.status();
    let body = response.text().await?;
    (body == NODE_GONE)
        .then_some(())
        .ok_or(ClientError::Rejected(status))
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

/// `response`, or the refusal with the reason it gave, cut to a short length.
async fn explained(response: Response) -> Result<Response, ClientError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let reason = reason_of(response).await;
    Err(ClientError::Refused(status, reason))
}

async fn reason_of(mut response: Response) -> String {
    let first = response.chunk().await.ok().flatten().unwrap_or_default();
    let mut text = first.to_vec();
    text.truncate(MAX_REASON_BYTES);
    String::from_utf8_lossy(&text).into_owned()
}

fn accepted(response: Response) -> Result<Response, ClientError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    Err(ClientError::Rejected(status))
}
