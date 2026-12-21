//! Why a certificate could not be had.

use aegis_application::{OwnNamesError, Reason};

/// The node's certificate could not be fetched or used. The texts are fixed: what `tailscale`
/// printed can carry key material, so it never reaches an error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TlsError {
    /// The node's own name could not be read.
    #[error("cannot read the node's own name: {0}")]
    Name(#[from] OwnNamesError),
    /// The node has no `MagicDNS` name, so no certificate can be issued.
    #[error("the node has no MagicDNS name to get a certificate for")]
    Unnamed,
    /// `tailscale cert` could not be run.
    #[error("cannot run tailscale cert: {0}")]
    Unavailable(Reason),
    /// `tailscale cert` failed, usually because HTTPS certificates are not enabled for the tailnet.
    #[error("tailscale cert failed: enable HTTPS certificates for the tailnet and check its logs")]
    Refused,
    /// What `tailscale cert` printed is not a usable certificate and key.
    #[error("tailscale cert printed no usable certificate and key")]
    Unusable,
}
