//! The reqwest client of the Tailscale API.

use aegis_application::{
    AuthKey, DeviceId, DeviceRef, DeviceTagging, KeyMinter, Ledger, NodeRemover, Reason,
    RouteLedger, TaggedDevices, TailnetError, TailnetNames,
};
use aegis_domain::{HostName, TailnetName, TailnetTags};
use reqwest::{RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;

use super::credentials::{ClientSecret, OAuthCredentials};
use super::refusal::{Refusal, Step};
use super::wire::{DeviceList, KeyReply, KeyRequest, TagsRequest, TokenReply};
use crate::http::BaseUrl;

/// The public Tailscale API.
const OFFICIAL_API: &str = "https://api.tailscale.com";

const TOKEN_PATH: &str = "/api/v2/oauth/token";
const KEYS_PATH: &str = "/api/v2/tailnet/-/keys";
const DEVICES_PATH: &str = "/api/v2/tailnet/-/devices";
/// The device list with every field, which holds the advertised and the approved routes.
const DEVICES_WITH_ROUTES_PATH: &str = "/api/v2/tailnet/-/devices?fields=all";

/// The most an answer may weigh. The largest one is the device list of a homelab tailnet.
const MAX_ANSWER_BYTES: usize = 1 << 20;

/// What a token may do, so a stolen token is worth no more than its operation needs.
#[derive(Debug, Clone, Copy)]
enum Scope {
    /// Create auth keys.
    AuthKeys,
    /// List, delete and retag devices.
    Devices,
}

impl Scope {
    const fn name(self) -> &'static str {
        match self {
            Self::AuthKeys => "auth_keys",
            Self::Devices => "devices:core",
        }
    }
}

/// Calls the Tailscale API as an OAuth client. Every operation exchanges the credentials for a
/// fresh access token first, and nothing it prints or returns in an error holds a secret.
#[derive(Debug, Clone)]
pub struct TailscaleApi {
    http: reqwest::Client,
    base: BaseUrl,
    credentials: OAuthCredentials,
}

impl TailscaleApi {
    /// A client of the public Tailscale API.
    ///
    /// # Errors
    ///
    /// Returns a [`TailnetError`] when the HTTP client cannot be built.
    pub fn new(credentials: OAuthCredentials) -> Result<Self, TailnetError> {
        Self::with_base(BaseUrl::new(OFFICIAL_API), credentials)
    }

    /// A client of the API served at `base`, which receives the credentials. Only an `https`
    /// URL or a loopback address (a fake server in a test) is accepted.
    ///
    /// # Errors
    ///
    /// Returns [`TailnetError::InsecureBase`] for any other URL, and another [`TailnetError`]
    /// when the HTTP client cannot be built.
    pub fn with_base(base: BaseUrl, credentials: OAuthCredentials) -> Result<Self, TailnetError> {
        let protected = base.is_protected();
        protected.then_some(()).ok_or(TailnetError::InsecureBase)?;
        let http = BaseUrl::client().map_err(|failure| unavailable(&failure.without_url()))?;
        Ok(Self {
            http,
            base,
            credentials,
        })
    }

    /// The same client as a remover of stack nodes: it deletes a device by hostname only when
    /// all its tags are in `allowed`, so a node that was not enrolled for a stack is never
    /// removed.
    #[must_use]
    pub const fn for_stack_nodes(self, allowed: TailnetTags) -> StackNodes {
        StackNodes { api: self, allowed }
    }

    async fn token(&self, scope: Scope) -> Result<String, TailnetError> {
        let form = [
            ("grant_type", "client_credentials"),
            ("client_id", self.credentials.client().as_str()),
            ("client_secret", self.credentials.secret().expose()),
            ("scope", scope.name()),
        ];
        let request = self.http.post(self.base.join(TOKEN_PATH)).form(&form);
        let reply: TokenReply = fetch(request, self.credentials.secret(), Step::Token).await?;
        Ok(reply.into_token())
    }

    async fn resolve(&self, node: &DeviceRef, token: &str) -> Result<DeviceId, TailnetError> {
        match node {
            DeviceRef::Identifier(device) => Ok(device.clone()),
            DeviceRef::Hostname(hostname) => self.find(hostname, token).await,
        }
    }

    async fn find(&self, hostname: &HostName, token: &str) -> Result<DeviceId, TailnetError> {
        let list = self.devices(token).await?;
        only_one(&list.ids_of(hostname.as_str()))
    }

    async fn devices(&self, token: &str) -> Result<DeviceList, TailnetError> {
        self.device_list(DEVICES_PATH, token).await
    }

    async fn device_list(&self, path: &str, token: &str) -> Result<DeviceList, TailnetError> {
        let url = self.base.join(path);
        fetch(
            self.http.get(url).bearer_auth(token),
            self.credentials.secret(),
            Step::Call,
        )
        .await
    }

    async fn delete_device(&self, device: &DeviceId, token: String) -> Result<(), TailnetError> {
        let url = self.base.join(&format!("/api/v2/device/{device}"));
        delete(
            self.http.delete(url).bearer_auth(token),
            self.credentials.secret(),
        )
        .await
    }
}

fn only_one(ids: &[&str]) -> Result<DeviceId, TailnetError> {
    match ids {
        [only] => DeviceId::new(*only).map_err(|failure| unavailable(&failure)),
        [] => Err(TailnetError::NoSuchDevice),
        _ => Err(TailnetError::AmbiguousHostname),
    }
}

/// Removes the nodes of stacks: devices called `hostname` whose tags are all ones stacks may
/// carry. It never deletes by ID, and never a device Aegis or a person enrolled for another
/// purpose.
#[derive(Debug, Clone)]
pub struct StackNodes {
    api: TailscaleApi,
    allowed: TailnetTags,
}

impl StackNodes {
    /// Delete the node called `hostname` among the devices a stack may own.
    ///
    /// # Errors
    ///
    /// Returns [`TailnetError::NoSuchDevice`] when nothing matches,
    /// [`TailnetError::AmbiguousHostname`] when several devices do, and another [`TailnetError`]
    /// when Tailscale refuses or cannot be reached.
    pub async fn remove(&self, hostname: &HostName) -> Result<(), TailnetError> {
        let token = self.api.token(Scope::Devices).await?;
        let list = self.api.devices(&token).await?;
        let device = only_one(&list.ids_of_allowed(hostname.as_str(), &self.allowed))?;
        self.api.delete_device(&device, token).await
    }
}

impl KeyMinter for TailscaleApi {
    async fn mint(&self, tags: &TailnetTags) -> Result<AuthKey, TailnetError> {
        let token = self.token(Scope::AuthKeys).await?;
        let url = self.base.join(KEYS_PATH);
        let body = KeyRequest::single_use(tags);
        let request = self.http.post(url).bearer_auth(token).json(&body);
        let reply: KeyReply = fetch(request, self.credentials.secret(), Step::Call).await?;
        Ok(AuthKey::new(reply.into_key()))
    }
}

impl TailnetNames for TailscaleApi {
    async fn tailnet(&self) -> Result<TailnetName, TailnetError> {
        let token = self.token(Scope::Devices).await?;
        let list = self.devices(&token).await?;
        list.tailnet()
            .ok_or_else(|| unavailable(&"no device names the tailnet"))
    }
}

impl RouteLedger for TailscaleApi {
    async fn ledger(&self) -> Result<Ledger, TailnetError> {
        let token = self.token(Scope::Devices).await?;
        let list = self.device_list(DEVICES_WITH_ROUTES_PATH, &token).await?;
        Ok(list.ledger())
    }
}

impl DeviceTagging for TailscaleApi {
    async fn tagged_devices(&self) -> Result<TaggedDevices, TailnetError> {
        let token = self.token(Scope::Devices).await?;
        let list = self.devices(&token).await?;
        Ok(list.tagged_devices())
    }

    async fn set_tags(&self, device: &DeviceId, tags: &TailnetTags) -> Result<(), TailnetError> {
        let token = self.token(Scope::Devices).await?;
        let url = self.base.join(&format!("/api/v2/device/{device}/tags"));
        let body = TagsRequest::new(tags);
        let request = self.http.post(url).bearer_auth(token).json(&body);
        let answer = transmit(request).await?;
        accept(answer, self.credentials.secret(), Step::Call)
            .await
            .map(drop)
    }
}

impl NodeRemover for TailscaleApi {
    async fn remove(&self, node: &DeviceRef) -> Result<(), TailnetError> {
        let token = self.token(Scope::Devices).await?;
        let device = self.resolve(node, &token).await?;
        self.delete_device(&device, token).await
    }
}

/// A failed call, described without the request or the answer: neither may hold a secret.
fn unavailable(cause: &impl std::fmt::Display) -> TailnetError {
    TailnetError::Unavailable(Reason::new(cause))
}

async fn transmit(request: RequestBuilder) -> Result<Response, TailnetError> {
    let sent = crate::http::BaseUrl::send(request).await;
    sent.map_err(|failure| unavailable(&failure.without_url()))
}

/// Accept only a success answer. A refusal carries the API's message, bounded and without
/// secrets.
async fn accept(
    response: Response,
    secret: &ClientSecret,
    step: Step,
) -> Result<Response, TailnetError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = read_bytes(response).await.unwrap_or_default();
    Err(Refusal::new(status, secret).error(step, &body))
}

/// Send `request` and read a success answer as `Reply`.
async fn fetch<Reply: DeserializeOwned>(
    request: RequestBuilder,
    secret: &ClientSecret,
    step: Step,
) -> Result<Reply, TailnetError> {
    read(accept(transmit(request).await?, secret, step).await?).await
}

/// Delete a device. A `404` means it is already gone.
async fn delete(request: RequestBuilder, secret: &ClientSecret) -> Result<(), TailnetError> {
    let response = transmit(request).await?;
    match response.status() {
        StatusCode::NOT_FOUND => Err(TailnetError::NoSuchDevice),
        _ => accept(response, secret, Step::Call).await.map(drop),
    }
}

fn append(body: &mut Vec<u8>, chunk: &[u8]) -> Result<(), TailnetError> {
    body.extend_from_slice(chunk);
    let fits = body.len() <= MAX_ANSWER_BYTES;
    fits.then_some(())
        .ok_or_else(|| unavailable(&"the answer is too large"))
}

/// The bytes of the answer, refusing one that is too large.
async fn read_bytes(mut answer: Response) -> Result<Vec<u8>, TailnetError> {
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(|_| unreadable())? {
        append(&mut body, &chunk)?;
    }
    Ok(body)
}

/// Read the answer as `Reply`, refusing one that is too large. The failure text is fixed, so an
/// answer that echoes a secret back cannot put it in an error.
async fn read<Reply: DeserializeOwned>(answer: Response) -> Result<Reply, TailnetError> {
    let body = read_bytes(answer).await?;
    serde_json::from_slice(&body).map_err(|_| unreadable())
}

fn unreadable() -> TailnetError {
    unavailable(&"the answer could not be read")
}
