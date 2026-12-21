//! The port through which a file is read as it was at a past commit.

use std::future::Future;

use aegis_domain::{CommitSha, RepoPath};

use crate::source::Reason;

/// Read access to the files of the repository at any commit it holds, not only the one checked
/// out.
pub trait CommitFiles {
    /// The UTF-8 contents of the file at `path` as `commit` had it.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when the repository does not hold `commit`, the commit has no such
    /// file or the file is not UTF-8 text.
    fn file_at(
        &self,
        commit: &CommitSha,
        path: &RepoPath,
    ) -> impl Future<Output = Result<String, Reason>> + Send;
}
