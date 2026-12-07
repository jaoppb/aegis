//! The ports a bump of an image reaches git through: a publisher that pushes a branch and a forge
//! that opens and merges the pull request.

use std::fmt;
use std::future::Future;

use aegis_domain::{CommitSha, ComposeSource, RepoPath};

use crate::deploy::GitError;
use crate::source::Reason;

macro_rules! text_newtype {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $name(String);

        impl $name {
            /// Wrap `text`.
            #[must_use]
            pub fn new(text: impl Into<String>) -> Self {
                Self(text.into())
            }

            /// The text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

text_newtype!(
    /// The name of a branch, such as `aegis/bump/jao-server/vault`.
    BranchName
);
text_newtype!(
    /// The message of a commit.
    CommitMessage
);
text_newtype!(
    /// The title of a pull request.
    Title
);
text_newtype!(
    /// The description of a pull request.
    Description
);
text_newtype!(
    /// The address of a pull request.
    PullUrl
);
text_newtype!(
    /// The identifier a forge's own API gives a pull request.
    PullNode
);

/// The number of a pull request in its repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PullNumber(u64);

impl PullNumber {
    /// The pull request number `number`.
    #[must_use]
    pub const fn new(number: u64) -> Self {
        Self(number)
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A file of the repository and the text it gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    path: RepoPath,
    content: ComposeSource,
}

impl Replacement {
    /// The file at `path` gets `content`.
    #[must_use]
    pub const fn new(path: RepoPath, content: ComposeSource) -> Self {
        Self { path, content }
    }

    /// The file.
    #[must_use]
    pub const fn path(&self) -> &RepoPath {
        &self.path
    }

    /// What the file holds afterwards.
    #[must_use]
    pub const fn content(&self) -> &ComposeSource {
        &self.content
    }
}

/// The files one commit rewrites, in the order they were added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacements(Vec<Replacement>);

impl Replacements {
    /// The files, in order.
    pub fn iter(&self) -> std::slice::Iter<'_, Replacement> {
        self.0.iter()
    }
}

impl<'files> IntoIterator for &'files Replacements {
    type Item = &'files Replacement;
    type IntoIter = std::slice::Iter<'files, Replacement>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// One commit on a branch of its own, made on top of a commit of the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    base: CommitSha,
    branch: BranchName,
    replacements: Replacements,
    message: CommitMessage,
}

impl Change {
    /// The commit that applies `replacement` on top of `base`, on `branch`, with an empty message.
    #[must_use]
    pub fn new(base: CommitSha, branch: BranchName, replacement: Replacement) -> Self {
        Self {
            base,
            branch,
            replacements: Replacements(vec![replacement]),
            message: CommitMessage::new(""),
        }
    }

    /// The same change that also rewrites the file of `replacement`.
    #[must_use]
    pub fn with_replacement(mut self, replacement: Replacement) -> Self {
        self.replacements.0.push(replacement);
        self
    }

    /// The same change with the commit `message`.
    #[must_use]
    pub fn with_message(self, message: CommitMessage) -> Self {
        Self { message, ..self }
    }

    /// The commit the change is made on.
    #[must_use]
    pub const fn base(&self) -> &CommitSha {
        &self.base
    }

    /// The branch the change goes to.
    #[must_use]
    pub const fn branch(&self) -> &BranchName {
        &self.branch
    }

    /// The files and their new text.
    #[must_use]
    pub const fn replacements(&self) -> &Replacements {
        &self.replacements
    }

    /// The commit message.
    #[must_use]
    pub const fn message(&self) -> &CommitMessage {
        &self.message
    }
}

/// Pushes a change to a branch of the repository, with credentials that may write.
pub trait Publisher {
    /// Make the commit of `change` on top of its base and make its branch hold it, replacing what
    /// the branch held. A branch that already holds the same files is left alone.
    ///
    /// # Errors
    ///
    /// Returns a [`GitError`] when git cannot be run, times out or reports a failure.
    fn publish(&self, change: &Change) -> impl Future<Output = Result<(), GitError>> + Send;
}

/// Why a forge did not do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ForgeError {
    /// The forge could not be reached or took too long.
    #[error("the forge is unreachable")]
    Unreachable,
    /// The forge refused the credentials or the request.
    #[error("the forge refused the credentials; the token needs write access to the repository")]
    Denied,
    /// The forge understood the request and rejected it, for this reason.
    #[error("the forge rejected the request: {0}")]
    Rejected(Reason),
    /// The forge answered something that is not an answer.
    #[error("the forge answered something unexpected")]
    Unexpected,
}

/// A pull request that asks for `head` to be merged into `base`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    head: BranchName,
    base: BranchName,
    title: Title,
    description: Description,
}

impl Proposal {
    /// A pull request from `head` to `base` with a `title` and no description.
    #[must_use]
    pub fn new(head: BranchName, base: BranchName, title: Title) -> Self {
        Self {
            head,
            base,
            title,
            description: Description::new(""),
        }
    }

    /// The same pull request with a `description`.
    #[must_use]
    pub fn with_description(self, description: Description) -> Self {
        Self {
            description,
            ..self
        }
    }

    /// The branch to merge.
    #[must_use]
    pub const fn head(&self) -> &BranchName {
        &self.head
    }

    /// The branch to merge into.
    #[must_use]
    pub const fn base(&self) -> &BranchName {
        &self.base
    }

    /// The title.
    #[must_use]
    pub const fn title(&self) -> &Title {
        &self.title
    }

    /// The description.
    #[must_use]
    pub const fn description(&self) -> &Description {
        &self.description
    }
}

/// An open pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    url: PullUrl,
    node: PullNode,
    number: PullNumber,
}

impl PullRequest {
    /// The pull request at `url`, which the forge knows as `node` and `number`.
    #[must_use]
    pub const fn new(url: PullUrl, node: PullNode, number: PullNumber) -> Self {
        Self { url, node, number }
    }

    /// Where it can be read.
    #[must_use]
    pub const fn url(&self) -> &PullUrl {
        &self.url
    }

    /// The identifier of the forge's own API.
    #[must_use]
    pub const fn node(&self) -> &PullNode {
        &self.node
    }

    /// The number in the repository.
    #[must_use]
    pub const fn number(&self) -> PullNumber {
        self.number
    }
}

/// What came of asking a pull request to merge itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merging {
    /// It merges once the repository's required checks pass.
    Waiting,
    /// It was merged at once, because nothing was left to wait for.
    Merged,
}

/// Opens and merges pull requests.
pub trait Forge {
    /// The open pull request from the head of `proposal`, which is opened when there is none.
    ///
    /// # Errors
    ///
    /// Returns a [`ForgeError`] when the forge cannot be reached or refuses.
    fn propose(
        &self,
        proposal: &Proposal,
    ) -> impl Future<Output = Result<PullRequest, ForgeError>> + Send;

    /// Have `request` merge itself when the repository allows it, or merge it now when nothing
    /// is left to wait for.
    ///
    /// # Errors
    ///
    /// Returns a [`ForgeError`] when the forge cannot be reached or does not allow the merge.
    fn merge_when_ready(
        &self,
        request: &PullRequest,
    ) -> impl Future<Output = Result<Merging, ForgeError>> + Send;
}
