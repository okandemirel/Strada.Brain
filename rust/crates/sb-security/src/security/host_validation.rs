//! Host-header validation shared by every HTTP listener (`host-validation.ts`).

use std::net::{Ipv4Addr, Ipv6Addr};

use sb_js::json::{self, Object, Value};
use sb_js::to_lower_case;
use sb_js::whatwg_url::parse_url;

use crate::re::{fixed, units};

/// The environment variable naming extra hostnames every listener serves.
pub const HTTP_ALLOWED_HOSTS_ENV: &str = "HTTP_ALLOWED_HOSTS";

#[derive(Clone, Debug, Default)]
pub struct HostCheckOptions {
    /// A bare hostname (any port), `host:port` (that port only), or a complete origin.
    pub allowed_hosts: Vec<String>,
    /// Complete origins the listener already trusts; their hostnames are served.
    pub trusted_origins: Vec<String>,
}

struct ParsedHost {
    /// Lowercased; an IPv6 literal keeps its brackets.
    hostname: String,
    port: Option<String>,
}

fixed!(
    HOST,
    r"^(\[[0-9a-f:.]+\]|[a-z0-9._-]+)(?::(\d{1,5}))?$",
    "i"
);

fn is_bracketed_ipv6(hostname: &str) -> bool {
    let inner = hostname.strip_prefix('[').unwrap_or(hostname);
    let inner = inner.strip_suffix(']').unwrap_or(inner);
    inner.parse::<Ipv6Addr>().is_ok()
}

/// `host[:port]` in the strict shape a browser sends.
fn parse_host(value: &str) -> Option<ParsedHost> {
    let value = units(sb_js::trim(value));
    let mut re = HOST.clone();
    // Out of stack is not reachable: the expression has no nesting to recurse on.
    let found = re.try_exec(&value).ok().flatten()?;
    let group = |at: usize| found.group(&value, at).map(String::from_utf16_lossy);
    let hostname = to_lower_case(&group(1)?);
    if hostname.starts_with('[') && !is_bracketed_ipv6(&hostname) {
        return None;
    }
    Some(ParsedHost {
        hostname,
        port: group(2),
    })
}

/// A configured entry: a complete origin names its hostname only.
fn parse_configured_host(entry: &str) -> Option<ParsedHost> {
    let trimmed = sb_js::trim(entry);
    if trimmed.contains("://") {
        let hostname = to_lower_case(&parse_url(trimmed, None)?.hostname);
        return (!hostname.is_empty()).then_some(ParsedHost {
            hostname,
            port: None,
        });
    }
    parse_host(trimmed)
}

fn is_ip_literal(hostname: &str) -> bool {
    if hostname.starts_with('[') {
        return is_bracketed_ipv6(hostname);
    }
    hostname.parse::<Ipv4Addr>().is_ok()
}

/// The comma-separated `HTTP_ALLOWED_HOSTS` list with malformed entries dropped, and a
/// `BIND_HOST` that is a hostname. `env` reads the process environment.
pub fn resolve_allowed_hosts(env: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let listed = env(HTTP_ALLOWED_HOSTS_ENV).unwrap_or_default();
    let bind = env("BIND_HOST").unwrap_or_default();
    listed
        .split(',')
        .chain([bind.as_str()])
        .map(sb_js::trim)
        .filter(|entry| !entry.is_empty() && parse_configured_host(entry).is_some())
        .map(str::to_owned)
        .collect()
}

/// Whether a request's Host header names this deployment. `host` is `req.headers.host`.
pub fn is_allowed_host_header(host: Option<&str>, options: &HostCheckOptions) -> bool {
    let Some(host) = host else { return true };
    let Some(parsed) = parse_host(host) else {
        return false;
    };
    if parsed.hostname == "localhost" || is_ip_literal(&parsed.hostname) {
        return true;
    }
    for entry in &options.allowed_hosts {
        let Some(allowed) = parse_configured_host(entry) else {
            continue;
        };
        if allowed.hostname != parsed.hostname {
            continue;
        }
        if allowed.port.is_none() || allowed.port == parsed.port {
            return true;
        }
    }
    options.trusted_origins.iter().any(|origin| {
        origin.contains("://")
            && parse_configured_host(origin).is_some_and(|p| p.hostname == parsed.hostname)
    })
}

/// The response a listener writes: `res.writeHead` and `res.end`.
pub trait HostRefusalResponse {
    fn write_head(&mut self, status: u16, headers: Object);
    fn end(&mut self, body: String);
}

/// The refusal every listener sends for a Host it does not serve.
pub fn reject_disallowed_host(res: &mut dyn HostRefusalResponse, headers: Object) {
    let mut head = headers;
    head.insert("Content-Type", "application/json");
    res.write_head(403, head);
    let mut body = Object::new();
    body.insert("error", "Host not allowed");
    body.insert(
        "hint",
        format!(
            "This server does not answer for that hostname. If it is legitimate, add it to {HTTP_ALLOWED_HOSTS_ENV}."
        )
        .as_str(),
    );
    res.end(json::stringify(&Value::Object(body)).unwrap_or_default());
}
