//! The port a use case reports its decisions through: a stack skipped, a removal deferred, a
//! start that was not needed. The application layer never logs; an adapter turns each event into a
//! log line.
//!
//! An event carries no free text. Every field is an identifier, a [`Count`] or a closed kind with
//! no payload, so no event can hold a secret, nor the arguments or output of `sops`, `tailscale`
//! or `docker`. The `event-field` architecture rule fails the build when a field is anything else.

use aegis_domain::{CommitSha, HostName, NodeLabel, RepoPath, StackName, TombstoneError};

use crate::approval::Approval;
use crate::install::{Joined, Written};
use crate::tailnet::TailnetCause;

/// How many of something, such as the stacks a commit rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count(usize);

impl Count {
    /// A count of `value`.
    #[must_use]
    pub const fn new(value: usize) -> Self {
        Self(value)
    }

    /// The number counted.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// Why the orphan sweep did not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepSkip {
    /// Only one stack was synced, and a sync of one stack takes nothing else down.
    Scoped,
    /// A rejection covers a whole directory, so what the repository no longer declares is unknown.
    UnsafeRejection,
}

/// How a carried out tombstone ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeKind {
    /// The stack's data and node are gone.
    Purged,
    /// The removal did not complete.
    Failed,
}

/// A decision of one reconcile pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileEvent {
    /// The stack in `directory` was brought up.
    Deployed {
        /// The stack's directory.
        directory: RepoPath,
    },
    /// Compose failed to bring the stack in `directory` up.
    DeployFailed {
        /// The stack's directory.
        directory: RepoPath,
    },
    /// The stack in `directory` broke `violations` rules and was not deployed.
    Rejected {
        /// The stack's directory.
        directory: RepoPath,
        /// How many rules it broke.
        violations: Count,
    },
    /// The tombstone in `directory` was refused for `reason`.
    PurgeRefused {
        /// The stack's directory.
        directory: RepoPath,
        /// Why it was refused.
        reason: TombstoneError,
    },
    /// The tombstone in `directory` waits: a rejected stack hides which paths are safe to delete.
    PurgeDeferred {
        /// The stack's directory.
        directory: RepoPath,
    },
    /// The tailnet node `node` of the tombstone in `directory` stays, another stack uses it.
    NodeHeld {
        /// The stack's directory.
        directory: RepoPath,
        /// The node that stays.
        node: NodeLabel,
    },
    /// The tombstone in `directory` was carried out.
    Purged {
        /// The stack's directory.
        directory: RepoPath,
        /// How it ended.
        outcome: PurgeKind,
    },
    /// The orphan sweep did not run, for `cause`.
    SweepSkipped {
        /// Why.
        cause: SweepSkip,
    },
    /// The orphan sweep took `projects` projects into account.
    Swept {
        /// How many projects it took down or kept.
        projects: Count,
    },
    /// The reserved stack in `directory` was left half applied, and was applied again.
    Recovered {
        /// The stack's directory.
        directory: RepoPath,
    },
    /// The reserved stack in `directory` could not be checked or applied again.
    RecoveryFailed {
        /// The stack's directory.
        directory: RepoPath,
    },
}

/// What a look at the repository found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LookEvent {
    /// `commit` was loaded, with `rejected` stacks rejected.
    Loaded {
        /// The commit.
        commit: CommitSha,
        /// How many stacks were rejected.
        rejected: Count,
    },
    /// `commit` could not be read, for `violations` violations.
    Unloadable {
        /// The commit.
        commit: CommitSha,
        /// How many violations.
        violations: Count,
    },
    /// The remote could not be fetched.
    Unreachable,
}

/// Why an agent was not called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipKind {
    /// The controller has no agent for the host.
    NoAgent,
    /// A call to the agent is already running.
    Running,
}

/// Why a call to an agent gave no report that counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// The agent answered with an error status.
    Status,
    /// The agent did not answer in time.
    Timeout,
    /// The agent could not be reached.
    Unreachable,
    /// The agent's reply was larger than the controller takes.
    TooLarge,
    /// The agent's reply could not be read.
    Undecodable,
    /// The agent reported another host than the one asked.
    WrongHost,
    /// The report failed the controller's checks.
    Unverified,
    /// Any other failure of the call.
    Other,
}

/// A decision of the controller while it tells agents to converge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncEvent {
    /// The agent of `host` was not called, for `kind`.
    Skipped {
        /// The host.
        host: HostName,
        /// Why.
        kind: SkipKind,
    },
    /// The agent of `host` answered and its report was recorded.
    Recorded {
        /// The host.
        host: HostName,
    },
    /// The call to the agent of `host` failed, for `kind`.
    Failed {
        /// The host.
        host: HostName,
        /// Why.
        kind: FailureKind,
    },
}

/// A decision of `aegis install`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallEvent {
    /// The files and node of `stack` are ready.
    Prepared {
        /// The stack.
        stack: StackName,
        /// Whether a file changed.
        files: Written,
        /// Whether the node is new.
        node: Joined,
    },
    /// `stack` was already running, so it was not started.
    StartSkipped {
        /// The stack.
        stack: StackName,
    },
    /// `stack` was started.
    Started {
        /// The stack.
        stack: StackName,
    },
}

/// What a render did to the install record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKind {
    /// The record was written for the first time.
    Created,
    /// The record changed.
    Updated,
    /// The record already said this.
    Unchanged,
}

/// A decision of `aegis render`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderEvent {
    /// The compose files of `stack` were rendered.
    Rendered {
        /// The stack.
        stack: StackName,
        /// Whether a file changed.
        files: Written,
    },
    /// The install record was kept.
    RecordKept {
        /// What happened to it.
        state: RecordKind,
    },
}

/// A decision of the controller about routes and exit nodes the tailnet has not approved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalEvent {
    /// The `node` of `stack` on `host` advertises `kind` and the tailnet has not approved it.
    Waiting {
        /// The host.
        host: HostName,
        /// The stack.
        stack: StackName,
        /// The node.
        node: NodeLabel,
        /// What waits.
        kind: Approval,
    },
}

/// A failure of the controller's calls to Tailscale. The fields are identifiers and closed kinds:
/// what Tailscale answered is never part of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TailnetEvent {
    /// Minting a key for the `node` of `stack` on `host` failed.
    MintFailed {
        /// The host.
        host: HostName,
        /// The stack.
        stack: StackName,
        /// The node.
        node: NodeLabel,
        /// Why it failed.
        cause: TailnetCause,
    },
    /// Deleting the `node` of `host` failed.
    PurgeFailed {
        /// The host.
        host: HostName,
        /// The node.
        node: NodeLabel,
        /// Why it failed.
        cause: TailnetCause,
    },
    /// The device of the `node` of `stack` on `host` was given the tags git declares.
    Retagged {
        /// The host.
        host: HostName,
        /// The stack.
        stack: StackName,
        /// The node.
        node: NodeLabel,
    },
    /// The device of the `node` or git has a tag stack nodes may not carry, so nothing was written.
    TagsNotAllowed {
        /// The host.
        host: HostName,
        /// The stack.
        stack: StackName,
        /// The node.
        node: NodeLabel,
    },
    /// Setting the tags of the `node` failed.
    RetagFailed {
        /// The host.
        host: HostName,
        /// The stack.
        stack: StackName,
        /// The node.
        node: NodeLabel,
        /// Why it failed.
        cause: TailnetCause,
    },
    /// Reading the devices to compare their tags with git failed.
    DevicesUnread {
        /// Why it failed.
        cause: TailnetCause,
    },
    /// Reading what the tailnet approved failed.
    ApprovalsUnread {
        /// Why it failed.
        cause: TailnetCause,
    },
}

/// A decision of the controller's watch for newer images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateEvent {
    /// The first look waits: no commit has loaded yet.
    AwaitingCommit,
}

/// Everything a use case reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// From a reconcile pass.
    Reconcile(ReconcileEvent),
    /// From a look at the repository.
    Look(LookEvent),
    /// From the controller telling agents to converge.
    Sync(SyncEvent),
    /// From an install.
    Install(InstallEvent),
    /// From a render.
    Render(RenderEvent),
    /// From the controller reading what the tailnet approved.
    Approval(ApprovalEvent),
    /// From the controller's calls to Tailscale.
    Tailnet(TailnetEvent),
    /// From the controller's watch for newer images.
    Updates(UpdateEvent),
}

/// Hears what a use case decides.
pub trait Events {
    /// `event` happened.
    fn record(&self, event: &Event);
}

/// Hears nothing.
#[derive(Debug, Clone, Copy)]
pub struct Quiet;

impl Events for Quiet {
    fn record(&self, _event: &Event) {}
}

impl<Recorder: Events> Events for &Recorder {
    fn record(&self, event: &Event) {
        (**self).record(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_sink_records_nothing_and_never_fails() {
        Quiet.record(&Event::Look(LookEvent::Unreachable));
    }

    #[test]
    fn a_count_reads_back_the_number_it_holds() {
        assert_eq!(Count::new(3).get(), 3);
    }
}
