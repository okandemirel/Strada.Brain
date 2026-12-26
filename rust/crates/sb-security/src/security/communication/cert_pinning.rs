//! Certificate pins: of one certificate, and of the hosts a `TlsSecurityManager` knows.

use std::cell::RefCell;
use std::rc::Rc;

use openssl::sha::sha256;
use sb_js::json::Value;
use sb_log::{Meta, MetaValue, logger::date_value};

use super::tls_config::TlsSecurityManager;
use crate::security::bytes::{base64, hex};
use crate::security::entropy::now;

#[derive(Clone, Debug, PartialEq)]
pub struct PinnedCertificate {
    /// SHA-256, in hex.
    pub fingerprint: String,
    pub hostname: String,
    /// The `Date`, in milliseconds.
    pub expires_at: f64,
    pub issuer: Option<String>,
    pub subject: Option<String>,
}

/// What `verifyCertificate` reads of a certificate.
#[derive(Clone, Debug, PartialEq)]
pub struct CertificateInfo {
    pub subject: String,
    pub issuer: String,
    /// The `Date`, in milliseconds.
    pub valid_from: f64,
    /// The `Date`, in milliseconds.
    pub valid_to: f64,
    pub fingerprint: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SecureConnectionResult {
    pub secure: bool,
    pub protocol: Option<String>,
    pub cipher: Option<String>,
    pub certificate: Option<CertificateInfo>,
    pub error: Option<String>,
    pub pinned: Option<bool>,
}

/// Extract the public key fingerprint of a certificate.
pub fn extract_public_key_fingerprint(cert: &[u8]) -> String {
    base64(&sha256(cert))
}

/// Generate a certificate pin (SPKI hash).
pub fn generate_certificate_pin(cert: &[u8]) -> String {
    format!("sha256/{}", base64(&sha256(cert)))
}

/// Simplified parsing: the fingerprint is the only thing read from the certificate.
fn parse_certificate(cert: &[u8]) -> CertificateInfo {
    let fingerprint = hex(&sha256(cert));
    CertificateInfo {
        subject: "unknown".to_owned(),
        issuer: "unknown".to_owned(),
        valid_from: now(),
        valid_to: now() + 365.0 * 24.0 * 60.0 * 60.0 * 1000.0,
        fingerprint,
    }
}

impl TlsSecurityManager {
    /// Pin a certificate for a hostname. The pin stays the caller's: a later change of it counts.
    pub fn pin_certificate(&mut self, pin: Rc<RefCell<PinnedCertificate>>) {
        let cert = pin.borrow();
        let meta: Meta = [
            ("hostname", cert.hostname.as_str()),
            ("fingerprint", cert.fingerprint.as_str()),
        ]
        .into_iter()
        .map(|(k, v)| (k, MetaValue::from(v)))
        .collect();
        self.pinned_certificates
            .replace(cert.hostname.clone(), Rc::clone(&pin));
        self.info("Certificate pinned", Some(meta));
    }

    /// Unpin a certificate.
    pub fn unpin_certificate(&mut self, hostname: &str) -> bool {
        let deleted = self.pinned_certificates.remove(hostname).is_some();
        if deleted {
            let mut meta = Meta::new();
            meta.insert("hostname", hostname);
            self.info("Certificate unpinned", Some(meta));
        }
        deleted
    }

    /// Verify a certificate against the pinned ones.
    pub fn verify_certificate(&self, hostname: &str, certificate: &[u8]) -> SecureConnectionResult {
        let cert_info = parse_certificate(certificate);
        let fingerprint = hex(&sha256(certificate));

        let Some(pinned) = self.pinned_certificates.get(hostname) else {
            // No pinning for this host, just return the information.
            return SecureConnectionResult {
                secure: true,
                certificate: Some(cert_info),
                pinned: Some(false),
                ..SecureConnectionResult::default()
            };
        };

        let pinned = pinned.borrow();
        if pinned.fingerprint != fingerprint {
            let meta: Meta = [
                ("hostname", hostname),
                ("expected", pinned.fingerprint.as_str()),
                ("actual", fingerprint.as_str()),
            ]
            .into_iter()
            .map(|(k, v)| (k, MetaValue::Data(Value::String(v.into()))))
            .collect();
            self.error("Certificate pinning mismatch", meta);
            return SecureConnectionResult {
                secure: false,
                error: Some("Certificate pinning failed - possible MITM attack".to_owned()),
                ..SecureConnectionResult::default()
            };
        }

        // Check expiration.
        if now() > pinned.expires_at {
            let mut meta = Meta::new();
            meta.insert("hostname", hostname);
            meta.insert("expiredAt", date_value(pinned.expires_at));
            self.warn("Pinned certificate has expired", meta);
        }

        SecureConnectionResult {
            secure: true,
            certificate: Some(cert_info),
            pinned: Some(true),
            ..SecureConnectionResult::default()
        }
    }
}
