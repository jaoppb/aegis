//! The GitHub adapter of the [`Forge`] port: pull requests over the REST API and auto-merge over
//! GraphQL, with a token that may write to one repository.
//!
//! The token is sent only over `https` (or to a loopback address) and never appears in an error
//! or a log.

use aegis_application::{
    Forge, ForgeError, Merging, Proposal, PullNode, PullNumber, PullRequest, PullUrl, Reason,
};
use aegis_domain::Secret;
use reqwest::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::ClientError;
use crate::http::BaseUrl;

/// The API of github.com.
const PUBLIC_API: &str = "https://api.github.com";

/// What GitHub is told the client is.
const AGENT: &str = "aegis-controller";

/// The mutation that has a pull request merge itself with a merge commit.
const AUTO_MERGE: &str = "mutation($id: ID!) { enablePullRequestAutoMerge(input: \
    {pullRequestId: $id, mergeMethod: MERGE}) { pullRequest { number } } }";

/// The text GitHub answers a request to auto-merge a pull request that has nothing to wait for.
const NOTHING_TO_WAIT_FOR: &str = "clean status";

/// A repository of GitHub, such as `jaoppb/aegis`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubRepo(String);

/// A remote that is not a repository of GitHub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "the URL is not a github.com repository: use https://github.com/<owner>/<name>.git or git@github.com:<owner>/<name>.git"
)]
pub struct NotGithub;

impl GithubRepo {
    /// The repository a git remote `url` at `github.com` names.
    ///
    /// # Errors
    ///
    /// Returns [`NotGithub`] when the URL is at another host or does not name an owner and a
    /// repository.
    pub fn from_url(url: &str) -> Result<Self, NotGithub> {
        let path = path_of(url).ok_or(NotGithub)?;
        let path = path.trim_end_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        let named = path.split('/').collect::<Vec<_>>();
        match named.as_slice() {
            [owner, name] if plain(owner) && plain(name) => Ok(Self(format!("{owner}/{name}"))),
            _ => Err(NotGithub),
        }
    }

    fn owner(&self) -> &str {
        self.0.split('/').next().unwrap_or_default()
    }
}

/// Whether `part` is a name GitHub gives an owner or a repository.
fn plain(part: &str) -> bool {
    let word = |each: char| each.is_ascii_alphanumeric() || "-_.".contains(each);
    !part.is_empty() && part.chars().all(word)
}

/// The part of a remote after `github.com`, for the three forms git accepts.
fn path_of(url: &str) -> Option<&str> {
    let hosts = [
        "https://github.com/",
        "ssh://git@github.com/",
        "git@github.com:",
    ];
    hosts.iter().find_map(|host| url.strip_prefix(host))
}

/// Opens and merges pull requests of one GitHub repository.
#[derive(Clone)]
pub struct GithubForge {
    http: reqwest::Client,
    api: BaseUrl,
    repo: GithubRepo,
    token: Secret,
}

impl std::fmt::Debug for GithubForge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GithubForge")
            .field("repo", &self.repo)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Pull {
    html_url: String,
    node_id: String,
    number: u64,
}

impl Pull {
    fn into_request(self) -> PullRequest {
        PullRequest::new(
            PullUrl::new(self.html_url),
            PullNode::new(self.node_id),
            PullNumber::new(self.number),
        )
    }
}

impl GithubForge {
    /// A forge for `repo` on github.com, writing with `token`.
    ///
    /// # Errors
    ///
    /// Returns a [`ClientError`] when the HTTP client cannot be built.
    pub fn new(repo: GithubRepo, token: Secret) -> Result<Self, ClientError> {
        Self::for_api(BaseUrl::new(PUBLIC_API), repo, token)
    }

    /// A forge for `repo` on the GitHub API at `api`, writing with `token`.
    ///
    /// # Errors
    ///
    /// Returns a [`ClientError`] when the HTTP client cannot be built.
    pub fn for_api(api: BaseUrl, repo: GithubRepo, token: Secret) -> Result<Self, ClientError> {
        let http = BaseUrl::client()?;
        Ok(Self {
            http,
            api,
            repo,
            token,
        })
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let bearer = format!("Bearer {}", self.token.expose());
        self.http
            .request(method, self.api.join(path))
            .header(AUTHORIZATION, bearer)
            .header(ACCEPT, "application/vnd.github+json")
            .header(USER_AGENT, AGENT)
            .header("x-github-api-version", "2022-11-28")
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response, ForgeError> {
        let protected = self.api.is_protected();
        protected.then_some(()).ok_or(ForgeError::Denied)?;
        let response = crate::http::BaseUrl::send(request)
            .await
            .map_err(|_| ForgeError::Unreachable)?;
        accepted(response).await
    }

    async fn open_pull(&self, head: &str) -> Result<Option<Pull>, ForgeError> {
        let owner = self.repo.owner();
        let path = format!(
            "/repos/{}/pulls?head={owner}:{head}&state=open&per_page=1",
            self.repo.0
        );
        let found = self.send(self.request(Method::GET, &path)).await?;
        let pulls: Vec<Pull> = found.json().await.map_err(|_| ForgeError::Unexpected)?;
        Ok(pulls.into_iter().next())
    }

    async fn create_pull(&self, proposal: &Proposal) -> Result<Pull, ForgeError> {
        let path = format!("/repos/{}/pulls", self.repo.0);
        let body = json!({
            "title": proposal.title().as_str(),
            "head": proposal.head().as_str(),
            "base": proposal.base().as_str(),
            "body": proposal.description().as_str(),
        });
        let made = self
            .send(self.request(Method::POST, &path).json(&body))
            .await?;
        made.json().await.map_err(|_| ForgeError::Unexpected)
    }

    async fn update_pull(&self, number: u64, proposal: &Proposal) -> Result<(), ForgeError> {
        let path = format!("/repos/{}/pulls/{number}", self.repo.0);
        let body = json!({
            "title": proposal.title().as_str(),
            "body": proposal.description().as_str(),
        });
        self.send(self.request(Method::PATCH, &path).json(&body))
            .await
            .map(drop)
    }

    async fn merge_now(&self, number: PullNumber) -> Result<Merging, ForgeError> {
        let path = format!("/repos/{}/pulls/{}/merge", self.repo.0, number.get());
        let body = json!({ "merge_method": "merge" });
        self.send(self.request(Method::PUT, &path).json(&body))
            .await
            .map(|_| Merging::Merged)
    }

    /// The GraphQL errors of the answer to the auto-merge mutation, when it has any.
    async fn graphql(&self, request: &PullRequest) -> Result<Vec<String>, ForgeError> {
        let body = json!({ "query": AUTO_MERGE, "variables": { "id": request.node().as_str() } });
        let answered = self
            .send(self.request(Method::POST, "/graphql").json(&body))
            .await?;
        let answer: Value = answered.json().await.map_err(|_| ForgeError::Unexpected)?;
        Ok(messages_of(&answer))
    }
}

/// Whether an auto-merge error says the pull request has nothing to wait for.
fn is_clean(message: &str) -> bool {
    message.contains(NOTHING_TO_WAIT_FOR)
}

fn messages_of(answer: &Value) -> Vec<String> {
    let errors = answer.get("errors").and_then(Value::as_array);
    let listed = errors.into_iter().flatten();
    let messages = listed.filter_map(|error| error.get("message")?.as_str());
    messages.map(str::to_owned).collect()
}

/// The response when GitHub accepted the request, or why it did not.
async fn accepted(response: Response) -> Result<Response, ForgeError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
            Err(ForgeError::Denied)
        }
        StatusCode::UNPROCESSABLE_ENTITY
        | StatusCode::METHOD_NOT_ALLOWED
        | StatusCode::CONFLICT => Err(ForgeError::Rejected(rejection_of(response).await)),
        _ => Err(ForgeError::Unreachable),
    }
}

/// What GitHub said was wrong with a rejected request.
async fn rejection_of(response: Response) -> Reason {
    let answer: Value = response.json().await.unwrap_or_default();
    let said = answer.get("message").and_then(Value::as_str);
    Reason::new(&said.unwrap_or("no reason given"))
}

impl GithubForge {
    /// Reuse the open pull request `pull`, which gets the text of `proposal`.
    async fn reuse(&self, pull: Pull, proposal: &Proposal) -> Result<PullRequest, ForgeError> {
        self.update_pull(pull.number, proposal).await?;
        Ok(pull.into_request())
    }
}

impl Forge for GithubForge {
    async fn propose(&self, proposal: &Proposal) -> Result<PullRequest, ForgeError> {
        let open = self.open_pull(proposal.head().as_str()).await?;
        match open {
            Some(pull) => self.reuse(pull, proposal).await,
            None => Ok(self.create_pull(proposal).await?.into_request()),
        }
    }

    async fn merge_when_ready(&self, request: &PullRequest) -> Result<Merging, ForgeError> {
        let errors = self.graphql(request).await?;
        match errors.first() {
            None => Ok(Merging::Waiting),
            Some(first) if is_clean(first) => self.merge_now(request.number()).await,
            Some(first) => Err(ForgeError::Rejected(Reason::new(first))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(url: &str) -> Result<String, NotGithub> {
        GithubRepo::from_url(url).map(|found| found.0)
    }

    #[test]
    fn the_three_github_forms_name_the_same_repository() {
        let urls = [
            "https://github.com/jaoppb/aegis.git",
            "https://github.com/jaoppb/aegis",
            "ssh://git@github.com/jaoppb/aegis.git",
            "git@github.com:jaoppb/aegis.git",
        ];
        let same = |url: &&str| repo(url).is_ok_and(|name| name == "jaoppb/aegis");
        assert!(urls.iter().all(same));
    }

    #[test]
    fn another_host_or_a_longer_path_is_not_a_repository_of_github() {
        let urls = [
            "https://gitlab.com/jaoppb/aegis.git",
            "https://github.com/jaoppb",
            "https://github.com/a/b/c",
            "git@github.com:a b/c",
            "https://github.com.evil.com/a/b",
        ];
        assert!(urls.iter().all(|url| repo(url).is_err()));
    }

    #[test]
    fn the_token_never_shows_in_debug() {
        let forge = GithubForge::new(
            GithubRepo::from_url("git@github.com:a/b.git").unwrap(),
            Secret::new("ghp_supersecret"),
        )
        .unwrap();
        assert!(!format!("{forge:?}").contains("supersecret"));
    }
}
