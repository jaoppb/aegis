//! The `git` CLI adapter of the [`Checkout`] port. The controller's git polling reuses it.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aegis_application::{
    Checkout, CommitFiles, Execute, GitError, ProcessOutput, ProcessRequest, Program, Reason,
    Surroundings, Upstream,
};
use aegis_domain::{CommitSha, RepoPath};

use crate::cli;
use crate::tokio_runtime::TokioRunner;

/// The transports git may use, so a URL cannot start another `git-remote-*` helper.
const ALLOWED_PROTOCOLS: &str = "https:ssh:file";

/// The file inside `.git` that marks a checkout as Aegis's own; only such a checkout is ever
/// rebuilt or cleaned.
const MARKER: &str = "aegis-managed";

/// How long one git command may take.
const GIT_TIMEOUT: Duration = Duration::from_secs(120);

/// Moves a local git working tree to a commit by running `git`.
///
/// Neither the command lines, the environment nor git's output are kept in errors or logs: a
/// remote URL may carry credentials.
#[derive(Debug, Clone)]
pub struct GitCheckout<Run = TokioRunner> {
    program: String,
    directory: PathBuf,
    runner: Run,
}

/// The remote branch a controller follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    url: String,
    branch: String,
}

/// A remote that cannot be followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RemoteError {
    /// The URL is empty, starts with `-` or holds whitespace or control characters.
    #[error("the repository URL is empty or malformed")]
    BadUrl,
    /// The URL carries credentials; use a deploy key or a git credential helper instead.
    #[error("the repository URL carries credentials")]
    Credentials,
    /// The branch name is empty or not a plain branch name.
    #[error("the branch name is empty or malformed")]
    BadBranch,
}

impl Remote {
    /// The `branch` of the repository at `url`.
    ///
    /// # Errors
    ///
    /// Returns a [`RemoteError`] when either is malformed, or when the URL holds a password or a
    /// token (user info of an `http` or `https` URL).
    pub fn new(url: &str, branch: &str) -> Result<Self, RemoteError> {
        check_url(url)?;
        check_branch(branch)?;
        Ok(Self {
            url: url.to_owned(),
            branch: branch.to_owned(),
        })
    }

    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    pub(crate) fn branch(&self) -> &str {
        &self.branch
    }

    fn refspec(&self) -> String {
        format!("+refs/heads/{}", self.branch)
    }
}

fn plain(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && !text
            .chars()
            .any(|found| found.is_whitespace() || found.is_control())
}

fn check_url(url: &str) -> Result<(), RemoteError> {
    if !plain(url) {
        return Err(RemoteError::BadUrl);
    }
    if url.contains("::") {
        return Err(RemoteError::BadUrl);
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Ok(());
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let Some((userinfo, _host)) = authority.rsplit_once('@') else {
        return Ok(());
    };
    let web = matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https");
    if web || userinfo.contains(':') {
        return Err(RemoteError::Credentials);
    }
    Ok(())
}

fn check_branch(branch: &str) -> Result<(), RemoteError> {
    let forbidden = ['~', '^', ':', '?', '*', '[', '\\'];
    let bad = !plain(branch)
        || branch.contains("..")
        || branch.contains("@{")
        || branch.ends_with('/')
        || branch.to_ascii_lowercase().ends_with(".lock")
        || branch.chars().any(|found| forbidden.contains(&found));
    if bad {
        return Err(RemoteError::BadBranch);
    }
    Ok(())
}

impl GitCheckout {
    /// The working tree in `directory`, driven by `git` from the `PATH`.
    #[must_use]
    pub fn new<Directory: Into<PathBuf>>(directory: Directory) -> Self {
        Self::with_program("git", directory)
    }

    /// The working tree in `directory`, driven by the `program` executable.
    #[must_use]
    pub fn with_program<Name: Into<String>, Directory: Into<PathBuf>>(
        program: Name,
        directory: Directory,
    ) -> Self {
        Self::with_runner(program, directory, TokioRunner::default())
    }
}

/// The subdirectory of a work directory that another user owns (the image's root-owned sticky
/// `/var/lib/aegis/work`): git refuses a repository whose top belongs to someone else, so the
/// checkout goes into a directory this process creates and owns.
const NESTED: &str = "repo";

async fn owner_of(path: &Path) -> Option<u32> {
    tokio::fs::metadata(path).await.ok().map(|meta| meta.uid())
}

/// `directory` itself, or its subdirectory the process can own when another uid owns it. The
/// process uid is the owner of its own `/proc/self`.
impl GitCheckout {
    pub(crate) async fn work_below_foreign_owner(directory: PathBuf) -> PathBuf {
        let uid = owner_of(Path::new("/proc/self")).await;
        below_owner_other_than(directory, uid).await
    }
}

async fn below_owner_other_than(directory: PathBuf, uid: Option<u32>) -> PathBuf {
    match (owner_of(&directory).await, uid) {
        (Some(owner), Some(uid)) if owner != uid => directory.join(NESTED),
        _ => directory,
    }
}

impl<Run> GitCheckout<Run> {
    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }

    /// The working tree in `directory`, driven by the `program` executable, run by `runner`.
    #[must_use]
    pub fn with_runner<Name: Into<String>, Directory: Into<PathBuf>>(
        program: Name,
        directory: Directory,
        runner: Run,
    ) -> Self {
        Self {
            program: program.into(),
            directory: directory.into(),
            runner,
        }
    }
}

impl<Run: Execute> GitCheckout<Run> {
    fn request(&self, arguments: &[&str]) -> ProcessRequest {
        let surroundings = Surroundings::only(&cli::GIT_INHERITED);
        let request = ProcessRequest::new(Program::new(&self.program), surroundings);
        let request = request
            .argument("-C")
            .argument(self.directory.to_string_lossy())
            .arguments(arguments.iter().copied());
        request
            .variable("GIT_TERMINAL_PROMPT", "0")
            .variable("GIT_ALLOW_PROTOCOL", ALLOWED_PROTOCOLS)
    }

    pub(crate) async fn step(&self, arguments: &[&str]) -> Result<(), GitError> {
        let output = self
            .runner
            .execute(&self.request(arguments), GIT_TIMEOUT)
            .await;
        output
            .and_then(|finished| cli::succeeded(&finished, "git"))
            .map_err(GitError::new)
    }
}

/// The output of a command that succeeded.
fn stdout_of(output: &ProcessOutput) -> Result<String, Reason> {
    cli::succeeded(output, "git")?;
    String::from_utf8(output.stdout().to_vec())
        .map(|text| text.trim().to_owned())
        .map_err(|_| Reason::new(&"git printed invalid UTF-8"))
}

impl<Run: Execute> GitCheckout<Run> {
    pub(crate) async fn capture(&self, arguments: &[&str]) -> Result<String, GitError> {
        let output = self
            .runner
            .execute(&self.request(arguments), GIT_TIMEOUT)
            .await;
        output
            .and_then(|finished| stdout_of(&finished))
            .map_err(GitError::new)
    }

    /// The commit the working tree is at.
    ///
    /// # Errors
    ///
    /// Returns a [`GitError`] when git cannot be run, times out, reports a failure or prints
    /// something that is not a commit.
    pub async fn head(&self) -> Result<CommitSha, GitError> {
        let printed = self.capture(&["rev-parse", "HEAD"]).await?;
        CommitSha::new(printed).map_err(|error| GitError::new(Reason::new(&error)))
    }

    pub(crate) async fn detach(&self, commit: &CommitSha) -> Result<(), GitError> {
        let detach = [
            "checkout",
            "--quiet",
            "--force",
            "--detach",
            commit.as_str(),
            "--",
        ];
        self.step(&detach).await
    }

    /// Make sure the directory is the top of a git repository, starting over when it is missing
    /// or damaged. Only a `.git` directory is ever removed, never other files. The marker is
    /// written before `git init`, so a checkout a failed call left half-made is still Aegis's own
    /// and the next call rebuilds it.
    pub(crate) async fn prepare(&self) -> Result<(), GitError> {
        let adoptable = is_adoptable(&self.directory).await;
        let failed = |error: std::io::Error| GitError::new(Reason::new(&error.kind()));
        adoptable
            .map_err(failed)?
            .then_some(())
            .ok_or_else(foreign)?;
        let top = self.capture(&["rev-parse", "--git-dir"]).await;
        match top.as_deref() {
            Ok(".git") => Ok(()),
            _ => self.start_over().await,
        }
    }

    async fn start_over(&self) -> Result<(), GitError> {
        let failed = |error: std::io::Error| GitError::new(Reason::new(&error.kind()));
        let removed = tokio::fs::remove_dir_all(self.directory.join(".git")).await;
        removed.or_else(forgive_missing).map_err(failed)?;
        let created = tokio::fs::create_dir_all(&self.directory).await;
        created.map_err(failed)?;
        let git_dir = self.directory.join(".git");
        tokio::fs::create_dir_all(&git_dir).await.map_err(failed)?;
        tokio::fs::write(git_dir.join(MARKER), "")
            .await
            .map_err(failed)?;
        self.step(&["init", "--quiet"]).await
    }
}

/// Whether `directory` may become the work directory: it is missing or empty, or it is a checkout
/// Aegis made. Anything else could be somebody's data, which `git clean` would delete.
async fn is_adoptable(directory: &Path) -> std::io::Result<bool> {
    let git_dir = directory.join(".git");
    if tokio::fs::try_exists(&git_dir).await? {
        return tokio::fs::try_exists(git_dir.join(MARKER)).await;
    }
    let opened = tokio::fs::read_dir(directory).await;
    let mut entries = match opened {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error),
    };
    Ok(entries.next_entry().await?.is_none())
}

fn foreign() -> GitError {
    GitError::new(Reason::new(&"the work directory is not an Aegis checkout"))
}

fn forgive_missing(error: std::io::Error) -> std::io::Result<()> {
    if error.kind() == std::io::ErrorKind::NotFound {
        return Ok(());
    }
    Err(error)
}

impl<Run: Execute> Checkout for GitCheckout<Run> {
    async fn sync(&self, commit: &CommitSha) -> Result<(), GitError> {
        self.step(&["fetch", "--quiet", "--prune", "origin"])
            .await?;
        self.detach(commit).await
    }
}

/// A working tree that follows the newest commit of a remote branch.
#[derive(Debug, Clone)]
pub struct GitFollower<Run = TokioRunner> {
    checkout: GitCheckout<Run>,
    remote: Remote,
}

impl GitFollower {
    /// The working tree in `directory`, following `remote`.
    #[must_use]
    pub fn new<Directory: Into<PathBuf>>(directory: Directory, remote: Remote) -> Self {
        Self::with_runner(directory, remote, TokioRunner::default())
    }
}

impl<Run> GitFollower<Run> {
    /// The working tree in `directory`, following `remote`, with git run by `runner`.
    #[must_use]
    pub fn with_runner<Directory: Into<PathBuf>>(
        directory: Directory,
        remote: Remote,
        runner: Run,
    ) -> Self {
        Self {
            checkout: GitCheckout::with_runner("git", directory, runner),
            remote,
        }
    }
}

impl<Run: Execute> Upstream for GitFollower<Run> {
    async fn advance(&self) -> Result<CommitSha, GitError> {
        let git = &self.checkout;
        git.prepare().await?;
        let fetch = [
            "fetch",
            "--quiet",
            self.remote.url.as_str(),
            &self.remote.refspec(),
        ];
        git.step(&fetch).await?;
        let head = git
            .capture(&["rev-parse", "--verify", "FETCH_HEAD"])
            .await?;
        let commit = CommitSha::new(head).map_err(|error| GitError::new(Reason::new(&error)))?;
        git.detach(&commit).await?;
        git.step(&["clean", "--quiet", "-ffdx"]).await?;
        Ok(commit)
    }
}

/// The most bytes of a file read at a past commit, as the checkout reader allows.
const MAX_FILE_BYTES: usize = 1024 * 1024;

impl<Run: Execute> CommitFiles for GitFollower<Run> {
    async fn file_at(&self, commit: &CommitSha, path: &RepoPath) -> Result<String, Reason> {
        let object = format!("{}:{}", commit.as_str(), path.as_str());
        let git = &self.checkout;
        let request = git.request(&["cat-file", "blob", &object]);
        let output = git.runner.execute(&request, GIT_TIMEOUT).await?;
        cli::succeeded(&output, "git")?;
        text_of(&output)
    }
}

/// The UTF-8 text a git command printed, when it is not too large to show.
fn text_of(output: &ProcessOutput) -> Result<String, Reason> {
    let bytes = output.stdout();
    if bytes.len() > MAX_FILE_BYTES {
        return Err(Reason::new(&"the file is too large"));
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| Reason::new(&"the file is not UTF-8 text"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn a_directory_of_another_user_is_replaced_by_its_repo_subdirectory() {
        let directory = std::env::temp_dir();
        let other = runtime()
            .block_on(owner_of(&directory))
            .map(|uid| uid.wrapping_add(1));
        let nested = runtime().block_on(below_owner_other_than(directory.clone(), other));
        assert_eq!(nested, directory.join("repo"));
    }

    #[test]
    fn a_directory_of_the_process_user_is_kept() {
        let directory = std::env::temp_dir();
        let nested = runtime().block_on(GitCheckout::work_below_foreign_owner(directory.clone()));
        assert_eq!(nested, directory);
    }

    #[test]
    fn a_missing_directory_is_kept() {
        let directory = PathBuf::from("/nonexistent/aegis-work");
        let nested = runtime().block_on(below_owner_other_than(directory.clone(), Some(0)));
        assert_eq!(nested, directory);
    }

    #[test]
    fn a_missing_program_is_a_git_error_without_the_command_line() {
        let git = GitCheckout::with_program("/nonexistent/aegis-git", "/secret/path");
        let commit = CommitSha::new("abcdef0").unwrap();
        let error = runtime().block_on(git.sync(&commit)).unwrap_err();
        let text = error.to_string();
        assert!(!text.contains("secret"));
        assert!(!text.contains("abcdef0"));
    }
}
