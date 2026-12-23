//! Tailscale's two APIs.
//!
//! The cloud HTTP API is held only by the controller: the OAuth client-credentials exchange,
//! single-use tagged auth keys and device deletion. The local API of `tailscaled` answers the
//! controller and the agents about their own node and their peers.

mod client;
mod credentials;
pub mod local;
mod refusal;
mod wire;

pub use client::{StackNodes, TailscaleApi};
pub use credentials::{ClientId, ClientSecret, OAuthCredentials};
pub(crate) use local::Answer;
pub use local::{LocalApi, LocalApiError};
