//! `encodeURIComponent`, `decodeURIComponent`, `URLSearchParams` and `url.fileURLToPath`: what
//! the app uses to put text into a URL and to take it out.

use std::fmt;

use crate::JsString;

/// The `URIError` both component functions throw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UriError;

impl fmt::Display for UriError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("URI malformed")
    }
}

impl std::error::Error for UriError {}

fn push_escaped(out: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('%');
    for nibble in [byte >> 4, byte & 15] {
        out.push(char::from(
            HEX.get(usize::from(nibble)).copied().unwrap_or(b'0'),
        ));
    }
}

/// `encodeURIComponent(s)`. A lone surrogate is an error.
pub fn encode_uri_component(s: &JsString) -> Result<String, UriError> {
    let text = s.to_utf8().ok_or(UriError)?;
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            push_escaped(&mut out, byte);
        }
    }
    Ok(out)
}

fn hex_digit(unit: Option<&u16>) -> Option<u8> {
    let c = char::from_u32(u32::from(*unit?))?;
    c.to_digit(16).and_then(|d| u8::try_from(d).ok())
}

/// The byte `%XX` at `at` stands for.
fn escape_at(units: &[u16], at: usize) -> Option<u8> {
    if units.get(at) != Some(&u16::from(b'%')) {
        return None;
    }
    Some(hex_digit(units.get(at + 1))? * 16 + hex_digit(units.get(at + 2))?)
}

/// `decodeURIComponent(s)`. Every escape is decoded, and escaped bytes must be UTF-8; text that
/// was not escaped stays as it is, lone surrogates included.
pub fn decode_uri_component(s: &JsString) -> Result<JsString, UriError> {
    let units = s.units();
    let mut out: Vec<u16> = Vec::with_capacity(units.len());
    let mut at = 0;
    while let Some(&unit) = units.get(at) {
        if unit != u16::from(b'%') {
            out.push(unit);
            at += 1;
            continue;
        }
        let first = escape_at(units, at).ok_or(UriError)?;
        at += 3;
        let length = match first {
            0x00..=0x7f => 1,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Err(UriError),
        };
        let mut bytes = vec![first];
        for _ in 1..length {
            bytes.push(escape_at(units, at).ok_or(UriError)?);
            at += 3;
        }
        let decoded = std::str::from_utf8(&bytes).map_err(|_| UriError)?;
        out.extend(decoded.encode_utf16());
    }
    Ok(JsString::from_units(out))
}

/// A `URLSearchParams`: the pairs of an `application/x-www-form-urlencoded` text, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchParams {
    pairs: Vec<(String, String)>,
}

/// How `URLSearchParams` and `querystring.parse` read a name or a value. `+` is a space. Without one whole `%XX` the
/// text is taken as it is; with one it is decoded as `decodeURIComponent` does, and where that
/// refuses, unit by unit into bytes: a character that was not escaped keeps only its low byte.
pub fn form_decode(text: &str) -> String {
    let units: Vec<u16> = text
        .encode_utf16()
        .map(|u| {
            if u == u16::from(b'+') {
                u16::from(b' ')
            } else {
                u
            }
        })
        .collect();
    if !(0..units.len()).any(|at| escape_at(&units, at).is_some()) {
        return String::from_utf16_lossy(&units);
    }
    let text = JsString::from_units(units);
    if let Ok(decoded) = decode_uri_component(&text) {
        return decoded.to_string_lossy();
    }
    let units = text.units();
    let mut out = Vec::with_capacity(units.len());
    let mut at = 0;
    while let Some(&unit) = units.get(at) {
        match escape_at(units, at) {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(unit.to_le_bytes()[0]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn form_encode(out: &mut String, text: &str) {
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"*-._".contains(&byte) {
            out.push(char::from(byte));
        } else if byte == b' ' {
            out.push('+');
        } else {
            push_escaped(out, byte);
        }
    }
}

impl SearchParams {
    /// `new URLSearchParams(query)`: one leading `?` is dropped.
    pub fn parse(query: &str) -> Self {
        let query = query.strip_prefix('?').unwrap_or(query);
        let pairs = query
            .split('&')
            .filter(|part| !part.is_empty())
            .map(|part| {
                let (name, value) = part.split_once('=').unwrap_or((part, ""));
                (form_decode(name), form_decode(value))
            })
            .collect();
        Self { pairs }
    }

    /// `new URLSearchParams({ name: value, ... })`.
    pub fn from_pairs<K: Into<String>, V: Into<String>>(
        pairs: impl IntoIterator<Item = (K, V)>,
    ) -> Self {
        let pairs = pairs
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        Self { pairs }
    }

    /// `.get(name)`: the first value.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// `.delete(name)`.
    pub fn delete(&mut self, name: &str) {
        self.pairs.retain(|(k, _)| k != name);
    }

    /// `.getAll(name)`.
    pub fn get_all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.pairs
            .iter()
            .filter(move |(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// `.toString()`.
impl fmt::Display for SearchParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        for (i, (name, value)) in self.pairs.iter().enumerate() {
            if i > 0 {
                out.push('&');
            }
            form_encode(&mut out, name);
            out.push('=');
            form_encode(&mut out, value);
        }
        f.write_str(&out)
    }
}

fn is_drive_letter(segment: &str) -> bool {
    matches!(segment.as_bytes(), [letter, b':' | b'|'] if letter.is_ascii_alphabetic())
}

/// `.` or `%2e`, the parts of a segment that count as dots.
fn dots(segment: &str) -> Option<usize> {
    let mut rest = segment;
    let mut count = 0;
    while !rest.is_empty() {
        rest = rest.strip_prefix('.').or_else(|| {
            rest.get(..3)
                .filter(|head| head.eq_ignore_ascii_case("%2e"))
                .and_then(|_| rest.get(3..))
        })?;
        count += 1;
    }
    Some(count)
}

/// The text with each `%XX` read as its byte; `None` where the bytes are not UTF-8.
fn percent_decoded(text: &str) -> Option<String> {
    let units: Vec<u16> = text.bytes().map(u16::from).collect();
    let mut bytes = Vec::with_capacity(units.len());
    let mut at = 0;
    while let Some(&unit) = units.get(at) {
        match escape_at(&units, at) {
            Some(byte) => {
                bytes.push(byte);
                at += 3;
            }
            None => {
                // Each unit holds one byte of the text.
                bytes.push(unit.to_le_bytes()[0]);
                at += 1;
            }
        }
    }
    String::from_utf8(bytes).ok()
}

/// A host the `url` crate refuses and Node takes: ASCII, with a label that only looks like
/// punycode (`xn--a`), written so or reached through an escape. Given lower-cased, as
/// `url.hostname` gives it.
fn lookalike_host(written: &str) -> Option<String> {
    let name = percent_decoded(written)?.to_ascii_lowercase();
    // A `%` left over would be read as one more escape, and a host may not hold one.
    if !name.is_ascii() || !name.contains("xn--") || name.contains('%') {
        return None;
    }
    url::Host::parse(&name.replace("xn--", "xnaa")).ok()?;
    Some(name)
}

/// `url.domainToUnicode` of a host already in ASCII. A label that does not decode stays. Where
/// one decodes to right-to-left text, the direction rules are over the whole name: a decoded
/// label that breaks them stays, and a plain one that does leaves the name as it was.
fn domain_to_unicode(host: &str) -> String {
    let decode = |text: &str| {
        let (out, result) = idna::domain_to_unicode(text);
        result.ok().map(|()| out)
    };
    // Beside right-to-left text a label has to satisfy the rules, and `1` does not.
    let fits = |label: &str| label.is_empty() || decode(&format!("{label}.xn--mgbh0fb")).is_some();
    let labels: Vec<(&str, Option<String>)> = host
        .split('.')
        .map(|label| {
            // What decodes to one more `xn--` label has not decoded.
            let decoded = label
                .starts_with("xn--")
                .then(|| decode(label))
                .flatten()
                .filter(|out| !out.starts_with("xn--"));
            (label, decoded)
        })
        .collect();
    let right_to_left = labels
        .iter()
        .any(|(label, decoded)| decoded.is_some() && decode(&format!("1.{label}")).is_none());
    let plain = |label: &str| !label.starts_with("xn--");
    if right_to_left && labels.iter().any(|(l, _)| plain(l) && !fits(l)) {
        return host.to_owned();
    }
    labels
        .into_iter()
        .map(|(label, decoded)| match decoded {
            Some(out) if !right_to_left || fits(label) => out,
            _ => label.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// The host and pathname `new URL(text)` gives a `file:` URL, the path left unencoded since it
/// is decoded again straight away. The `url` crate folds leading slashes the standard keeps.
fn parse_file_url(text: &str) -> Option<(String, String)> {
    let text: String = text
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let (scheme, rest) = text.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let separator = ['/', '\\'];
    let mut host = String::new();
    let mut rest = rest;
    if let Some(after) = rest.strip_prefix(separator) {
        rest = after;
        if let Some(after) = rest.strip_prefix(separator) {
            let (authority, tail) = match after.find(['/', '\\', '?', '#']) {
                Some(end) => after.split_at_checked(end)?,
                None => (after, ""),
            };
            if is_drive_letter(authority) {
                // A drive letter where the host goes is the start of the path.
                rest = after;
            } else {
                if !authority.is_empty() {
                    host = match url::Host::parse(authority) {
                        Ok(named) => named.to_string(),
                        Err(_) => lookalike_host(authority)?,
                    };
                    if host == "localhost" {
                        host.clear();
                    }
                }
                rest = tail.strip_prefix(separator).unwrap_or(tail);
            }
        }
    }
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let mut segments: Vec<String> = Vec::new();
    let mut parts = path.split(separator).peekable();
    while let Some(part) = parts.next() {
        let last = parts.peek().is_none();
        match dots(part) {
            Some(2) => {
                let drive_only = matches!(segments.as_slice(), [only] if is_drive_letter(only));
                if !drive_only {
                    segments.pop();
                }
                if last {
                    segments.push(String::new());
                }
            }
            Some(1) => {
                if last {
                    segments.push(String::new());
                }
            }
            _ if segments.is_empty() && is_drive_letter(part) => {
                segments.push(part.replace('|', ":"));
            }
            _ => segments.push(part.to_owned()),
        }
    }
    Some((host, format!("/{}", segments.join("/"))))
}

/// `fileURLToPath(text)` on a POSIX system, or with `windows` as on Windows. `None` where Node
/// throws; the one caller with a user's text drops the error.
pub fn file_url_to_path(text: &str, windows: bool) -> Option<String> {
    let (host, mut path) = parse_file_url(text)?;
    let lower = path.to_ascii_lowercase();
    if lower.contains("%2f") || (windows && lower.contains("%5c")) {
        return None;
    }
    if windows {
        path = path.replace('/', "\\");
    }
    let decoded = decode_uri_component(&JsString::from(path.as_str())).ok()?;
    let decoded = decoded.to_utf8()?;
    if !windows {
        return host.is_empty().then_some(decoded);
    }
    if !host.is_empty() {
        return Some(format!("\\\\{}{decoded}", domain_to_unicode(&host)));
    }
    // `\C:\...`: a drive letter must follow the first separator.
    let after: String = decoded.chars().skip(1).collect();
    let mut chars = after.chars();
    let letter = chars.next()?;
    (letter.is_ascii_alphabetic() && chars.next() == Some(':')).then_some(after)
}

/// `URL.canParse(input)`.
///
/// The `url` crate differs from Node in two ways, settled here: Node takes a host that only
/// looks like punycode (`lookalike_host`), and refuses a `user@` with no host after it.
pub fn can_parse_url(input: &str) -> bool {
    // What the parser strips before it reads.
    let kept: String = input
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|&c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    if let Ok(parsed) = url::Url::parse(&kept) {
        let authority = authority(&kept, is_special(parsed.scheme()));
        let no_host = authority
            .rsplit_once('@')
            .is_some_and(|(_, host)| host.is_empty() || host.starts_with(':'));
        // In a `file:` URL an `@` is no more than a character.
        return !(parsed.scheme() != "file" && parsed.has_authority() && no_host);
    }
    parses_but_for_its_host(&kept).unwrap_or(false)
}

/// Whether the URL the crate refused has a lookalike host and nothing else wrong with it.
fn parses_but_for_its_host(url: &str) -> Option<bool> {
    let authority = authority(url, true);
    let after_user = authority.rsplit('@').next()?;
    let host = after_user.split(':').next()?;
    lookalike_host(host)?;
    // `host` is a slice of `url`, so the distance between their starts is where it sits.
    let start = (host.as_ptr() as usize).checked_sub(url.as_ptr() as usize)?;
    let (before, rest) = url.split_at_checked(start)?;
    let after = rest.strip_prefix(host)?;
    Some(url::Url::parse(&format!("{before}h{after}")).is_ok())
}

fn is_special(scheme: &str) -> bool {
    matches!(scheme, "http" | "https" | "ws" | "wss" | "ftp" | "file")
}

/// What stands between the slashes after the scheme and the path. A special scheme reads `\`
/// as `/` and needs no slashes at all.
fn authority(url: &str, special: bool) -> &str {
    let slash = move |c: char| c == '/' || (special && c == '\\');
    let Some((_, rest)) = url.split_once(':') else {
        return "";
    };
    let rest = if special {
        rest.trim_start_matches(slash)
    } else {
        match rest.strip_prefix("//") {
            Some(rest) => rest,
            None => return "",
        }
    };
    rest.split(move |c: char| slash(c) || c == '?' || c == '#')
        .next()
        .unwrap_or_default()
}
