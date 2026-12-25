//! The parts of a URL the parser's `href` holds beyond what `sb_js::whatwg_url` names.

use sb_js::uri::decode_uri_component;
use sb_js::whatwg_url::WhatwgUrl;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Parts {
    /// Without the colon.
    pub scheme: String,
    /// Percent-encoded, as the getters give them.
    pub username: String,
    pub password: String,
    /// An IPv6 address in brackets.
    pub hostname: String,
    pub port: Option<u16>,
    /// `hostname[:port]`.
    pub host: String,
    pub path: String,
    /// With the `?`, or empty for none and for a `?` alone.
    pub query: String,
    /// With the `#`, likewise.
    pub fragment: String,
    pub href: String,
}

impl Parts {
    pub(crate) fn of(url: &WhatwgUrl) -> Self {
        let scheme = url.protocol.trim_end_matches(':').to_owned();
        let after_scheme = url.href.split_once(':').map_or("", |(_, rest)| rest);
        let (authority, tail) = match after_scheme.strip_prefix("//") {
            Some(rest) => rest.split_at(
                rest.find(['/', '?', '#'])
                    .unwrap_or(rest.chars().map(char::len_utf8).sum()),
            ),
            None => ("", after_scheme),
        };
        let userinfo = authority.rsplit_once('@').map_or("", |(user, _)| user);
        let (username, password) = userinfo.split_once(':').unwrap_or((userinfo, ""));
        let (tail, fragment) = tail.split_at(
            tail.find('#')
                .unwrap_or(tail.chars().map(char::len_utf8).sum()),
        );
        let (path, query) = tail.split_at(
            tail.find('?')
                .unwrap_or(tail.chars().map(char::len_utf8).sum()),
        );
        let written = |part: &str| {
            if part.chars().count() > 1 {
                part.to_owned()
            } else {
                String::new()
            }
        };
        Self {
            scheme,
            username: username.to_owned(),
            password: password.to_owned(),
            hostname: url.hostname.clone(),
            port: url.port.parse().ok(),
            host: url.host.clone(),
            path: path.to_owned(),
            query: written(query),
            fragment: written(fragment),
            href: url.href.clone(),
        }
    }

    pub(crate) fn default_port(scheme: &str) -> u16 {
        match scheme {
            "https" => 443,
            "socks" | "socks5" => 1080,
            _ => 80,
        }
    }

    pub(crate) fn port_or_default(&self) -> u16 {
        self.port
            .unwrap_or_else(|| Self::default_port(&self.scheme))
    }

    /// The hostname as a socket takes it.
    pub(crate) fn socket_host(&self) -> &str {
        self.hostname
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(&self.hostname)
    }

    /// The request target: `pathname + search`.
    pub(crate) fn target(&self) -> String {
        format!("{}{}", self.path, self.query)
    }

    pub(crate) fn origin(&self) -> String {
        format!("{}://{}", self.scheme, self.host)
    }

    /// The decoded credentials; `Err` is a malformed escape.
    pub(crate) fn credentials(&self) -> Result<(String, String), ()> {
        let decode = |text: &str| {
            decode_uri_component(&text.into())
                .map(|s| s.to_string_lossy())
                .map_err(|_| ())
        };
        Ok((decode(&self.username)?, decode(&self.password)?))
    }

    /// The `proxy-authorization` undici sends: none for a password with no user.
    pub(crate) fn basic_authorization(&self) -> Result<Option<String>, ()> {
        let (user, password) = self.credentials()?;
        Ok((!user.is_empty()).then(|| basic(&user, &password)))
    }
}

pub(crate) fn basic(user: &str, password: &str) -> String {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
    format!("Basic {encoded}")
}

/// `buffer.toString("base64")`.
pub(crate) fn basic_base64(data: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(data)
}
