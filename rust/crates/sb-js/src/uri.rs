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

/// How `URLSearchParams` reads a name or a value. `+` is a space. Without one whole `%XX` the
/// text is taken as it is; with one it is decoded as `decodeURIComponent` does, and where that
/// refuses, unit by unit into bytes: a character that was not escaped keeps only its low byte.
fn form_decode(text: &str) -> String {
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
                    host = url::Host::parse(authority).ok()?.to_string();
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
        return Some(format!("\\\\{}{decoded}", idna::domain_to_unicode(&host).0));
    }
    // `\C:\...`: a drive letter must follow the first separator.
    let after: String = decoded.chars().skip(1).collect();
    let mut chars = after.chars();
    let letter = chars.next()?;
    (letter.is_ascii_alphabetic() && chars.next() == Some(':')).then_some(after)
}

/// `URL.canParse(input)`.
///
/// The `url` crate differs from Node in two ways, settled here: Node takes an ASCII host with a
/// label that only looks like punycode (`xn--a`), and refuses a `user@` with no host after it.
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
    let folded = kept.to_ascii_lowercase();
    if !folded.contains("xn--") {
        return false;
    }
    // In a host that is not ASCII once unescaped, such a label is refused by both.
    let authority = authority(&folded, true);
    let host = authority.rsplit('@').next().unwrap_or_default();
    let escapes_high_byte = host.split('%').skip(1).any(|after| {
        let first = after.bytes().next();
        matches!(first, Some(b'8'..=b'9' | b'a'..=b'f'))
    });
    let ascii = host.is_ascii() && !escapes_high_byte;
    ascii && url::Url::parse(&folded.replace("xn--", "xnaa")).is_ok()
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
