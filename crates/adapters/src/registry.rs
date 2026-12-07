//! A container registry client for the OCI distribution API.
//!
//! It reads Docker Hub, GHCR and any other registry that speaks the API, anonymously: it follows
//! the bearer-token challenge of the registry without credentials, so a private image answers as
//! denied.

use aegis_application::{Registry, RegistryError};
use aegis_domain::{Digest, ImageAddress, RegistryHost, TagName, TagNames};
use reqwest::header::{ACCEPT, AUTHORIZATION, LINK, WWW_AUTHENTICATE};
use reqwest::{Method, Response, StatusCode, Url};
use serde::Deserialize;

use crate::api::ClientError;
use crate::http::BaseUrl;

/// The manifest types a digest is asked for, the index of a multi-platform image first, so the
/// digest is the one the tag points at.
const MANIFEST_TYPES: &str = "application/vnd.oci.image.index.v1+json, \
    application/vnd.docker.distribution.manifest.list.v2+json, \
    application/vnd.oci.image.manifest.v1+json, \
    application/vnd.docker.distribution.manifest.v2+json";

/// The header a registry states a manifest's digest in.
const DIGEST_HEADER: &str = "docker-content-digest";

/// How many tags a registry is asked for per page.
const PAGE_SIZE: &str = "1000";

/// The most pages of tags read for one image, so a registry cannot keep the scan busy forever.
const MAX_PAGES: usize = 20;

/// Reads tags and digests from the registry an image lives in.
#[derive(Debug, Clone)]
pub struct OciRegistry {
    http: reqwest::Client,
}

#[derive(Deserialize)]
struct TagList {
    tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Token {
    token: Option<String>,
    access_token: Option<String>,
}

/// The bearer challenge of a `401` answer.
#[derive(Debug, Default)]
struct Challenge {
    realm: String,
    service: Option<String>,
    scope: Option<String>,
}

impl Challenge {
    /// The challenge a `WWW-Authenticate: Bearer realm="...",service="...",scope="..."` states.
    fn parse(header: &str) -> Option<Self> {
        let parameters = header.strip_prefix("Bearer ")?;
        let parsed = parameters.split(',').fold(Self::default(), Self::with);
        Some(parsed).filter(|challenge| !challenge.realm.is_empty())
    }

    fn with(self, parameter: &str) -> Self {
        let (key, value) = parameter.split_once('=').unwrap_or_default();
        let value = value.trim().trim_matches('"').to_owned();
        match key.trim() {
            "realm" => Self {
                realm: value,
                ..self
            },
            "service" => Self {
                service: Some(value),
                ..self
            },
            "scope" => Self {
                scope: Some(value),
                ..self
            },
            _ => self,
        }
    }

    /// Where the token for `repository` is asked.
    fn url(&self, repository: &str) -> Option<Url> {
        let scope = self
            .scope
            .clone()
            .unwrap_or_else(|| format!("repository:{repository}:pull"));
        let service = self.service.iter().map(|name| ("service", name.as_str()));
        let scoped = std::iter::once(("scope", scope.as_str()));
        Url::parse_with_params(&self.realm, service.chain(scoped)).ok()
    }
}

/// One request to a registry, before and after a token.
struct Call<'call> {
    method: Method,
    url: &'call str,
    accept: &'call str,
    repository: &'call str,
}

/// One page of a tag list: its tags and the page after it.
struct Page {
    names: Vec<String>,
    next: Option<String>,
}

impl OciRegistry {
    /// A client for registries.
    ///
    /// # Errors
    ///
    /// Returns a [`ClientError`] when the HTTP client cannot be built.
    pub fn new() -> Result<Self, ClientError> {
        Ok(Self {
            http: BaseUrl::client()?,
        })
    }

    async fn send(&self, call: &Call<'_>, token: Option<&str>) -> Result<Response, RegistryError> {
        let request = self
            .http
            .request(call.method.clone(), call.url)
            .header(ACCEPT, call.accept);
        let request = match token {
            Some(bearer) => request.header(AUTHORIZATION, format!("Bearer {bearer}")),
            None => request,
        };
        crate::http::BaseUrl::send(request)
            .await
            .map_err(|_| RegistryError::Unreachable)
    }

    /// Answer `call`, asking for an anonymous token first when the registry challenges it.
    async fn answer(&self, call: &Call<'_>) -> Result<Response, RegistryError> {
        let first = self.send(call, None).await?;
        match challenge_of(&first) {
            Some(challenge) => self.retry(call, &challenge).await,
            None => Ok(first),
        }
    }

    async fn retry(
        &self,
        call: &Call<'_>,
        challenge: &Challenge,
    ) -> Result<Response, RegistryError> {
        let token = self.token(challenge, call.repository).await?;
        self.send(call, Some(&token)).await
    }

    async fn token(
        &self,
        challenge: &Challenge,
        repository: &str,
    ) -> Result<String, RegistryError> {
        let url = challenge.url(repository).ok_or(RegistryError::Unexpected)?;
        let response = crate::http::BaseUrl::send(self.http.get(url))
            .await
            .map_err(|_| RegistryError::Unreachable)?;
        let body: Token = accepted(response)?
            .json()
            .await
            .map_err(|_| RegistryError::Unexpected)?;
        body.token
            .or(body.access_token)
            .ok_or(RegistryError::Denied)
    }

    async fn page(&self, url: &str, repository: &str) -> Result<Page, RegistryError> {
        let call = Call {
            method: Method::GET,
            url,
            accept: "application/json",
            repository,
        };
        let response = accepted(self.answer(&call).await?)?;
        let next = next_page(&response, url);
        let list: TagList = response
            .json()
            .await
            .map_err(|_| RegistryError::Unexpected)?;
        Ok(Page {
            names: list.tags.unwrap_or_default(),
            next,
        })
    }
}

/// The challenge of a `401` answer, when it carries one.
fn challenge_of(response: &Response) -> Option<Challenge> {
    (response.status() == StatusCode::UNAUTHORIZED).then_some(())?;
    let header = response.headers().get(WWW_AUTHENTICATE)?;
    Challenge::parse(header.to_str().ok()?)
}

/// Every tag of an image, following the pages of the list.
async fn all_tags(
    registry: &OciRegistry,
    address: &ImageAddress,
) -> Result<Vec<String>, RegistryError> {
    let repository = address.repository().as_str();
    let base = base_of(address.registry());
    let mut url = format!("{base}/v2/{repository}/tags/list?n={PAGE_SIZE}");
    let mut names = Vec::new();
    for _ in 0..MAX_PAGES {
        let page = registry.page(&url, repository).await?;
        names.extend(page.names);
        match page.next {
            Some(next) => url = next,
            None => break,
        }
    }
    Ok(names)
}

/// The response when the registry accepted the request, or why it did not.
fn accepted(response: Response) -> Result<Response, RegistryError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    Err(match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => RegistryError::Denied,
        StatusCode::NOT_FOUND => RegistryError::Missing,
        _ => RegistryError::Unreachable,
    })
}

/// The registry's base URL: plain HTTP only for a registry on the same machine.
fn base_of(host: &RegistryHost) -> String {
    let name = host.as_str();
    let local = name.starts_with("localhost") || name.starts_with("127.0.0.1");
    let scheme = if local { "http" } else { "https" };
    format!("{scheme}://{name}")
}

/// The page a `Link: <...>; rel="next"` header of the answer to `current` points at.
fn next_page(response: &Response, current: &str) -> Option<String> {
    let link = response.headers().get(LINK)?.to_str().ok()?;
    link.contains("rel=\"next\"").then_some(())?;
    let target = link.split(';').next()?.trim();
    let target = target.strip_prefix('<')?.strip_suffix('>')?;
    let next = Url::parse(current).ok()?.join(target).ok()?;
    Some(next.to_string())
}

impl Registry for OciRegistry {
    async fn tags(&self, address: &ImageAddress) -> Result<TagNames, RegistryError> {
        let names = all_tags(self, address).await?;
        let tags = names.iter().filter_map(|name| TagName::new(name).ok());
        Ok(tags.collect())
    }

    async fn digest(&self, address: &ImageAddress, tag: &TagName) -> Result<Digest, RegistryError> {
        let base = base_of(address.registry());
        let repository = address.repository().as_str();
        let url = format!("{base}/v2/{repository}/manifests/{tag}");
        let call = Call {
            method: Method::HEAD,
            url: &url,
            accept: MANIFEST_TYPES,
            repository,
        };
        let response = accepted(self.answer(&call).await?)?;
        let stated = response.headers().get(DIGEST_HEADER);
        let stated = stated.and_then(|value| value.to_str().ok());
        stated
            .and_then(|text| Digest::new(text).ok())
            .ok_or(RegistryError::Unexpected)
    }
}
