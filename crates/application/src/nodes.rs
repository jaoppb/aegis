//! The keys of the nodes of Aegis itself: the port that gives a node the key it joins the tailnet
//! with, and the use of it for the agent and the controller.

use std::future::Future;

use aegis_domain::{AegisRole, ProjectName, TailnetTags, VolumeName};

use crate::bootstrap::BootstrapError;
use crate::enroll::{StateLocation, StateProbe};
use crate::sidecar::{STATE_VOLUME, SidecarImages};
use crate::tailnet::{AuthKey, Enrolled, Enrollment, KeyMinter};

/// The node of one of Aegis's own stacks: its project, its role and the images its sidecar runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeSeat {
    project: ProjectName,
    role: AegisRole,
    images: SidecarImages,
}

impl NodeSeat {
    /// The node of the stack `project` in `role`, whose sidecar runs `images`.
    #[must_use]
    pub const fn new(project: ProjectName, role: AegisRole, images: SidecarImages) -> Self {
        Self {
            project,
            role,
            images,
        }
    }

    /// The compose project.
    #[must_use]
    pub const fn project(&self) -> &ProjectName {
        &self.project
    }

    /// The role of the node.
    #[must_use]
    pub const fn role(&self) -> AegisRole {
        self.role
    }

    /// The images the sidecar runs.
    #[must_use]
    pub const fn images(&self) -> &SidecarImages {
        &self.images
    }
}

/// Gives a node the key it joins the tailnet with.
pub trait NodeKeys {
    /// A key for the node at `seat`, or `None` when its sidecar already has state.
    ///
    /// # Errors
    ///
    /// Returns [`BootstrapError::State`] when the state cannot be read and
    /// [`BootstrapError::Mint`] when no key can be minted.
    fn key_for(
        &self,
        seat: &NodeSeat,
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
    async fn key_for(&self, seat: &NodeSeat) -> Result<Option<AuthKey>, BootstrapError> {
        let volume = VolumeName::new(STATE_VOLUME)?;
        let location = StateLocation::new(seat.project().clone(), volume);
        let location = location.with_images(seat.images().clone());
        let state = self.probe.probe(&location).await;
        let state = state.map_err(BootstrapError::State)?;
        let tags = TailnetTags::new(vec![seat.role().tag()?]);
        let enrolled = self.enrollment.enroll_tagged(&tags, state).await;
        Ok(match enrolled.map_err(BootstrapError::Mint)? {
            Enrolled::Minted(key) => Some(key),
            Enrolled::AlreadyEnrolled => None,
        })
    }
}
