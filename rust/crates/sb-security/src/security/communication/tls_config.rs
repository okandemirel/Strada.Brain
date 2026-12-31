//! `TlsSecurityManager`: server options, response headers and what counts as secure.

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_js::number::number_to_string;
use sb_log::{Logger, Meta, get_logger, logger::error_value, node_fs};
use sb_rt::common::rename::FsError;

use super::cert_pinning::PinnedCertificate;
use crate::Error;

/// Modern TLS 1.3 cipher suites.
pub const TLS13_CIPHERS: [&str; 3] = [
    "TLS_AES_256_GCM_SHA384",
    "TLS_CHACHA20_POLY1305_SHA256",
    "TLS_AES_128_GCM_SHA256",
];

/// Secure TLS 1.2 cipher suites (no weak ciphers).
pub const TLS12_CIPHERS: [&str; 8] = [
    "ECDHE-ECDSA-AES256-GCM-SHA384",
    "ECDHE-RSA-AES256-GCM-SHA384",
    "ECDHE-ECDSA-CHACHA20-POLY1305",
    "ECDHE-RSA-CHACHA20-POLY1305",
    "ECDHE-ECDSA-AES128-GCM-SHA256",
    "ECDHE-RSA-AES128-GCM-SHA256",
    "ECDHE-ECDSA-AES256-SHA384",
    "ECDHE-RSA-AES256-SHA384",
];

/// Forbidden cipher suites (weak/deprecated).
pub const FORBIDDEN_CIPHERS: [&str; 14] = [
    "NULL", "eNULL", "aNULL", "MD5", "SHA", "DES", "3DES", "RC4", "EXPORT", "LOW", "SSLv2",
    "SSLv3", "TLSv1", "TLSv1.1",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsVersion {
    V12,
    V13,
}

impl TlsVersion {
    pub fn as_str(self) -> &'static str {
        match self {
            TlsVersion::V12 => "TLSv1.2",
            TlsVersion::V13 => "TLSv1.3",
        }
    }
}

/// `Partial<TlsConfig>`: a field that is `None` takes the default.
#[derive(Clone, Debug, Default)]
pub struct TlsConfig {
    pub cert_path: Option<String>,
    pub key_path: Option<String>,
    pub ca_path: Option<String>,
    pub cert_chain_path: Option<String>,
    pub min_version: Option<TlsVersion>,
    pub max_version: Option<TlsVersion>,
    /// OpenSSL format. The caller's own list: what it adds later counts.
    pub cipher_suites: Option<Rc<RefCell<Vec<String>>>>,
    pub request_cert: Option<bool>,
    pub reject_unauthorized: Option<bool>,
    pub hsts_enabled: Option<bool>,
    /// Seconds.
    pub hsts_max_age: Option<f64>,
    pub hsts_include_subdomains: Option<bool>,
    pub hsts_preload: Option<bool>,
}

/// The `SecureServerOptions` that `getHttpsOptions` builds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HttpsOptions {
    pub min_version: &'static str,
    pub max_version: Option<&'static str>,
    pub cert: Option<Vec<u8>>,
    pub key: Option<Vec<u8>>,
    pub ca: Option<Vec<u8>>,
    pub ciphers: String,
    pub request_cert: Option<bool>,
    pub reject_unauthorized: Option<bool>,
}

pub struct TlsSecurityManager {
    config: TlsConfig,
    pub(super) pinned_certificates: LinkedHashMap<String, Rc<RefCell<PinnedCertificate>>>,
    logger: &'static Logger,
}

fn default_ciphers() -> impl Iterator<Item = &'static str> {
    TLS13_CIPHERS.into_iter().chain(TLS12_CIPHERS)
}

/// A string that is there and not empty.
fn path(option: &Option<String>) -> Option<&str> {
    option.as_deref().filter(|p| !p.is_empty())
}

/// The code of the `TypeError` for a path with a NUL in it.
const NULL_BYTE: &str = "ERR_INVALID_ARG_VALUE";

/// `readFileSync(path)`, with what Node's error says.
fn read_file(path: &str) -> Result<Vec<u8>, FsError> {
    if path.contains('\0') {
        return Err(FsError {
            code: NULL_BYTE.to_owned(),
            message: node_fs::null_byte_path("path", path),
        });
    }
    fs::read(node_fs::named(path)).map_err(|mut error| {
        // Windows refuses `std`'s open of a directory, where Node's takes it.
        if cfg!(windows) && fs::metadata(node_fs::named(path)).is_ok_and(|found| found.is_dir()) {
            error = node_fs::node_error("EISDIR");
        }
        // A directory opens; it is the read that fails, and Node names no path then.
        if node_fs::code(&error) == "EISDIR" {
            FsError::new(&error, "read")
        } else {
            FsError::new(&error, &format!("open '{path}'"))
        }
    })
}

fn failure(error: &FsError) -> Meta {
    let name = if error.code == NULL_BYTE {
        "TypeError"
    } else {
        "Error"
    };
    let mut meta = Meta::new();
    meta.insert(
        "error",
        error_value(
            name,
            error.message.as_str(),
            None,
            Some(error.code.as_str().into()),
            None,
        ),
    );
    meta
}

impl TlsSecurityManager {
    pub fn new(config: TlsConfig) -> Result<Self, Error> {
        let logger = get_logger()?;
        Ok(Self {
            config,
            pinned_certificates: LinkedHashMap::new(),
            logger,
        })
    }

    // A transport that fails to take a line fails nothing here.
    pub(super) fn info(&self, message: &str, meta: Option<Meta>) {
        let _ = self.logger.info(message, meta);
    }

    pub(super) fn warn(&self, message: &str, meta: Meta) {
        let _ = self.logger.warn(message, Some(meta));
    }

    pub(super) fn error(&self, message: &str, meta: Meta) {
        let _ = self.logger.error(message, Some(meta));
    }

    fn min_version(&self) -> TlsVersion {
        self.config.min_version.unwrap_or(TlsVersion::V12)
    }

    /// Node's HTTPS server options with hardening.
    pub fn get_https_options(&self) -> Result<HttpsOptions, Error> {
        let mut options = HttpsOptions {
            min_version: self.min_version().as_str(),
            max_version: self.config.max_version.map(TlsVersion::as_str),
            ..HttpsOptions::default()
        };

        // Load certificates.
        if let (Some(cert), Some(key)) = (path(&self.config.cert_path), path(&self.config.key_path))
        {
            let loaded = read_file(cert).and_then(|cert| {
                options.cert = Some(cert);
                options.key = Some(read_file(key)?);
                Ok(())
            });
            match loaded {
                Ok(()) => self.info("TLS certificates loaded", None),
                Err(error) => {
                    self.error("Failed to load TLS certificates", failure(&error));
                    return Err(Error::TlsCertificates);
                }
            }
        }

        if let Some(ca) = path(&self.config.ca_path) {
            match read_file(ca) {
                Ok(ca) => options.ca = Some(ca),
                Err(error) => self.error("Failed to load CA certificate", failure(&error)),
            }
        }

        // Set secure cipher suites.
        options.ciphers = match &self.config.cipher_suites {
            Some(suites) => suites.borrow().join(":"),
            None => default_ciphers().collect::<Vec<_>>().join(":"),
        };

        // Client certificate handling.
        if self.config.request_cert.unwrap_or(false) {
            options.request_cert = Some(true);
            options.reject_unauthorized = Some(self.config.reject_unauthorized.unwrap_or(true));
        }

        Ok(options)
    }

    /// The HSTS header value.
    pub fn get_hsts_header(&self) -> String {
        if !self.config.hsts_enabled.unwrap_or(true) {
            return String::new();
        }

        let max_age = self.config.hsts_max_age.unwrap_or(31_536_000.0);
        let mut header = format!("max-age={}", number_to_string(max_age));

        if self.config.hsts_include_subdomains.unwrap_or(true) {
            header.push_str("; includeSubDomains");
        }

        if self.config.hsts_preload.unwrap_or(false) {
            header.push_str("; preload");
        }

        header
    }

    /// Secure headers of an HTTP response, in order; an empty one is left out.
    pub fn get_security_headers(&self) -> Vec<(&'static str, String)> {
        let mut headers = vec![
            ("Strict-Transport-Security", self.get_hsts_header()),
            ("X-Content-Type-Options", "nosniff".to_owned()),
            ("X-Frame-Options", "DENY".to_owned()),
            ("X-XSS-Protection", "1; mode=block".to_owned()),
            (
                "Referrer-Policy",
                "strict-origin-when-cross-origin".to_owned(),
            ),
            ("Content-Security-Policy", csp_header()),
            (
                "Permissions-Policy",
                "geolocation=(), microphone=(), camera=()".to_owned(),
            ),
        ];
        headers.retain(|(_, value)| !value.is_empty());
        headers
    }

    /// Check if a TLS version is acceptable.
    pub fn is_tls_version_acceptable(&self, version: &str) -> bool {
        let rank = |version: &str| match version {
            "TLSv1.2" => Some(1),
            "TLSv1.3" => Some(2),
            _ => None,
        };
        rank(version).is_some_and(|actual| Some(actual) >= rank(self.min_version().as_str()))
    }

    /// Check if a cipher suite is secure.
    pub fn is_cipher_secure(&self, cipher: &str) -> bool {
        // Check against forbidden ciphers.
        let lower = sb_js::to_lower_case(cipher);
        if FORBIDDEN_CIPHERS
            .iter()
            .any(|forbidden| lower.contains(&sb_js::to_lower_case(forbidden)))
        {
            return false;
        }

        // Check against the allowed list if specified.
        if let Some(suites) = &self.config.cipher_suites {
            return suites.borrow().iter().any(|s| s == cipher);
        }

        // Check against secure defaults.
        default_ciphers().any(|s| s == cipher)
    }
}

fn csp_header() -> String {
    [
        "default-src 'self'",
        "script-src 'self'",
        "style-src 'self' 'unsafe-inline'",
        "img-src 'self' data:",
        "font-src 'self'",
        "connect-src 'self'",
        "frame-ancestors 'none'",
        "base-uri 'self'",
        "form-action 'self'",
    ]
    .join("; ")
}
