//! The resolved-target policy (`browser-security.ts`): a URL is served only when every address
//! its host resolves to is public.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::whatwg_url::{WhatwgUrl, parse_url};
use sb_rt::{Task, start};

use super::ip_class::{classify_forbidden_address, normalize_ip_literal, strip_brackets};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedAddress {
    pub address: String,
    /// 4 or 6.
    pub family: u8,
}

/// `(hostname) => Promise<ResolvedAddress[]>`.
pub type TargetResolver = Rc<dyn Fn(&str) -> Task<Result<Vec<ResolvedAddress>, AppError>>>;

#[derive(Clone, Default)]
pub struct PublicTargetOptions {
    pub resolver: Option<TargetResolver>,
}

/// What is given to `assertPublicTarget`: `string | URL`.
#[derive(Clone, Copy)]
pub enum TargetUrl<'a> {
    Text(&'a str),
    Parsed(&'a WhatwgUrl),
}

#[derive(Clone, Debug)]
pub struct ResolvedTarget {
    pub url: WhatwgUrl,
    /// Lowercased, without IPv6 brackets.
    pub hostname: String,
    /// Every address the hostname resolved to (or the literal itself). All are public.
    pub addresses: Vec<ResolvedAddress>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ForbiddenTargetError {
    pub message: String,
    pub url: String,
    pub address: Option<String>,
}

impl ForbiddenTargetError {
    pub const NAME: &'static str = "ForbiddenTargetError";
    pub const CODE: &'static str = "FORBIDDEN_TARGET";

    fn new(message: impl Into<String>, url: &str, address: Option<&str>) -> Self {
        Self {
            message: message.into(),
            url: url.to_owned(),
            address: address.map(str::to_owned),
        }
    }
}

/// `dns.lookup(hostname, { all: true })`: the system resolver, off the runtime's thread.
pub fn default_target_resolver() -> TargetResolver {
    Rc::new(|hostname| {
        let hostname = hostname.to_owned();
        start(async move {
            let found = start(super::system_lookup::lookup_all(hostname)).await?;
            Ok(found)
        })
    })
}

/// `assertPublicTarget`. Call it immediately before every request and again for every
/// redirect hop.
pub async fn assert_public_target(
    url: TargetUrl<'_>,
    options: PublicTargetOptions,
) -> Result<ResolvedTarget, ForbiddenTargetError> {
    let raw = match url {
        TargetUrl::Text(text) => text,
        TargetUrl::Parsed(url) => url.href.as_str(),
    };
    let parsed = match url {
        TargetUrl::Text(text) => parse_url(text, None)
            .ok_or_else(|| ForbiddenTargetError::new("Invalid URL: Invalid URL", raw, None))?,
        TargetUrl::Parsed(url) => url.clone(),
    };

    if parsed.protocol != "http:" && parsed.protocol != "https:" {
        return Err(ForbiddenTargetError::new(
            format!(
                "Protocol \"{}\" is not allowed (http/https only)",
                parsed.protocol
            ),
            raw,
            None,
        ));
    }

    let lower = sb_js::to_lower_case(&parsed.hostname);
    let hostname = strip_brackets(&lower).to_owned();
    if hostname.is_empty() {
        return Err(ForbiddenTargetError::new("URL has no hostname", raw, None));
    }
    // RFC 6761: "localhost" and every name under it are loopback by definition.
    if hostname == "localhost" || hostname.ends_with(".localhost") {
        return Err(ForbiddenTargetError::new(
            format!("Host \"{hostname}\" is loopback (localhost)"),
            raw,
            Some(&hostname),
        ));
    }

    let addresses = match normalize_ip_literal(&hostname) {
        Some(literal) => {
            let family = if literal.contains(':') { 6 } else { 4 };
            vec![ResolvedAddress {
                address: literal,
                family,
            }]
        }
        None => {
            let resolver = options.resolver.unwrap_or_else(default_target_resolver);
            let addresses = resolver(&hostname).await.map_err(|error| {
                ForbiddenTargetError::new(
                    format!(
                        "Host \"{hostname}\" could not be resolved: {}",
                        error.message
                    ),
                    raw,
                    Some(&hostname),
                )
            })?;
            if addresses.is_empty() {
                return Err(ForbiddenTargetError::new(
                    format!("Host \"{hostname}\" resolved to no addresses"),
                    raw,
                    Some(&hostname),
                ));
            }
            addresses
        }
    };

    for entry in &addresses {
        if let Some(reason) = classify_forbidden_address(&entry.address) {
            return Err(ForbiddenTargetError::new(
                format!(
                    "Host \"{hostname}\" resolves to {} — {reason}; access to internal/private network addresses is blocked",
                    entry.address
                ),
                raw,
                Some(&entry.address),
            ));
        }
    }

    Ok(ResolvedTarget {
        url: parsed,
        hostname,
        addresses,
    })
}
