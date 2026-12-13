//! Detects newer tags and digests for the sidecar images that an `aegis.toml` pins.
//!
//! A rule (`[images.updates]`) governs only the pins of the file that holds it: the fleet file
//! `aegis/aegis.toml` or the `aegis.toml` of a stack. The image Aegis ships with is never looked
//! at.

use aegis_domain::{
    DesiredState, HostName, ImagePins, ImageRef, Selection, Sidecar, Stack, StackKind, StackName,
    UpdateRule,
};

use crate::sidecar::{CADDY_IMAGE, TAILSCALE_IMAGE};
use crate::updates::{Registry, UpdateScan, Verdict, image_verdict};

/// A stack of a host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackSite {
    host: HostName,
    stack: StackName,
}

impl StackSite {
    /// The `stack` of `host`.
    #[must_use]
    pub const fn new(host: HostName, stack: StackName) -> Self {
        Self { host, stack }
    }

    /// The host.
    #[must_use]
    pub const fn host(&self) -> &HostName {
        &self.host
    }

    /// The stack.
    #[must_use]
    pub const fn stack(&self) -> &StackName {
        &self.stack
    }
}

/// The file that holds a pin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinHome {
    /// The fleet file `aegis/aegis.toml`.
    Fleet,
    /// The `aegis.toml` of a stack.
    Stack(StackSite),
}

/// A pin: the sidecar whose image it names and the file that holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinSite {
    home: PinHome,
    sidecar: Sidecar,
}

impl PinSite {
    /// The pin of `sidecar` in `home`.
    #[must_use]
    pub const fn new(home: PinHome, sidecar: Sidecar) -> Self {
        Self { home, sidecar }
    }
}

/// What detection found for one pinned sidecar image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinFinding {
    site: PinSite,
    image: ImageRef,
    verdict: Verdict,
    policy: UpdateRule,
}

impl PinFinding {
    /// The image the pin at `site` names, and what the registry says about it.
    #[must_use]
    pub const fn new(site: PinSite, image: ImageRef, verdict: Verdict) -> Self {
        Self {
            site,
            image,
            verdict,
            policy: UpdateRule::new(Selection::Manual),
        }
    }

    /// The same finding for a pin kept current under `policy`.
    #[must_use]
    pub fn governed_by(self, policy: UpdateRule) -> Self {
        Self { policy, ..self }
    }

    /// The rule that governs the pin.
    #[must_use]
    pub const fn policy(&self) -> &UpdateRule {
        &self.policy
    }

    /// The file that holds the pin.
    #[must_use]
    pub const fn home(&self) -> &PinHome {
        &self.site.home
    }

    /// The sidecar.
    #[must_use]
    pub const fn sidecar(&self) -> Sidecar {
        self.site.sidecar
    }

    /// The image the pin names.
    #[must_use]
    pub const fn image(&self) -> &ImageRef {
        &self.image
    }

    /// What was found.
    #[must_use]
    pub const fn verdict(&self) -> &Verdict {
        &self.verdict
    }
}

/// The findings about pins of one run, fleet first, then host and stack order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinFindings(Vec<PinFinding>);

impl PinFindings {
    /// Wrap `found`, keeping its order.
    #[must_use]
    pub const fn new(found: Vec<PinFinding>) -> Self {
        Self(found)
    }

    /// The findings in order.
    pub fn iter(&self) -> std::slice::Iter<'_, PinFinding> {
        self.0.iter()
    }

    /// Whether nothing was found.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'findings> IntoIterator for &'findings PinFindings {
    type Item = &'findings PinFinding;
    type IntoIter = std::slice::Iter<'findings, PinFinding>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

const SIDECARS: [Sidecar; 2] = [Sidecar::Tailscale, Sidecar::Caddy];

/// The pins of one file and the home they belong to.
struct Held<'state> {
    home: PinHome,
    pins: &'state ImagePins,
}

fn stack_homes(state: &DesiredState) -> impl Iterator<Item = Held<'_>> {
    let hosts = state.hosts().iter();
    let stacks = hosts.flat_map(|host| host.stacks().iter().map(move |stack| (host, stack)));
    let own = stacks.filter(|(_, stack)| stack.kind() == StackKind::Host);
    own.map(|(host, stack): (_, &Stack)| Held {
        home: PinHome::Stack(StackSite::new(host.name().clone(), stack.name().clone())),
        pins: stack.policy().pinned(),
    })
}

fn homes(state: &DesiredState) -> Vec<Held<'_>> {
    let fleet = Held {
        home: PinHome::Fleet,
        pins: state.fleet_images(),
    };
    std::iter::once(fleet).chain(stack_homes(state)).collect()
}

/// A sidecar a file pins and the image it pins it to.
struct Pinned<'state> {
    sidecar: Sidecar,
    image: &'state ImageRef,
}

fn pinned_in(pins: &ImagePins) -> impl Iterator<Item = Pinned<'_>> {
    let named = SIDECARS.iter().copied();
    named.filter_map(|sidecar| {
        let image = pins.pin_for(sidecar)?;
        Some(Pinned { sidecar, image })
    })
}

impl<Reg: Registry + Sync> UpdateScan<Reg> {
    /// Look at every sidecar image that a file of `state` pins under a rule that is not manual. A
    /// failure for one image never stops the others.
    pub async fn scan_pins(&self, state: &DesiredState) -> PinFindings {
        scan_all(self, state).await
    }
}

async fn scan_all<Reg: Registry + Sync>(
    scan: &UpdateScan<Reg>,
    state: &DesiredState,
) -> PinFindings {
    let mut found = Vec::new();
    for held in homes(state) {
        look_at(scan, &held, &mut found).await;
    }
    PinFindings::new(found)
}

async fn look_at<Reg: Registry + Sync>(
    scan: &UpdateScan<Reg>,
    held: &Held<'_>,
    found: &mut Vec<PinFinding>,
) {
    for pinned in pinned_in(held.pins) {
        let rule = held.pins.updates();
        let verdict = image_verdict(scan.registry(), rule, pinned.image).await;
        let site = PinSite::new(held.home.clone(), pinned.sidecar);
        let finding = PinFinding::new(site, pinned.image.clone(), verdict);
        found.push(finding.governed_by(rule.clone()));
    }
    if held.home == PinHome::Fleet {
        found.extend(built_in_rows(held.pins));
    }
}

/// The image Aegis ships with for `sidecar`.
fn built_in(sidecar: Sidecar) -> Option<ImageRef> {
    let text = match sidecar {
        Sidecar::Tailscale => TAILSCALE_IMAGE,
        Sidecar::Caddy => CADDY_IMAGE,
    };
    ImageRef::new(text).ok()
}

/// A row for each sidecar the fleet file leaves unpinned: the image Aegis ships with.
fn built_in_rows(fleet: &ImagePins) -> Vec<PinFinding> {
    let unpinned = SIDECARS
        .iter()
        .copied()
        .filter(|each| fleet.pin_for(*each).is_none());
    let rows = unpinned.filter_map(|sidecar| {
        let site = PinSite::new(PinHome::Fleet, sidecar);
        Some(PinFinding::new(site, built_in(sidecar)?, Verdict::BuiltIn))
    });
    rows.collect()
}
