//! The nodes of Aegis itself: the key of a sidecar's node is minted only while its state is empty,
//! and the state check runs in the image the sidecar is pinned to.

use std::future::{Future, ready};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use aegis_application::{
    AegisNodes, AuthKey, BootstrapError, Enrollment, KeyMinter, NodeKeys, NodeSeat, Reason,
    SidecarImages, StateLocation, StateProbe, StateVolume, TailnetError,
};
use aegis_domain::{AegisRole, ImagePins, ImageRef, ProjectName, StackName, TailnetTags};

#[cfg(test)]
const AUTH_KEY: &str = "tskey-auth-single-use";

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
struct Volume(StateVolume);

#[cfg(test)]
impl StateProbe for Volume {
    fn probe(
        &self,
        _location: &StateLocation,
    ) -> impl Future<Output = Result<StateVolume, Reason>> + Send {
        ready(Ok(self.0))
    }
}

#[cfg(test)]
struct Broken(Result<StateVolume, Reason>);

#[cfg(test)]
impl StateProbe for Broken {
    fn probe(
        &self,
        _location: &StateLocation,
    ) -> impl Future<Output = Result<StateVolume, Reason>> + Send {
        ready(self.0.clone())
    }
}

#[cfg(test)]
struct Refusing;

#[cfg(test)]
impl KeyMinter for Refusing {
    fn mint(
        &self,
        _tags: &TailnetTags,
    ) -> impl Future<Output = Result<AuthKey, TailnetError>> + Send {
        ready(Err(TailnetError::Rejected(Reason::new(&"403"))))
    }
}

#[cfg(test)]
#[derive(Default)]
struct Minter {
    tags: Mutex<Vec<String>>,
    mints: AtomicUsize,
}

#[cfg(test)]
impl KeyMinter for &Minter {
    fn mint(
        &self,
        tags: &TailnetTags,
    ) -> impl Future<Output = Result<AuthKey, TailnetError>> + Send {
        self.mints.fetch_add(1, Ordering::SeqCst);
        let names = tags.iter().map(ToString::to_string);
        self.tags.lock().unwrap().extend(names);
        ready(Ok(AuthKey::new(AUTH_KEY)))
    }
}

#[cfg(test)]
mod joining {
    use super::*;

    fn seat(role: AegisRole) -> NodeSeat {
        NodeSeat::new(node(), role, SidecarImages::default())
    }

    fn node() -> ProjectName {
        ProjectName::for_stack(&StackName::new("agent").unwrap()).unwrap()
    }

    #[test]
    fn a_populated_sidecar_mints_nothing() {
        let minter = Minter::default();
        let joiner = AegisNodes::new(Volume(StateVolume::Populated), Enrollment::new(&minter));
        let key = block_on(joiner.key_for(&seat(AegisRole::Agent))).unwrap();
        assert!(key.is_none());
        assert_eq!(minter.mints.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn an_agent_key_is_tagged_as_an_agent() {
        let minter = Minter::default();
        let joiner = AegisNodes::new(Volume(StateVolume::Empty), Enrollment::new(&minter));
        block_on(joiner.key_for(&seat(AegisRole::Agent))).unwrap();
        assert_eq!(*minter.tags.lock().unwrap(), ["tag:aegis-agent"]);
    }

    #[test]
    fn an_unreadable_state_mints_nothing_and_says_so() {
        let minter = Minter::default();
        let broken = Err(Reason::new(&"docker down"));
        let joiner = AegisNodes::new(Broken(broken), Enrollment::new(&minter));
        let failure = block_on(joiner.key_for(&seat(AegisRole::Agent))).unwrap_err();
        assert!(matches!(failure, BootstrapError::State(_)));
        assert_eq!(minter.mints.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_refused_mint_is_reported_as_a_mint_failure() {
        let joiner = AegisNodes::new(Volume(StateVolume::Empty), Enrollment::new(Refusing));
        let failure = block_on(joiner.key_for(&seat(AegisRole::Agent))).unwrap_err();
        assert!(matches!(failure, BootstrapError::Mint(_)));
    }

    #[test]
    fn an_empty_sidecar_mints_one_key_tagged_with_its_role() {
        let minter = Minter::default();
        let joiner = AegisNodes::new(Volume(StateVolume::Empty), Enrollment::new(&minter));
        let key = block_on(joiner.key_for(&seat(AegisRole::Controller))).unwrap();
        assert!(key.is_some());
        assert_eq!(*minter.tags.lock().unwrap(), ["tag:aegis-controller"]);
    }
}

/// Remembers the tailscale image of every state check.
#[cfg(test)]
#[derive(Default)]
struct Asked(Mutex<Vec<String>>);

#[cfg(test)]
impl StateProbe for &Asked {
    fn probe(
        &self,
        location: &StateLocation,
    ) -> impl Future<Output = Result<StateVolume, Reason>> + Send {
        let image = location.images().tailscale().to_owned();
        self.0.lock().unwrap().push(image);
        ready(Ok(StateVolume::Populated))
    }
}

#[cfg(test)]
mod pinned {
    use super::*;

    #[test]
    fn the_state_check_runs_in_the_image_of_the_seat() {
        let asked = Asked::default();
        let image = ImageRef::new("registry.local/tailscale:v9.9.9").unwrap();
        let images = SidecarImages::from_pins(ImagePins::none().with_tailscale(image));
        let project = ProjectName::for_stack(&StackName::new("agent").unwrap()).unwrap();
        let seat = NodeSeat::new(project, AegisRole::Agent, images);
        let joiner = AegisNodes::new(&asked, Enrollment::new(Refusing));
        block_on(joiner.key_for(&seat)).unwrap();
        assert_eq!(
            *asked.0.lock().unwrap(),
            ["registry.local/tailscale:v9.9.9"]
        );
    }
}
