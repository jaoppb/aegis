//! `aegis restore`: list the archives of a volume, or restore one.
//!
//! The archive is downloaded still encrypted, decrypted here with the operator's age identity and
//! uploaded as a plain archive, so the identity never leaves this machine.

use std::sync::Arc;

use aegis_api::version_1::{
    ArchiveListing, DEFAULT_WAIT_SECONDS, Occupancy, Restoration, RestoreOutcome,
};
use aegis_domain::Archive;

use super::decrypting::Pipeline;
use super::identity::Identity;
use super::page::{Page, Rendered};
use super::restore_error::RestoreError;
use crate::api::{ApiClient, Upload, VolumeRoute};

/// Which archive of the volume to restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    /// The newest.
    Newest,
    /// The one taken at that many seconds since the Unix epoch.
    Taken(u64),
    /// The one with that file name.
    Named(String),
}

impl Wanted {
    /// What `text` names: all digits is a time, anything else a file name.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        match text.parse::<u64>() {
            Ok(seconds) if digits => Self::Taken(seconds),
            _ => Self::Named(text.to_owned()),
        }
    }

    fn matches(&self, name: &str) -> bool {
        match self {
            Self::Newest => true,
            Self::Taken(seconds) => taken_at(name, *seconds),
            Self::Named(wanted) => wanted == name,
        }
    }

    fn pick(&self, listing: &ArchiveListing) -> Result<String, RestoreError> {
        let mut candidates = listing.archives().iter();
        let found = candidates.find(|name| self.matches(name));
        found.cloned().ok_or_else(|| self.missing())
    }

    fn missing(&self) -> RestoreError {
        match self {
            Self::Newest => RestoreError::NoArchives,
            Self::Taken(seconds) => RestoreError::UnknownArchive(seconds.to_string()),
            Self::Named(name) => RestoreError::UnknownArchive(name.clone()),
        }
    }
}

/// Whether `name` is the file name of an archive taken at `seconds`.
fn taken_at(name: &str, seconds: u64) -> bool {
    let archive = Archive::parse(name);
    archive.is_some_and(|each| each.taken().seconds() == seconds)
}

/// Whether the operator has already agreed to overwrite a volume that holds data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    /// `--yes` was given.
    Given,
    /// The operator is to be asked.
    Ask,
}

/// What the operator answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Go ahead.
    Confirmed,
    /// Leave the volume alone.
    Declined,
    /// There is nobody to ask: no terminal.
    Nobody,
}

/// Asks the operator before data is overwritten.
pub trait Asker: Sync {
    /// Ask `question`, which is answered yes or no.
    fn confirm(&self, question: &str) -> Answer;
}

/// How long the restored stack may take to be healthy, and whether the operator has agreed to an
/// overwrite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Terms {
    wait_seconds: u64,
    consent: Consent,
}

impl Terms {
    /// Give the stack `wait_seconds` to be healthy; the operator is to be asked about an overwrite.
    #[must_use]
    pub const fn waiting(wait_seconds: u64) -> Self {
        Self {
            wait_seconds,
            consent: Consent::Ask,
        }
    }

    /// The same terms with the operator's consent already `consent`.
    #[must_use]
    pub const fn consenting(self, consent: Consent) -> Self {
        Self { consent, ..self }
    }
}

/// What a restore is asked to do.
#[derive(Debug, Clone)]
pub struct Plan {
    route: VolumeRoute,
    wanted: Wanted,
    terms: Terms,
    identity: Arc<Identity>,
}

impl Plan {
    /// Restore the newest archive of the volume of `route`, decrypted with `identity`, giving the
    /// stack the default time to be healthy.
    #[must_use]
    pub fn new(route: VolumeRoute, identity: Identity) -> Self {
        Self {
            route,
            wanted: Wanted::Newest,
            terms: Terms::waiting(DEFAULT_WAIT_SECONDS),
            identity: Arc::new(identity),
        }
    }

    /// The same plan that restores the archive `wanted`.
    #[must_use]
    pub fn taking(self, wanted: Wanted) -> Self {
        Self { wanted, ..self }
    }

    /// The same plan on `terms`.
    #[must_use]
    pub fn with_terms(self, terms: Terms) -> Self {
        Self { terms, ..self }
    }
}

/// The archives of a volume, newest first.
///
/// # Errors
///
/// Returns a [`RestoreError`] when the controller cannot be called or refuses.
pub async fn list(client: &ApiClient, route: &VolumeRoute) -> Result<Rendered, RestoreError> {
    let listing = client
        .archives(route)
        .await
        .map_err(RestoreError::Controller)?;
    let mut page = Page::default();
    page.line(match listing.occupancy() {
        Occupancy::Empty => "the volume is empty",
        Occupancy::Occupied => "the volume holds data",
    });
    if listing.archives().is_empty() {
        page.line("it has no archives");
    }
    page.indented("  ", listing.archives());
    Ok(page.finish())
}

fn render(archive: &str, done: &Restoration) -> Rendered {
    let mut page = Page::default();
    let (label, found) = match done.outcome() {
        RestoreOutcome::Restored => ("restored", false),
        RestoreOutcome::RolledBack => ("rolled back", true),
        RestoreOutcome::Failed => ("failed", true),
    };
    let text = format!("{label} from {archive}: {}", done.detail());
    page.flag(found, text);
    page.finish()
}

fn consent_for(
    plan: &Plan,
    listing: &ArchiveListing,
    asker: &impl Asker,
) -> Result<(), RestoreError> {
    let holds = listing.occupancy() == Occupancy::Occupied;
    if !holds || plan.terms.consent == Consent::Given {
        return Ok(());
    }
    match asker.confirm("The volume holds data that this restore overwrites. Continue?") {
        Answer::Confirmed => Ok(()),
        Answer::Declined => Err(RestoreError::Declined),
        Answer::Nobody => Err(RestoreError::NeedsConsent),
    }
}

/// Restore the volume from the archive the plan wants, asking `asker` before it overwrites data.
///
/// # Errors
///
/// Returns a [`RestoreError`] when the archive is unknown, the operator declines or cannot be
/// asked, the archive cannot be decrypted or the controller cannot be called or refuses. A
/// restore that ran and ended badly is not an error: it is a finding of the rendered answer.
pub async fn restore(
    client: &ApiClient,
    plan: &Plan,
    asker: &impl Asker,
) -> Result<Rendered, RestoreError> {
    let listed = client.archives(&plan.route).await;
    let listing = listed.map_err(RestoreError::Controller)?;
    let archive = plan.wanted.pick(&listing)?;
    consent_for(plan, &listing, asker)?;
    let download = client.archive(&plan.route, &archive).await;
    let download = download.map_err(RestoreError::Controller)?;
    let wait = plan.terms.wait_seconds;
    let upload = |body| client.restore(&plan.route, Upload::new(body, wait));
    let pipeline = Pipeline::start(Arc::clone(&plan.identity));
    let done = pipeline.run(download, upload).await?;
    Ok(render(&archive, &done))
}
