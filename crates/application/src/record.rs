//! The install record: what `aegis install` was asked, kept in the stacks directory so
//! `aegis render` can render the same stacks again without the credentials or the host.

use std::fmt;
use std::future::Future;

use aegis_domain::Secret;

use crate::bootstrap::{BootstrapPlan, ControllerChoice, ControllerSetup};
use crate::source::Reason;

/// The inputs of an install, without the OAuth credentials, which a record never holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallRecord(BootstrapPlan);

impl InstallRecord {
    /// The record of `plan`: the credentials of its controller are dropped, not kept.
    #[must_use]
    pub fn from_plan(plan: &BootstrapPlan) -> Self {
        let controller = bare(plan.controller());
        Self(plan.clone().with_controller(controller))
    }

    /// What the record says to install. Its controller, if any, has no credentials, so it renders
    /// the stacks but cannot encrypt `controller.env`.
    #[must_use]
    pub const fn plan(&self) -> &BootstrapPlan {
        &self.0
    }

    /// The names of the settings of `self` that `other` changes, in the order of the record.
    #[must_use]
    pub fn changes(&self, other: &Self) -> Changes {
        let mut names = Vec::new();
        names.extend(same_sources(&self.0, &other.0));
        names.extend(same_controller(&self.0, &other.0));
        Changes(names)
    }
}

/// The names of the settings of the host, the sources and the image that differ.
fn same_sources(old: &BootstrapPlan, new: &BootstrapPlan) -> Vec<&'static str> {
    let (before, after) = (old.sources(), new.sources());
    let pairs = [
        ("host", old.host() == new.host()),
        ("repo", before.repo() == after.repo()),
        ("controller", before.controller() == after.controller()),
        ("checkout", before.checkout() == after.checkout()),
        ("state", before.state() == after.state()),
        ("ssh_key_dir", before.ssh_key_dir() == after.ssh_key_dir()),
        ("image_tag", old.image() == new.image()),
    ];
    pairs
        .into_iter()
        .filter(|pair| !pair.1)
        .map(|pair| pair.0)
        .collect()
}

/// `choice` without the credentials of its controller.
fn bare(choice: &ControllerChoice) -> ControllerChoice {
    match choice {
        ControllerChoice::Skip => ControllerChoice::Skip,
        ControllerChoice::Install(setup) => {
            ControllerChoice::Install(setup.clone().with_credentials(no_credentials()))
        }
    }
}

const fn setup_of(plan: &BootstrapPlan) -> Option<&ControllerSetup> {
    match plan.controller() {
        ControllerChoice::Skip => None,
        ControllerChoice::Install(setup) => Some(setup),
    }
}

/// The names of the controller settings that differ.
fn same_controller(old: &BootstrapPlan, new: &BootstrapPlan) -> Vec<&'static str> {
    let (before, after) = (setup_of(old), setup_of(new));
    let mut names = Vec::new();
    if before.is_some() != after.is_some() {
        names.push("with_controller");
    }
    let (Some(before), Some(after)) = (before, after) else {
        return names;
    };
    let pairs = [
        ("agents", before.agents() == after.agents()),
        ("enroll_tags", before.enroll_tags() == after.enroll_tags()),
        ("operators", before.operators() == after.operators()),
    ];
    names.extend(pairs.into_iter().filter(|pair| !pair.1).map(|pair| pair.0));
    names
}

/// The settings a render changed in the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes(Vec<&'static str>);

impl Changes {
    /// Whether nothing changed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for Changes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0.join(", "))
    }
}

/// The credentials a record stands in for: none, so a record never carries a secret.
#[must_use]
pub fn no_credentials() -> Secret {
    Secret::new("")
}

/// The record could not be read or written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecordError {
    /// The file could not be read or written.
    #[error("install record: {0}")]
    Storage(Reason),
    /// The file is not a record this binary understands.
    #[error("install record: {0}")]
    Invalid(Reason),
}

/// Where the install record is kept.
pub trait InstallRecords {
    /// The record, none when no install or render has written one yet.
    ///
    /// # Errors
    ///
    /// Returns [`RecordError::Storage`] when the file cannot be read and [`RecordError::Invalid`] when
    /// it is not a record this binary understands.
    fn load(&self) -> impl Future<Output = Result<Option<InstallRecord>, RecordError>> + Send;

    /// Keep `record`, replacing the one there, all or nothing.
    ///
    /// # Errors
    ///
    /// Returns [`RecordError::Storage`] when the file cannot be written.
    fn save(&self, record: &InstallRecord) -> impl Future<Output = Result<(), RecordError>> + Send;
}
