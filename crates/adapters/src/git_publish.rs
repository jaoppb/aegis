//! The `git` CLI adapter of the [`Publisher`] port: it commits a change in a scratch clone and
//! pushes it to a branch of the write remote.

use std::path::{Path, PathBuf};

use aegis_application::{Change, Execute, GitError, Publisher, Reason, Replacement};

use crate::git::{GitCheckout, Remote};
use crate::tokio_runtime::TokioRunner;

/// The namespace the scratch clone keeps the remote branches under.
const REMOTE_REFS: &str = "refs/aegis";

/// The author and committer of a bump.
const IDENTITY: [&str; 6] = [
    "-c",
    "user.name=Aegis",
    "-c",
    "user.email=aegis@users.noreply.invalid",
    "-c",
    "commit.gpgsign=false",
];

/// Pushes changes to the branches of a remote that may be written, from a scratch clone.
///
/// Neither the command lines nor git's output are kept in errors or logs: the remote may use a
/// credential.
#[derive(Debug, Clone)]
pub struct GitPublisher<Run = TokioRunner> {
    checkout: GitCheckout<Run>,
    remote: Remote,
}

impl GitPublisher {
    /// A publisher that works in the scratch clone `directory` and pushes to `remote`.
    #[must_use]
    pub fn new<Directory: Into<PathBuf>>(directory: Directory, remote: Remote) -> Self {
        Self::with_runner(directory, remote, TokioRunner::default())
    }
}

impl<Run> GitPublisher<Run> {
    /// A publisher that works in the scratch clone `directory`, pushes to `remote` and runs git
    /// through `runner`.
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

fn failed(error: &std::io::Error) -> GitError {
    GitError::new(Reason::new(&error.kind()))
}

/// Write the file of `replacement` into the clone at `directory`, creating its directories.
async fn write_file(directory: &Path, replacement: &Replacement) -> Result<(), GitError> {
    let file = directory.join(replacement.path().as_str());
    let parent = file.parent().unwrap_or(directory);
    let made = tokio::fs::create_dir_all(parent).await;
    made.map_err(|error| failed(&error))?;
    let written = tokio::fs::write(&file, replacement.content().as_str()).await;
    written.map_err(|error| failed(&error))
}

/// Write every file of `change` into the scratch clone and stage it.
async fn write_all<Run: Execute>(
    publisher: &GitPublisher<Run>,
    change: &Change,
) -> Result<(), GitError> {
    let git = &publisher.checkout;
    for replacement in change.replacements() {
        write_file(git.directory(), replacement).await?;
        let add = ["add", "--", replacement.path().as_str()];
        git.step(&add).await?;
    }
    Ok(())
}

impl<Run: Execute> GitPublisher<Run> {
    /// Bring the scratch clone to the base of the change with every remote branch fetched.
    async fn base(&self, change: &Change) -> Result<(), GitError> {
        let git = &self.checkout;
        git.prepare().await?;
        let heads = format!("+refs/heads/*:{REMOTE_REFS}/*");
        let fetch = ["fetch", "--quiet", "--prune", self.remote.url(), &heads];
        git.step(&fetch).await?;
        git.detach(change.base()).await?;
        git.step(&["clean", "--quiet", "-ffdx"]).await
    }

    async fn commit(&self, change: &Change) -> Result<(), GitError> {
        let git = &self.checkout;
        write_all(self, change).await?;
        let message = change.message().as_str();
        let commit = ["commit", "--quiet", "--no-gpg-sign", "-m", message];
        let arguments: Vec<&str> = IDENTITY.iter().chain(commit.iter()).copied().collect();
        git.step(&arguments).await
    }

    /// How the commit just made compares with the remote branch.
    async fn freshness(&self, change: &Change) -> Result<Freshness, GitError> {
        let git = &self.checkout;
        let ours = git.capture(&["rev-parse", "HEAD:"]).await?;
        let branch = format!("{REMOTE_REFS}/{}:", change.branch());
        let verify = ["rev-parse", "--verify", "--quiet", &branch];
        let theirs = git.capture(&verify).await;
        Ok(match theirs {
            Ok(tree) if tree == ours => Freshness::Same,
            _ => Freshness::Newer,
        })
    }

    async fn push(&self, change: &Change) -> Result<(), GitError> {
        let target = format!("HEAD:refs/heads/{}", change.branch());
        let push = ["push", "--quiet", "--force", self.remote.url(), &target];
        self.checkout.step(&push).await
    }
}

/// Whether the remote branch already holds the files of the commit just made.
enum Freshness {
    Same,
    Newer,
}

impl<Run: Execute> Publisher for GitPublisher<Run> {
    async fn publish(&self, change: &Change) -> Result<(), GitError> {
        let named = Remote::new(self.remote.url(), change.branch().as_str());
        named.map_err(|error| GitError::new(Reason::new(&error)))?;
        self.base(change).await?;
        self.commit(change).await?;
        match self.freshness(change).await? {
            Freshness::Same => Ok(()),
            Freshness::Newer => self.push(change).await,
        }
    }
}
