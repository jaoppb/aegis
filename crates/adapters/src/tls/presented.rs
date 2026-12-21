//! The certificate the listener presents, which a renewal swaps without a restart.

use std::sync::{Arc, PoisonError, RwLock};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;

use super::TlsError;

/// A certificate and key read from PEM text: the chain, in the order given, and the private key
/// (in any order among them).
///
/// # Errors
///
/// [`TlsError::Unusable`] when the text holds no certificate, no key or a key `rustls` cannot sign
/// with.
pub(super) fn certified_from(pem: &[u8]) -> Result<CertifiedKey, TlsError> {
    let chain = CertificateDer::pem_slice_iter(pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| TlsError::Unusable)?;
    if chain.is_empty() {
        return Err(TlsError::Unusable);
    }
    let key = PrivateKeyDer::from_pem_slice(pem).map_err(|_| TlsError::Unusable)?;
    let signer =
        rustls::crypto::ring::sign::any_supported_type(&key).map_err(|_| TlsError::Unusable)?;
    Ok(CertifiedKey::new(chain, signer))
}

/// The certificate every handshake presents now.
#[derive(Debug, Clone)]
pub(super) struct Presented(Arc<RwLock<Arc<CertifiedKey>>>);

impl Presented {
    pub(super) fn new(certified: CertifiedKey) -> Self {
        Self(Arc::new(RwLock::new(Arc::new(certified))))
    }

    /// Present `certified` from the next handshake on; connections already made keep theirs.
    pub(super) fn replace(&self, certified: CertifiedKey) {
        let mut current = self.0.write().unwrap_or_else(PoisonError::into_inner);
        *current = Arc::new(certified);
    }
}

impl ResolvesServerCert for Presented {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let current = self.0.read().unwrap_or_else(PoisonError::into_inner);
        Some(Arc::clone(&current))
    }
}
