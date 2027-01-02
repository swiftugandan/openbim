//! TLS (`wss://`) configuration using `rustls` 0.23 with the `ring` crypto provider.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, RootCertStore, ServerConfig};

use crate::error::SyncError;

/// Environment variable specifying an optional PEM CA bundle for `wss://` clients.
pub const TLS_CA_ENV: &str = "BIMS_TLS_CA";

// `ring` is used directly (already cached, pure-Rust/minimal build vs aws-lc-sys C/nasm build).
#[allow(deprecated)]
fn ring_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Loads a TLS server configuration from PEM certificate chain and private key files.
pub fn load_server_config(cert_path: &Path, key_path: &Path) -> Result<Arc<ServerConfig>, SyncError> {
    let cert_bytes = fs::read(cert_path)
        .map_err(|e| SyncError::Usage(format!("cannot read TLS certificate `{}`: {e}", cert_path.display())))?;
    let key_bytes = fs::read(key_path)
        .map_err(|e| SyncError::Usage(format!("cannot read TLS private key `{}`: {e}", key_path.display())))?;
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&cert_bytes)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| SyncError::Usage(format!("invalid TLS certificate PEM `{}`: {e}", cert_path.display())))?;
    if certs.is_empty() {
        return Err(SyncError::Usage(format!("TLS certificate `{}` contains no certificates", cert_path.display())));
    }
    let key = PrivateKeyDer::from_pem_slice(&key_bytes)
        .map_err(|e| SyncError::Usage(format!("invalid TLS private key PEM `{}`: {e}", key_path.display())))?;
    let config = ServerConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| SyncError::Net(format!("TLS server protocol error: {e}")))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| SyncError::Usage(format!("TLS certificate/key mismatch: {e}")))?;
    Ok(Arc::new(config))
}

/// Builds a TLS client configuration. Uses `ca_path` if given, else `BIMS_TLS_CA` if set and
/// non-empty, else the bundled Mozilla root certificates (`webpki-roots`).
pub fn load_client_config(ca_path: Option<&Path>) -> Result<Arc<ClientConfig>, SyncError> {
    let env_ca = std::env::var_os(TLS_CA_ENV).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let custom_ca = ca_path.or(env_ca.as_deref());
    let mut roots = RootCertStore::empty();
    if let Some(path) = custom_ca {
        let pem = fs::read(path)
            .map_err(|e| SyncError::Usage(format!("cannot read TLS CA bundle `{}`: {e}", path.display())))?;
        let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&pem)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| SyncError::Usage(format!("invalid TLS CA PEM `{}`: {e}", path.display())))?;
        if certs.is_empty() {
            return Err(SyncError::Usage(format!("TLS CA bundle `{}` contains no certificates", path.display())));
        }
        let (added, _) = roots.add_parsable_certificates(certs);
        if added == 0 {
            return Err(SyncError::Usage(format!("TLS CA bundle `{}` contains no valid certificates", path.display())));
        }
    } else {
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }
    let config = ClientConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| SyncError::Net(format!("TLS client protocol error: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Converts a host (DNS name or IP literal) into a `rustls` [`ServerName`].
pub(crate) fn server_name(host: &str) -> Result<ServerName<'static>, SyncError> {
    ServerName::try_from(host.to_string())
        .map_err(|e| SyncError::Usage(format!("invalid TLS server name `{host}`: {e}")))
}
