//! The teardown that removes a stack's decrypted files: the real tmpfs store and a fake Compose.

use std::future::{Future, ready};
use std::path::PathBuf;

use aegis_adapters::{DiscardingTeardown, TmpfsStore};
use aegis_application::{Reason, SecretStore, Slot, Teardown};
use aegis_domain::{ProjectName, Secret, SecretName, SlotName, StackName};

#[cfg(test)]
struct Compose(Option<&'static str>);

#[cfg(test)]
impl Teardown for Compose {
    fn down(&self, _project: &ProjectName) -> impl Future<Output = Result<(), Reason>> + Send {
        ready(self.0.map_or(Ok(()), |text| Err(Reason::new(&text))))
    }
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Take down a stack with a kept secret, and say whether the secret is still there.
#[cfg(test)]
async fn secret_survives(name: &str, failure: Option<&'static str>) -> bool {
    let root = PathBuf::from("/dev/shm").join(format!("aegis-down-{}-{name}", std::process::id()));
    let store = TmpfsStore::rooted_at(&root);
    let project = ProjectName::for_stack(&StackName::new("web").unwrap()).unwrap();
    let slot = Slot::new(
        project.clone(),
        SlotName::kept(&SecretName::new("token").unwrap()),
    );
    store.place(&slot, &Secret::new("s3cr3t")).await.unwrap();
    let down = DiscardingTeardown::new(Compose(failure), store);
    assert_eq!(down.down(&project).await.is_err(), failure.is_some());
    let survived = tokio::fs::try_exists(root.join("aegis-web/secret-token"))
        .await
        .unwrap();
    tokio::fs::remove_dir_all(&root).await.ok();
    survived
}

#[test]
fn a_stack_that_is_down_loses_its_decrypted_files() {
    runtime().block_on(async { assert!(!secret_survives("down", None).await) });
}

#[test]
fn a_stack_that_could_not_be_taken_down_keeps_them() {
    runtime().block_on(async { assert!(secret_survives("stuck", Some("boom")).await) });
}
