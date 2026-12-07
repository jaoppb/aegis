//! What a bootstrap did, per stack and as a whole.

use std::fmt;

use aegis_domain::StackName;

use crate::events::BootstrapEvent;

use super::{AgeRecipient, Written};

/// What happened to the node of a stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Joined {
    /// A key was minted, so the node joins the tailnet now.
    NewNode,
    /// The sidecar already had state: nothing was minted.
    ExistingNode,
}

/// What bootstrap did for one stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackOutcome {
    stack: StackName,
    joined: Joined,
    files: Written,
}

impl StackOutcome {
    /// The outcome for `stack`.
    #[must_use]
    pub const fn new(stack: StackName, joined: Joined, files: Written) -> Self {
        Self {
            stack,
            joined,
            files,
        }
    }

    /// The stack this outcome is about.
    #[must_use]
    pub const fn stack(&self) -> &StackName {
        &self.stack
    }

    /// The event that reports this outcome.
    pub(super) fn prepared(&self) -> BootstrapEvent {
        BootstrapEvent::Prepared {
            stack: self.stack.clone(),
            files: self.files,
            node: self.joined,
        }
    }

    /// Whether the stack needed anything: a new node or changed files.
    #[must_use]
    pub fn is_noop(&self) -> bool {
        self.joined == Joined::ExistingNode && self.files == Written::Unchanged
    }
}

impl fmt::Display for StackOutcome {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let node = match self.joined {
            Joined::NewNode => "joined the tailnet",
            Joined::ExistingNode => "already on the tailnet",
        };
        let files = match self.files {
            Written::Changed => "files written",
            Written::Unchanged => "files unchanged",
        };
        write!(formatter, "aegis/{}: {node}, {files}", self.stack)
    }
}

/// The outcomes of every stack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcomes(Vec<StackOutcome>);

impl Outcomes {
    /// The outcomes, in the order the stacks were brought up.
    pub fn iter(&self) -> std::slice::Iter<'_, StackOutcome> {
        self.0.iter()
    }

    pub(super) fn push(&mut self, outcome: StackOutcome) {
        self.0.push(outcome);
    }
}

impl<'items> IntoIterator for &'items Outcomes {
    type Item = &'items StackOutcome;
    type IntoIter = std::slice::Iter<'items, StackOutcome>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// What a bootstrap did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrapReport {
    recipient: AgeRecipient,
    outcomes: Outcomes,
}

impl BootstrapReport {
    /// The recipient to put in `.sops.yaml`, and what happened to each stack.
    #[must_use]
    pub const fn new(recipient: AgeRecipient, outcomes: Outcomes) -> Self {
        Self {
            recipient,
            outcomes,
        }
    }

    /// The host's age recipient.
    #[must_use]
    pub const fn recipient(&self) -> &AgeRecipient {
        &self.recipient
    }

    /// Whether this run changed nothing.
    #[must_use]
    pub fn is_noop(&self) -> bool {
        (&self.outcomes).into_iter().all(StackOutcome::is_noop)
    }

    /// The per-stack outcomes.
    #[must_use]
    pub const fn outcomes(&self) -> &Outcomes {
        &self.outcomes
    }
}

impl fmt::Display for BootstrapReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(formatter, "age recipient: {}", self.recipient)?;
        let mut lines = self.outcomes.into_iter();
        lines.try_for_each(|outcome| writeln!(formatter, "{outcome}"))?;
        let note = self.is_noop().then_some("nothing to do\n");
        formatter.write_str(note.unwrap_or_default())
    }
}
