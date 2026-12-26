//! `validateCertificateChain`, over the same OpenSSL calls Node's `X509Certificate` makes.

use openssl::hash::MessageDigest;
use openssl::x509::{X509, X509Ref, X509VerifyResult};

use super::openssl_calls::{is_ca, read_certificate};
use crate::Error;

/// What `validateCertificateChain` answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainValidation {
    pub valid: bool,
    pub error: Option<String>,
}

fn invalid(error: impl Into<String>) -> ChainValidation {
    ChainValidation {
        valid: false,
        error: Some(error.into()),
    }
}

/// `certificate.verify(issuer.publicKey)`; `Err` where the getter of the key throws.
fn signed_by(certificate: &X509Ref, issuer: &X509Ref) -> Result<bool, String> {
    let key = issuer.public_key().map_err(|stack| {
        stack
            .errors()
            .first()
            .map_or_else(String::new, node_message)
    })?;
    // Anything but 1 is "not signed by it", also an error of OpenSSL's.
    Ok(certificate.verify(&key).unwrap_or(false))
}

/// The message Node gives an error of OpenSSL's.
fn node_message(error: &openssl::error::Error) -> String {
    format!(
        "error:{:08X}:{}::{}",
        error.code(),
        error.library().unwrap_or_default(),
        error.reason().unwrap_or_default()
    )
}

fn parse_all(certs: &[&[u8]], what: &str) -> Result<Vec<X509>, Error> {
    certs
        .iter()
        .enumerate()
        .map(|(index, cert)| {
            read_certificate(cert).ok_or_else(|| Error::NotACertificate(format!("{what} {index}")))
        })
        .collect()
}

fn verify_cert_signature(cert: &X509Ref, issuer: &X509Ref) -> bool {
    // Each is read again from its DER, which holds no trust settings.
    let again = |c: &X509Ref| c.to_der().ok().and_then(|der| read_certificate(&der));
    let (Some(certificate), Some(issuer)) = (again(cert), again(issuer)) else {
        return false;
    };
    signed_by(&certificate, &issuer).unwrap_or(false)
}

fn fingerprint(cert: &X509Ref) -> Result<Vec<u8>, Error> {
    Ok(cert.digest(MessageDigest::sha256())?.to_vec())
}

/// Validate a certificate chain, leaf first, each certificate PEM or DER.
pub fn validate_certificate_chain(
    certs: &[&[u8]],
    trusted_cas: &[&[u8]],
) -> Result<ChainValidation, Error> {
    if certs.is_empty() {
        return Ok(invalid("Empty certificate chain"));
    }

    if trusted_cas.is_empty() {
        return Ok(invalid("No trusted CA certificates configured"));
    }

    let chain = parse_all(certs, "Certificate")?;
    let trusted = parse_all(trusted_cas, "Trusted CA")?;

    // Simplified validation.
    for (i, pair) in chain.windows(2).enumerate() {
        let [cert, issuer] = pair else { continue };
        if issuer.issued(cert) != X509VerifyResult::OK {
            return Ok(invalid(format!(
                "Certificate {i} issuer does not match next certificate in chain"
            )));
        }

        if !verify_cert_signature(cert, issuer) {
            return Ok(invalid(format!(
                "Certificate {i} signature verification failed"
            )));
        }
    }

    // Verify the root against the trusted CAs.
    let Some(root) = chain.last() else {
        return Ok(invalid("Empty certificate chain"));
    };

    if !is_ca(root) {
        return Ok(invalid("Root certificate is not a certificate authority"));
    }

    match signed_by(root, root) {
        Ok(true) => {}
        Ok(false) => return Ok(invalid("Root certificate signature verification failed")),
        Err(message) => return Ok(invalid(message)),
    }

    let wanted = fingerprint(root)?;
    let mut is_trusted = false;
    for ca in &trusted {
        if fingerprint(ca)? == wanted {
            is_trusted = true;
            break;
        }
    }

    if !is_trusted {
        return Ok(invalid("Root certificate not trusted"));
    }

    Ok(ChainValidation {
        valid: true,
        error: None,
    })
}
