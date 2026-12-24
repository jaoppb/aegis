//! A [`Teardown`] that removes a stack's decrypted files once it is down.

use aegis_application::{Reason, SecretStore, Teardown};
use aegis_domain::ProjectName;

/// Takes projects down with `down`, then removes what `store` keeps for them.
#[derive(Debug, Clone)]
pub struct DiscardingTeardown<Down, Store> {
    down: Down,
    store: Store,
}

impl<Down, Store> DiscardingTeardown<Down, Store> {
    /// Take down with `down` and discard from `store`.
    #[must_use]
    pub const fn new(down: Down, store: Store) -> Self {
        Self { down, store }
    }
}

impl<Down: Teardown + Sync, Store: SecretStore + Sync> Teardown
    for DiscardingTeardown<Down, Store>
{
    async fn down(&self, project: &ProjectName) -> Result<(), Reason> {
        self.down.down(project).await?;
        let gone = self.store.discard(project).await;
        gone.map_err(|error| Reason::new(&error))
    }
}
