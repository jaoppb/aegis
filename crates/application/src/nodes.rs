//! The keys of the nodes of Aegis itself: the port that gives a node the key it joins the tailnet
//! with, and the use of it for the agent and the controller.

use std::future::Future;

use aegis_domain::{AegisRole, ProjectName, TailnetTags, VolumeName};

use crate::bootstrap::BootstrapError;
use crate::enroll::StateProbe;
use crate::sidecar::STATE_VOLUME;
use crate::tailnet::{AuthKey, Enrolled, Enrollment, KeyMinter};

/// Gives a node the key it joins the tailnet with.
pub trait NodeKeys {
    /// A key for the node of the stack `project` in `role`, or `None` when its sidecar already
    /// has state.
    ///
    /// # Errors
    ///
    /// Returns [`BootstrapError::State`] when the state cannot be read and
    /// [`BootstrapError::Mint`] when no key can be minted.
    fn key_for(
        &self,
        project: &ProjectName,
        role: AegisRole,
    ) -> impl Future<Output = Result<Option<AuthKey>, BootstrapError>> + Send;
}

/// The nodes of Aegis itself: a key is minted for one only while its sidecar has no state.
///
/// An Aegis node carries its role tag, which a stack's own enrolment refuses, so this goes
/// around that tag check and nothing else: the minting path is the one [`Enrollment`] has, so a
/// rerun never creates a second node.
#[derive(Debug)]
pub struct AegisNodes<Probe, Minter> {
    probe: Probe,
    enrollment: Enrollment<Minter>,
}

impl<Probe, Minter> AegisNodes<Probe, Minter> {
    /// Read sidecar state with `probe` and mint through `enrollment`.
    #[must_use]
    pub const fn new(probe: Probe, enrollment: Enrollment<Minter>) -> Self {
        Self { probe, enrollment }
    }
}

impl<Probe: StateProbe + Sync, Minter: KeyMinter + Sync> NodeKeys for AegisNodes<Probe, Minter> {
    async fn key_for(
        &self,
        project: &ProjectName,
        role: AegisRole,
    ) -> Result<Option<AuthKey>, BootstrapError> {
        let volume = VolumeName::new(STATE_VOLUME)?;
        let state = self.probe.probe(project, &volume).await;
        let state = state.map_err(BootstrapError::State)?;
        let tags = TailnetTags::new(vec![role.tag()?]);
        let enrolled = self.enrollment.enroll_tagged(&tags, state).await;
        Ok(match enrolled.map_err(BootstrapError::Mint)? {
            Enrolled::Minted(key) => Some(key),
            Enrolled::AlreadyEnrolled => None,
        })
    }
}
