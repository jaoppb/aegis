//! The history of what the agents did: one entry per stack of each report an agent made, and one
//! per call to an agent that gave no report. The port keeps it; where is the adapter's business.

use std::future::Future;

use aegis_domain::{CommitSha, HostName, Moment, RepoPath};

use crate::events::Count;

/// What an entry of the history says happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// The stack was brought up.
    Running,
    /// Compose failed to bring the stack up.
    Failed,
    /// The stack broke a rule and was not deployed.
    Invalid,
    /// The stack left the repository and was taken down, its volumes kept.
    Orphaned,
    /// The stack's tombstone was carried out.
    Purged,
    /// The agent gave no report: the call failed.
    Unanswered,
}

impl Ending {
    /// The word the history is kept under.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Failed => "failed",
            Self::Invalid => "invalid",
            Self::Orphaned => "orphaned",
            Self::Purged => "purged",
            Self::Unanswered => "unanswered",
        }
    }

    /// The ending a kept `word` stands for.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        let all = [
            Self::Running,
            Self::Failed,
            Self::Invalid,
            Self::Orphaned,
            Self::Purged,
            Self::Unanswered,
        ];
        all.into_iter().find(|ending| ending.word() == word)
    }
}

/// How long a reconcile took, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Took(u64);

impl Took {
    /// A reconcile that took `milliseconds`.
    #[must_use]
    pub const fn from_milliseconds(milliseconds: u64) -> Self {
        Self(milliseconds)
    }

    /// The milliseconds.
    #[must_use]
    pub const fn milliseconds(self) -> u64 {
        self.0
    }
}

/// What happened to which stack at which commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Happening {
    commit: Option<CommitSha>,
    stack: Option<RepoPath>,
    ending: Ending,
}

impl Happening {
    /// A call that gave no report.
    #[must_use]
    pub const fn unanswered() -> Self {
        Self {
            commit: None,
            stack: None,
            ending: Ending::Unanswered,
        }
    }

    /// `stack` ended up as `ending` at `commit`.
    #[must_use]
    pub const fn of_stack(commit: CommitSha, stack: RepoPath, ending: Ending) -> Self {
        Self {
            commit: Some(commit),
            stack: Some(stack),
            ending,
        }
    }

    /// The commit, when a report named it.
    #[must_use]
    pub const fn commit(&self) -> Option<&CommitSha> {
        self.commit.as_ref()
    }

    /// The stack, when the entry is about one.
    #[must_use]
    pub const fn stack(&self) -> Option<&RepoPath> {
        self.stack.as_ref()
    }

    /// What happened.
    #[must_use]
    pub const fn ending(&self) -> Ending {
        self.ending
    }
}

/// When it happened, and how long it took when that is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    moment: Moment,
    took: Option<Took>,
}

impl Timing {
    /// It happened at `moment`.
    #[must_use]
    pub const fn when(moment: Moment) -> Self {
        Self { moment, took: None }
    }

    /// The same timing, with the time it `took`.
    #[must_use]
    pub const fn lasting(self, took: Option<Took>) -> Self {
        Self { took, ..self }
    }

    /// When.
    #[must_use]
    pub const fn moment(self) -> Moment {
        self.moment
    }

    /// How long it took.
    #[must_use]
    pub const fn took(self) -> Option<Took> {
        self.took
    }
}

/// One thing that happened on one host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    host: HostName,
    happening: Happening,
    timing: Timing,
}

impl Entry {
    /// `happening` on `host`, at `timing`.
    #[must_use]
    pub const fn new(host: HostName, happening: Happening, timing: Timing) -> Self {
        Self {
            host,
            happening,
            timing,
        }
    }

    /// The host.
    #[must_use]
    pub const fn host(&self) -> &HostName {
        &self.host
    }

    /// What happened.
    #[must_use]
    pub const fn happening(&self) -> &Happening {
        &self.happening
    }

    /// When, and how long.
    #[must_use]
    pub const fn timing(&self) -> Timing {
        self.timing
    }
}

/// Entries of the history, newest first when read back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entries(Vec<Entry>);

impl Entries {
    /// Wrap `items`, keeping their order.
    #[must_use]
    pub const fn new(items: Vec<Entry>) -> Self {
        Self(items)
    }

    /// The entries in order.
    pub fn iter(&self) -> std::slice::Iter<'_, Entry> {
        self.0.iter()
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'entries> IntoIterator for &'entries Entries {
    type Item = &'entries Entry;
    type IntoIter = std::slice::Iter<'entries, Entry>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// Why the history could not be kept or read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HistoryError {
    /// The store failed.
    #[error("the event history is unavailable")]
    Unavailable,
}

/// Where in the history a page stops: the place of the oldest entry it shows. A page asked for
/// `before` a place starts with the entry just older than it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place(u64);

impl Place {
    /// The place numbered `number`.
    #[must_use]
    pub const fn new(number: u64) -> Self {
        Self(number)
    }

    /// The number of the place.
    #[must_use]
    pub const fn number(self) -> u64 {
        self.0
    }
}

/// Which entries a read keeps: those of one host and those that ended one way, or all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sieve {
    host: Option<HostName>,
    ending: Option<Ending>,
}

impl Sieve {
    /// A sieve that keeps everything.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            host: None,
            ending: None,
        }
    }

    /// Keep only the entries of `host`.
    #[must_use]
    pub fn of_host(self, host: HostName) -> Self {
        Self {
            host: Some(host),
            ..self
        }
    }

    /// Keep only the entries that ended `ending`.
    #[must_use]
    pub fn ended(self, ending: Ending) -> Self {
        Self {
            ending: Some(ending),
            ..self
        }
    }

    /// The host kept, when one is.
    #[must_use]
    pub const fn host(&self) -> Option<&HostName> {
        self.host.as_ref()
    }

    /// The ending kept, when one is.
    #[must_use]
    pub const fn ending(&self) -> Option<Ending> {
        self.ending
    }
}

/// A page of the history asked for: the entries through `sieve`, up to `limit`, older than
/// `before` when it is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leaf {
    sieve: Sieve,
    before: Option<Place>,
    limit: Count,
}

impl Leaf {
    /// The newest `limit` entries through `sieve`.
    #[must_use]
    pub const fn first(sieve: Sieve, limit: Count) -> Self {
        Self {
            sieve,
            before: None,
            limit,
        }
    }

    /// The same page, but of the entries older than `place`.
    #[must_use]
    pub fn before(self, place: Place) -> Self {
        Self {
            before: Some(place),
            ..self
        }
    }

    /// The sieve.
    #[must_use]
    pub const fn sieve(&self) -> &Sieve {
        &self.sieve
    }

    /// The place the page starts after, when it is not the first.
    #[must_use]
    pub const fn start(&self) -> Option<Place> {
        self.before
    }

    /// The most entries the page holds.
    #[must_use]
    pub const fn limit(&self) -> Count {
        self.limit
    }
}

/// A page of the history, newest first, and where the next one starts when there is one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    entries: Entries,
    next: Option<Place>,
}

impl Page {
    /// The `entries` of a page, and the place the next page continues from.
    #[must_use]
    pub const fn new(entries: Entries, next: Option<Place>) -> Self {
        Self { entries, next }
    }

    /// The entries.
    #[must_use]
    pub const fn entries(&self) -> &Entries {
        &self.entries
    }

    /// The place the next page continues from, nothing for the last page.
    #[must_use]
    pub const fn next(&self) -> Option<Place> {
        self.next
    }
}

/// Keeps the history of the fleet.
pub trait Chronicle {
    /// Keep `entries`, forgetting a host's oldest beyond what the store holds.
    ///
    /// # Errors
    ///
    /// Returns [`HistoryError`] when the store fails.
    fn append(&self, entries: &Entries) -> impl Future<Output = Result<(), HistoryError>> + Send;

    /// The newest `limit` entries of each host, or of `host` alone, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`HistoryError`] when the store fails.
    fn recent(
        &self,
        host: Option<&HostName>,
        limit: Count,
    ) -> impl Future<Output = Result<Entries, HistoryError>> + Send;

    /// The page `leaf` asks for, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`HistoryError`] when the store fails.
    fn page(&self, leaf: &Leaf) -> impl Future<Output = Result<Page, HistoryError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_verdict_reads_back_from_its_word() {
        let verdicts = [
            Ending::Running,
            Ending::Failed,
            Ending::Invalid,
            Ending::Orphaned,
            Ending::Purged,
            Ending::Unanswered,
        ];
        let read = verdicts.map(|ending| Ending::from_word(ending.word()));
        assert_eq!(read, verdicts.map(Some));
        assert_eq!(Ending::from_word("nope"), None);
    }
}
