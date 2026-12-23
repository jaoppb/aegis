//! TLS for the controller and the agent: the `ts.net` certificate of the node, kept fresh, and a listener that
//! serves the API over it and sends a plain `http` request to `https`.
//!
//! The certificate comes from the local API of `tailscaled`. Its text, and the key in it, is never
//! logged or put in an error.

mod certificates;
mod error;
mod listener;
mod presented;
mod redirect;
mod serving;

pub use certificates::TailscaleCertificates;
pub use error::TlsError;
pub use listener::{Served, TlsListener};
pub use serving::TlsServing;
