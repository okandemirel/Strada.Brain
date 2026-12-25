//! `new URL(input, base)`, as far as the callers read it: `protocol`, `hostname`, `port`,
//! `host`, `origin` and `href`. The `url` crate parses; where Node differs from it, it is
//! settled here.

use url::{Position, Url};

use crate::uri::{authority, is_special, lookalike_host};

/// A parsed URL: what the properties of the same names give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhatwgUrl {
    pub href: String,
    pub protocol: String,
    pub hostname: String,
    pub port: String,
    pub host: String,
    pub origin: String,
}

/// What the parser strips before it reads.
fn stripped(input: &str) -> String {
    input
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|&c| !matches!(c, '\t' | '\n' | '\r'))
        .collect()
}

/// A `user@` with no host after it, which Node refuses and the crate takes.
fn user_without_host(written: &str, scheme: &str) -> bool {
    authority(written, is_special(scheme))
        .rsplit_once('@')
        .is_some_and(|(_, host)| host.is_empty() || host.starts_with(':'))
}

/// The URL the crate refused only for a lookalike host: parsed with a stand-in, which is
/// returned with the host it stands for.
fn with_lookalike_host(written: &str) -> Option<(Url, String)> {
    let authority = authority(written, true);
    let host = authority.rsplit('@').next()?.split(':').next()?;
    let name = lookalike_host(host)?;
    // `host` is a slice of `written`, so the distance between their starts is where it sits.
    let start = (host.as_ptr() as usize).checked_sub(written.as_ptr() as usize)?;
    let (before, rest) = written.split_at_checked(start)?;
    let after = rest.strip_prefix(host)?;
    let stand_in = name.replace("xn--", "xnaa");
    let parsed = Url::parse(&format!("{before}{stand_in}{after}")).ok()?;
    Some((parsed, name))
}

fn properties(url: &Url, lookalike: Option<&str>) -> WhatwgUrl {
    let protocol = format!("{}:", url.scheme());
    let hostname = lookalike.map_or_else(
        || url.host_str().unwrap_or_default().to_owned(),
        str::to_owned,
    );
    let port = url.port().map(|p| p.to_string()).unwrap_or_default();
    let host = if port.is_empty() {
        hostname.clone()
    } else {
        format!("{hostname}:{port}")
    };
    let href = match lookalike {
        Some(name) => format!(
            "{}{name}{}",
            &url[..Position::BeforeHost],
            &url[Position::AfterHost..]
        ),
        None => url.as_str().to_owned(),
    };
    let origin = match url.scheme() {
        "http" | "https" | "ws" | "wss" | "ftp" => format!("{protocol}//{host}"),
        // A `blob:` URL has the origin of the http or https URL in its path.
        "blob" => parse_url(url.path(), None)
            .filter(|inner| matches!(inner.protocol.as_str(), "http:" | "https:"))
            .map_or_else(|| "null".to_owned(), |inner| inner.origin),
        _ => "null".to_owned(),
    };
    WhatwgUrl {
        href,
        protocol,
        hostname,
        port,
        host,
        origin,
    }
}

/// `new URL(input, base)`; `None` is its `TypeError: Invalid URL`.
pub fn parse_url(input: &str, base: Option<&str>) -> Option<WhatwgUrl> {
    let written = stripped(input);
    let base = match base {
        Some(base) => Some(Url::parse(&stripped(base)).ok()?),
        None => None,
    };
    let parsed = match &base {
        Some(base) => base.join(&written),
        None => Url::parse(&written),
    };
    let Ok(url) = parsed else {
        let (url, name) = with_lookalike_host(&written)?;
        return Some(properties(&url, Some(&name)));
    };
    let relative =
        base.is_some() && Url::parse(&written) == Err(url::ParseError::RelativeUrlWithoutBase);
    let slash = |c: char| c == '/' || (is_special(url.scheme()) && c == '\\');
    let mut start = written.chars();
    // A relative reference names a host only when it starts with two slashes.
    let names_a_host =
        !relative || (start.next().is_some_and(slash) && start.next().is_some_and(slash));
    let refused = url.scheme() != "file"
        && url.has_authority()
        && names_a_host
        && if relative {
            user_without_host(&format!("{}:{written}", url.scheme()), url.scheme())
        } else {
            user_without_host(&written, url.scheme())
        };
    (!refused).then(|| properties(&url, None))
}
