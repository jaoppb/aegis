//! Why a certificate could not be had.

use aegis_application::{OwnNamesError, Reason};

/// The node's certificate could not be fetched or used. The texts are fixed: what `tailscaled`
/// answered can carry key material, so it never reaches an error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TlsError {
    /// The node's own name could not be read.
    #[error("cannot read the node's own name: {0}")]
    Name(#[from] OwnNamesError),
    /// The node has no `MagicDNS` name, so no certificate can be issued.
    #[error("the node has no MagicDNS name to get a certificate for")]
    Unnamed,
    /// `tailscaled` did not answer the certificate request.
    #[error("cannot reach tailscaled for the certificate: {0}")]
    Unavailable(Reason),
    /// `tailscaled` refused the certificate to the user the controller or agent runs as.
    #[error(
        "tailscaled denied the certificate: the user the controller or agent runs as must be root or the Tailscale operator (tailscale set --operator=<user>), see docs/controller.md and docs/agent.md"
    )]
    Denied,
    /// HTTPS certificates are not enabled for the tailnet.
    #[error(
        "tailscaled cannot get the certificate: HTTPS certificates are not enabled for the tailnet: turn on HTTPS Certificates on the DNS page of the Tailscale admin console, see docs/tailscale-acl.md"
    )]
    Disabled,
    /// `tailscaled` could not get the certificate for another reason.
    #[error(
        "tailscaled could not get the certificate: enable HTTPS certificates for the tailnet and check its logs"
    )]
    Refused,
    /// What `tailscaled` answered is not a usable certificate and key.
    #[error("tailscaled answered no usable certificate and key")]
    Unusable,
}
