//! Origin/Referer validation for the portal, the dashboard and their WebSocket servers
//! (`origin-validation.ts`).

use sb_js::number::number_to_string;
use sb_js::whatwg_url::{WhatwgUrl, parse_url};

const LOCALHOST_HOSTNAMES: [&str; 4] = ["localhost", "127.0.0.1", "::1", "[::1]"];

#[derive(Clone, Debug, Default)]
pub struct OriginCheckOptions {
    /// The port the server being protected listens on.
    pub self_port: f64,
    /// Further loopback ports whose pages are trusted.
    pub extra_ports: Vec<f64>,
    /// Matched against the origin's bare hostname and its `host:port`.
    pub allowed_hosts: Vec<String>,
    /// Complete origins: scheme, host and port must all match.
    pub trusted_origins: Vec<String>,
}

/// The origin's effective port: explicit, else the scheme's default.
pub fn effective_origin_port(url: &WhatwgUrl) -> &str {
    if !url.port.is_empty() {
        return &url.port;
    }
    match url.protocol.as_str() {
        "http:" | "ws:" => "80",
        "https:" | "wss:" => "443",
        _ => "",
    }
}

/// An origin as `scheme://host:port` with the default port made explicit.
pub fn normalize_origin(value: &str) -> Option<String> {
    let parsed = parse_url(value, None)?;
    let port = effective_origin_port(&parsed);
    if port.is_empty() {
        return None;
    }
    Some(format!("{}//{}:{port}", parsed.protocol, parsed.hostname))
}

/// Validates an Origin (or Referer) header against the protected server's own origin.
pub fn is_allowed_origin(origin: Option<&str>, options: &OriginCheckOptions) -> bool {
    // Non-browser clients (truly absent header).
    let Some(origin) = origin else { return true };
    if origin.is_empty() || origin == "null" {
        return false;
    }
    let Some(parsed) = parse_url(origin, None) else {
        return false;
    };

    if !options.trusted_origins.is_empty()
        && let Some(normalized) = normalize_origin(origin)
        && options
            .trusted_origins
            .iter()
            .any(|trusted| normalize_origin(trusted).as_ref() == Some(&normalized))
    {
        return true;
    }

    if options
        .allowed_hosts
        .iter()
        .any(|allowed| *allowed == parsed.hostname || *allowed == parsed.host)
    {
        return true;
    }

    if !LOCALHOST_HOSTNAMES.contains(&parsed.hostname.as_str()) {
        return false;
    }

    let port = effective_origin_port(&parsed);
    port == number_to_string(options.self_port)
        || options
            .extra_ports
            .iter()
            .any(|&extra| number_to_string(extra) == port)
}
