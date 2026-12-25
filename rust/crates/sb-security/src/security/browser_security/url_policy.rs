//! URL validation against the configured allow and block lists (`browser-security.ts`).

use sb_js::Regex;
use sb_js::whatwg_url::parse_url;
use sb_log::get_logger;

use super::ip_class::{is_forbidden_address, normalize_ip_literal, strip_brackets};
use crate::Error;

#[derive(Clone, Debug)]
pub struct BrowserSecurityConfig {
    /// Regex sources; empty allows all (except blocked).
    pub allowed_url_patterns: Vec<String>,
    /// Regex sources; they take precedence over the allowed ones.
    pub blocked_url_patterns: Vec<String>,
    pub block_localhost: bool,
    pub block_file_protocol: bool,
    pub block_data_protocol: bool,
    pub block_javascript_protocol: bool,
    pub max_navigation_time_ms: f64,
    pub max_screenshot_size_mb: f64,
    pub max_download_size_mb: f64,
    pub max_concurrent_sessions: f64,
    pub max_operations_per_minute: f64,
}

impl Default for BrowserSecurityConfig {
    /// `DEFAULT_SECURITY_CONFIG`.
    fn default() -> Self {
        Self {
            allowed_url_patterns: Vec::new(),
            blocked_url_patterns: [
                // Common admin panels
                r"\/admin",
                r"\/wp-admin",
                r"\/phpmyadmin",
                r"\/server-status",
                // Internal paths
                r"\.git\/",
                r"\.env",
                r"\.ssh\/",
                r"\/etc\/",
                r"\/proc\/",
                r"\/sys\/",
            ]
            .map(str::to_owned)
            .to_vec(),
            block_localhost: true,
            block_file_protocol: true,
            block_data_protocol: true,
            block_javascript_protocol: true,
            max_navigation_time_ms: 30000.0,
            max_screenshot_size_mb: 10.0,
            max_download_size_mb: 50.0,
            max_concurrent_sessions: 5.0,
            max_operations_per_minute: 60.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlValidationResult {
    pub valid: bool,
    pub reason: Option<String>,
}

impl UrlValidationResult {
    fn refused(reason: impl Into<String>) -> Self {
        Self {
            valid: false,
            reason: Some(reason.into()),
        }
    }
}

const REBINDING_HOST_SUFFIXES: [&str; 5] = [
    "nip.io",
    "sslip.io",
    "xip.io",
    "localtest.me",
    "localhost.direct",
];

/// A hostname that is an IP literal in a forbidden range. A plain name is left to the
/// resolved-target policy.
fn is_private_ip(host: &str) -> bool {
    normalize_ip_literal(host).is_some_and(|literal| is_forbidden_address(&literal))
}

/// `new RegExp(pattern, "i").test(url)`; `None` is what the original catches.
fn matches(pattern: &str, url: &str) -> Option<bool> {
    Regex::new(pattern, "i")
        .and_then(|mut re| re.test(url))
        .ok()
}

/// `validateUrlWithConfig`; the error is `getLogger()` with no logger made.
pub fn validate_url_with_config(
    url: &str,
    config: &BrowserSecurityConfig,
) -> Result<UrlValidationResult, Error> {
    let logger = get_logger()?;
    let refused = |reason: &str| Ok(UrlValidationResult::refused(reason));

    let Some(parsed) = parse_url(url, None) else {
        return refused("Invalid URL: Invalid URL");
    };
    let protocol = parsed.protocol.as_str();

    if config.block_file_protocol && protocol == "file:" {
        return refused("file:// protocol is blocked");
    }
    if config.block_data_protocol && protocol == "data:" {
        return refused("data:// protocol is blocked");
    }
    if config.block_javascript_protocol && protocol == "javascript:" {
        return refused("javascript:// protocol is blocked");
    }
    // Only http/https for navigation, unless file is explicitly allowed.
    if !matches!(protocol, "http:" | "https:")
        && !(protocol == "file:" && !config.block_file_protocol)
    {
        return refused(&format!("Protocol \"{protocol}\" is not allowed"));
    }

    if config.block_localhost {
        let hostname = sb_js::to_lower_case(&parsed.hostname);
        let host = strip_brackets(&hostname);
        if matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0" | "::1")
            || host.ends_with(".localhost")
            || host.ends_with(".local")
        {
            return refused("Localhost access is blocked");
        }
        if REBINDING_HOST_SUFFIXES.iter().any(|suffix| {
            host.strip_suffix(suffix)
                .is_some_and(|before| before.is_empty() || before.ends_with('.'))
        }) {
            return refused("DNS rebinding host is blocked");
        }
        if is_private_ip(host) {
            return refused("Private IP range access is blocked");
        }
    }

    for pattern in &config.blocked_url_patterns {
        match matches(pattern, url) {
            Some(true) => return refused(&format!("URL matches blocked pattern: {pattern}")),
            Some(false) => {}
            None => {
                let _ = logger.warn(format!("Invalid blocked URL pattern: {pattern}"), None);
            }
        }
    }

    if !config.allowed_url_patterns.is_empty() {
        let matched = config.allowed_url_patterns.iter().any(|pattern| {
            matches(pattern, url).unwrap_or_else(|| {
                let _ = logger.warn(format!("Invalid allowed URL pattern: {pattern}"), None);
                false
            })
        });
        if !matched {
            return refused("URL does not match any allowed pattern");
        }
    }

    Ok(UrlValidationResult {
        valid: true,
        reason: None,
    })
}
