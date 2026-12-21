//! What the `aegis` command line shows an operator.
//!
//! The text and the verdict of `validate`, `status`, `diff`, `sync` and `updates` are built from the desired
//! state of a checkout and the answers of the controller. Nothing here does IO except
//! [`load_checkout`], so every command is tested on values.

mod checkout;
mod decrypting;
mod diff;
mod history;
mod identity;
mod markers;
mod page;
mod restore;
mod restore_error;
mod stacks;
mod status;
mod sync;
mod updates;
mod validate;

pub use checkout::{CheckoutError, load_checkout, load_checkout_with};
pub use diff::diff;
pub use identity::{Identity, IdentityError};
pub use markers::{HostMarkers, cleared, markers};
pub use page::{Finding, Rendered};
pub use restore::{Answer, Asker, Consent, Plan, Terms, Wanted, list, restore};
pub use restore_error::RestoreError;
pub use status::{status, status_with_markers};
pub use sync::sync;
pub use updates::updates;
pub use validate::validate;
