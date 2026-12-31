//! The TLS of this process's connections to Slack.

use rustls_pki_types::CertificateDer;
use rustls_pki_types::pem::PemObject;

use super::SlackError;

/// Mozilla's roots plus `NODE_EXTRA_CA_CERTS`.
pub fn client_config() -> Result<rustls::ClientConfig, SlackError> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let extra = sb_log::runtime_paths::startup_env_var_os("NODE_EXTRA_CA_CERTS")
        .filter(|path| !path.is_empty())
        .and_then(|path| CertificateDer::pem_file_iter(path).ok());
    for certificate in extra.into_iter().flatten().flatten() {
        // One that cannot be a root is passed over.
        let _ = roots.add(certificate);
    }
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| SlackError::new(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth())
}
