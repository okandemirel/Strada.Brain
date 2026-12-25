//! `new URL(input, base)`, as far as the callers read it: `protocol`, `hostname`, `port`,
//! `host`, `origin` and `href`. This is the basic URL parser of the URL standard, with the
//! host parsed as Node parses it. The `url` crate differs from Node in too many places (file
//! slashes, opaque paths, backslashes after a foreign base, international names) to be used.

use idna::uts46::{AsciiDenyList, DnsLength, Hyphens, Uts46};

use crate::jsre::is_unassigned;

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

#[derive(Clone, Default)]
struct Record {
    scheme: String,
    username: String,
    password: String,
    host: Option<String>,
    port: Option<u16>,
    path: Vec<String>,
    /// Set for a URL with an opaque path, which `path` then does not hold.
    opaque: Option<String>,
    query: Option<String>,
    fragment: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    SchemeStart,
    Scheme,
    NoScheme,
    SpecialRelativeOrAuthority,
    PathOrAuthority,
    Relative,
    RelativeSlash,
    SpecialAuthoritySlashes,
    SpecialAuthorityIgnoreSlashes,
    Authority,
    Host,
    Port,
    File,
    FileSlash,
    FileHost,
    PathStart,
    Path,
    OpaquePath,
    Query,
    Fragment,
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "ftp" => Some(21),
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        _ => None,
    }
}

fn is_special(scheme: &str) -> bool {
    scheme == "file" || default_port(scheme).is_some()
}

// ── Percent encoding ───────────────────────────────────────────────────────

type EncodeSet = fn(char) -> bool;

fn c0_control(c: char) -> bool {
    !(' '..='~').contains(&c)
}

fn fragment_set(c: char) -> bool {
    c0_control(c) || matches!(c, ' ' | '"' | '<' | '>' | '`')
}

fn query_set(c: char) -> bool {
    c0_control(c) || matches!(c, ' ' | '"' | '#' | '<' | '>')
}

fn special_query_set(c: char) -> bool {
    query_set(c) || c == '\''
}

fn path_set(c: char) -> bool {
    query_set(c) || matches!(c, '?' | '^' | '`' | '{' | '}')
}

fn userinfo_set(c: char) -> bool {
    path_set(c) || matches!(c, '/' | ':' | ';' | '=' | '@' | '[' | '\\' | ']' | '|')
}

fn encode(out: &mut String, c: char, set: EncodeSet) {
    if !set(c) {
        out.push(c);
        return;
    }
    let mut bytes = [0; 4];
    for byte in c.encode_utf8(&mut bytes).bytes() {
        out.push_str(&format!("%{byte:02X}"));
    }
}

fn percent_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let digit = |i: usize| bytes.get(i).and_then(|&b| char::from(b).to_digit(16));
        match (byte, digit(at + 1), digit(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            _ => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

// ── Hosts ──────────────────────────────────────────────────────────────────

/// Whether a punycode label stands for a character Node has not assigned: the crate knows a
/// later Unicode version.
fn holds_unassigned(label: &str) -> bool {
    label
        .strip_prefix("xn--")
        .and_then(idna::punycode::decode_to_string)
        .is_some_and(|decoded| decoded.chars().any(is_unassigned))
}

/// Combining marks that Node 26.15 does not know as such, so a label may start with one.
const LATE_MARKS: &[(u32, u32)] = &[
    (0x897, 0x89f),
    (0x8ca, 0x8d2),
    (0xc3c, 0xc3c),
    (0xcf3, 0xcf3),
    (0xece, 0xece),
    (0x1715, 0x1715),
    (0x1ac1, 0x1add),
    (0x1ae0, 0x1aeb),
    (0x1dfa, 0x1dfa),
    (0x10d69, 0x10d6d),
    (0x10efa, 0x10eff),
    (0x10f82, 0x10f85),
    (0x11070, 0x11070),
    (0x11073, 0x11074),
    (0x110c2, 0x110c2),
    (0x11241, 0x11241),
    (0x113b8, 0x113c0),
    (0x113c2, 0x113c2),
    (0x113c5, 0x113c5),
    (0x113c7, 0x113ca),
    (0x113cc, 0x113d0),
    (0x113d2, 0x113d2),
    (0x113e1, 0x113e2),
    (0x11b60, 0x11b67),
    (0x11f00, 0x11f01),
    (0x11f03, 0x11f03),
    (0x11f34, 0x11f3a),
    (0x11f3e, 0x11f42),
    (0x11f5a, 0x11f5a),
    (0x13440, 0x13440),
    (0x13447, 0x13455),
    (0x1611e, 0x1612f),
    (0x1cf00, 0x1cf2d),
    (0x1cf30, 0x1cf46),
    (0x1e08f, 0x1e08f),
    (0x1e2ae, 0x1e2ae),
    (0x1e4ec, 0x1e4ef),
    (0x1e5ee, 0x1e5ef),
    (0x1e6e3, 0x1e6e3),
    (0x1e6e6, 0x1e6e6),
    (0x1e6ee, 0x1e6ef),
    (0x1e6f5, 0x1e6f5),
];

fn starts_with_late_mark(label: &str) -> bool {
    label.chars().next().is_some_and(|first| {
        let c = u32::from(first);
        LATE_MARKS.iter().any(|&(lo, hi)| (lo..=hi).contains(&c))
    })
}

fn checked(label: &str) -> Option<String> {
    Uts46::new()
        .to_ascii(
            label.as_bytes(),
            AsciiDenyList::EMPTY,
            Hyphens::Allow,
            DnsLength::Ignore,
        )
        .ok()
        .map(std::borrow::Cow::into_owned)
        .filter(|ascii| !holds_unassigned(ascii))
}

fn label_to_ascii(label: &str) -> Option<String> {
    let written = label.to_ascii_lowercase();
    let punycode = written
        .strip_prefix("xn--")
        .and_then(idna::punycode::decode_to_string);
    let text = punycode.as_deref().unwrap_or(label);
    if !starts_with_late_mark(text) {
        return checked(label);
    }
    // Checked behind a hyphen, which composes with nothing, and written without it.
    let behind = checked(&format!("-{text}"))?;
    let mapped = idna::punycode::decode_to_string(behind.strip_prefix("xn--")?)?;
    let ascii = format!(
        "xn--{}",
        idna::punycode::encode_str(mapped.strip_prefix('-')?)?
    );
    // A label already in punycode has to be what its own text gives.
    (punycode.is_none() || ascii == written).then_some(ascii)
}

/// ASCII is only lower-cased, so a label that merely looks like punycode (`xn--a`) passes.
/// Anything else is mapped and checked label by label: the direction rules never reach from
/// one label into another.
fn domain_to_ascii(domain: &str) -> Option<String> {
    if domain.is_ascii() {
        return Some(domain.to_ascii_lowercase());
    }
    let labels: Option<Vec<String>> = domain
        .split(['.', '\u{3002}', '\u{ff0e}', '\u{ff61}'])
        .map(label_to_ascii)
        .collect();
    Some(labels?.join("."))
}

fn forbidden_in_host(c: char) -> bool {
    matches!(
        c,
        '\0' | '\t'
            | '\n'
            | '\r'
            | ' '
            | '#'
            | '/'
            | ':'
            | '<'
            | '>'
            | '?'
            | '@'
            | '['
            | '\\'
            | ']'
            | '^'
            | '|'
    )
}

/// One part of an IPv4 address. `None` for what is no number; a number too large for any
/// address stays too large.
fn ipv4_number(part: &str) -> Option<u64> {
    if part.is_empty() {
        return None;
    }
    let (digits, radix) = match part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
        Some(hex) => (hex, 16),
        None if crate::len16(part) >= 2 && part.starts_with('0') => (part.split_at(1).1, 8),
        None => (part, 10),
    };
    digits.chars().try_fold(0_u64, |sum, c| {
        let digit = c.to_digit(radix)?;
        Some(
            sum.saturating_mul(u64::from(radix))
                .saturating_add(u64::from(digit)),
        )
    })
}

fn ends_in_a_number(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    let last = host.rsplit('.').next().unwrap_or_default();
    (!last.is_empty() && last.bytes().all(|b| b.is_ascii_digit())) || ipv4_number(last).is_some()
}

fn ipv4(host: &str) -> Option<String> {
    let host = host.strip_suffix('.').unwrap_or(host);
    let numbers: Vec<u64> = host.split('.').map(ipv4_number).collect::<Option<_>>()?;
    let (&last, first) = numbers.split_last()?;
    if first.len() > 3 || first.iter().any(|&n| n > 255) {
        return None;
    }
    if last >= 256_u64.pow(4 - first.len() as u32) {
        return None;
    }
    let mut address = last;
    for (i, &n) in first.iter().enumerate() {
        address += n * 256_u64.pow(3 - i as u32);
    }
    Some(std::net::Ipv4Addr::from(address as u32).to_string())
}

/// The standard's IPv6 parser takes what `std` takes: eight groups, one `::`, and a dotted
/// quad in place of the last two. Its serializer is written here, since `std` writes some
/// addresses with a dotted quad.
fn ipv6(text: &str) -> Option<String> {
    let groups = text.parse::<std::net::Ipv6Addr>().ok()?.segments();
    let (mut best, mut length, mut run) = (0, 1, 0);
    for (i, &group) in groups.iter().enumerate() {
        run = if group == 0 { run + 1 } else { 0 };
        if run > length {
            (best, length) = (i + 1 - run, run);
        }
    }
    let hex = |part: &[u16]| {
        part.iter()
            .map(|g| format!("{g:x}"))
            .collect::<Vec<_>>()
            .join(":")
    };
    Some(if length > 1 {
        let (before, rest) = groups.split_at(best);
        let after = rest.get(length..).unwrap_or_default();
        format!("[{}::{}]", hex(before), hex(after))
    } else {
        format!("[{}]", hex(&groups))
    })
}

fn parse_host(input: &str, special: bool) -> Option<String> {
    if let Some(inside) = input.strip_prefix('[') {
        return ipv6(inside.strip_suffix(']')?);
    }
    if !special {
        if input.chars().any(forbidden_in_host) {
            return None;
        }
        let mut out = String::new();
        input.chars().for_each(|c| encode(&mut out, c, c0_control));
        return Some(out);
    }
    let domain = String::from_utf8_lossy(&percent_decode(input)).into_owned();
    let ascii = domain_to_ascii(&domain)?;
    let forbidden = |c: char| forbidden_in_host(c) || c <= '\u{1f}' || c == '%' || c == '\u{7f}';
    if ascii.is_empty() || ascii.chars().any(forbidden) {
        return None;
    }
    if ends_in_a_number(&ascii) {
        ipv4(&ascii)
    } else {
        Some(ascii)
    }
}

// ── Paths ──────────────────────────────────────────────────────────────────

fn is_drive_letter(c: &[char], normalized: bool) -> bool {
    matches!(c, [a, b] if a.is_ascii_alphabetic() && (*b == ':' || (!normalized && *b == '|')))
}

fn starts_with_drive_letter(rest: &[char]) -> bool {
    rest.get(..2).is_some_and(|two| is_drive_letter(two, false))
        && rest
            .get(2)
            .is_none_or(|c| matches!(c, '/' | '\\' | '?' | '#'))
}

fn shorten(url: &mut Record) {
    if url.scheme == "file"
        && let [only] = url.path.as_slice()
        && is_drive_letter(&only.chars().collect::<Vec<_>>(), true)
    {
        return;
    }
    url.path.pop();
}

fn single_dot(segment: &str) -> bool {
    segment == "." || segment.eq_ignore_ascii_case("%2e")
}

fn double_dot(segment: &str) -> bool {
    ["..", ".%2e", "%2e.", "%2e%2e"]
        .iter()
        .any(|dots| segment.eq_ignore_ascii_case(dots))
}

// ── The state machine ──────────────────────────────────────────────────────

fn parse(input: &str, base: Option<&Record>) -> Option<Record> {
    let input: Vec<char> = input
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|&c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let mut url = Record::default();
    let mut state = State::SchemeStart;
    let mut buffer = String::new();
    let (mut at_sign_seen, mut inside_brackets, mut password_token_seen) = (false, false, false);
    let mut at = 0_usize;
    loop {
        let c = input.get(at).copied();
        let rest = input.get(at + 1..).unwrap_or_default();
        let special = is_special(&url.scheme);
        let ends_authority =
            matches!(c, None | Some('/' | '?' | '#')) || (special && c == Some('\\'));
        // Set where the next state has to read the same character.
        let mut again = false;
        match state {
            State::SchemeStart => match c {
                Some(c) if c.is_ascii_alphabetic() => {
                    buffer.push(c.to_ascii_lowercase());
                    state = State::Scheme;
                }
                _ => {
                    state = State::NoScheme;
                    again = true;
                }
            },
            State::Scheme => match c {
                Some(c) if c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.') => {
                    buffer.push(c.to_ascii_lowercase());
                }
                Some(':') => {
                    url.scheme = std::mem::take(&mut buffer);
                    if url.scheme == "file" {
                        state = State::File;
                    } else if is_special(&url.scheme)
                        && base.is_some_and(|b| b.scheme == url.scheme)
                    {
                        state = State::SpecialRelativeOrAuthority;
                    } else if is_special(&url.scheme) {
                        state = State::SpecialAuthoritySlashes;
                    } else if rest.first() == Some(&'/') {
                        state = State::PathOrAuthority;
                        at += 1;
                    } else {
                        url.opaque = Some(String::new());
                        state = State::OpaquePath;
                    }
                }
                _ => {
                    buffer.clear();
                    state = State::NoScheme;
                    at = 0;
                    continue;
                }
            },
            State::NoScheme => {
                let base = base?;
                if base.opaque.is_some() {
                    if c != Some('#') {
                        return None;
                    }
                    url = base.clone();
                    url.fragment = Some(String::new());
                    state = State::Fragment;
                } else {
                    state = if base.scheme == "file" {
                        State::File
                    } else {
                        State::Relative
                    };
                    again = true;
                }
            }
            State::SpecialRelativeOrAuthority => {
                if c == Some('/') && rest.first() == Some(&'/') {
                    state = State::SpecialAuthorityIgnoreSlashes;
                    at += 1;
                } else {
                    state = State::Relative;
                    again = true;
                }
            }
            State::PathOrAuthority => {
                if c == Some('/') {
                    state = State::Authority;
                } else {
                    state = State::Path;
                    again = true;
                }
            }
            State::Relative => {
                let base = base?;
                url.scheme.clone_from(&base.scheme);
                if c == Some('/') || (is_special(&url.scheme) && c == Some('\\')) {
                    state = State::RelativeSlash;
                } else {
                    url.username.clone_from(&base.username);
                    url.password.clone_from(&base.password);
                    url.host.clone_from(&base.host);
                    url.port = base.port;
                    url.path.clone_from(&base.path);
                    url.query.clone_from(&base.query);
                    match c {
                        Some('?') => {
                            url.query = Some(String::new());
                            state = State::Query;
                        }
                        Some('#') => {
                            url.fragment = Some(String::new());
                            state = State::Fragment;
                        }
                        Some(_) => {
                            url.query = None;
                            shorten(&mut url);
                            state = State::Path;
                            again = true;
                        }
                        None => {}
                    }
                }
            }
            State::RelativeSlash => {
                if special && matches!(c, Some('/' | '\\')) {
                    state = State::SpecialAuthorityIgnoreSlashes;
                } else if c == Some('/') {
                    state = State::Authority;
                } else {
                    let base = base?;
                    url.username.clone_from(&base.username);
                    url.password.clone_from(&base.password);
                    url.host.clone_from(&base.host);
                    url.port = base.port;
                    state = State::Path;
                    again = true;
                }
            }
            State::SpecialAuthoritySlashes => {
                state = State::SpecialAuthorityIgnoreSlashes;
                if c == Some('/') && rest.first() == Some(&'/') {
                    at += 1;
                } else {
                    again = true;
                }
            }
            State::SpecialAuthorityIgnoreSlashes => {
                if !matches!(c, Some('/' | '\\')) {
                    state = State::Authority;
                    again = true;
                }
            }
            State::Authority => {
                if c == Some('@') {
                    if at_sign_seen {
                        buffer.insert_str(0, "%40");
                    }
                    at_sign_seen = true;
                    for c in std::mem::take(&mut buffer).chars() {
                        if c == ':' && !password_token_seen {
                            password_token_seen = true;
                            continue;
                        }
                        let into = if password_token_seen {
                            &mut url.password
                        } else {
                            &mut url.username
                        };
                        encode(into, c, userinfo_set);
                    }
                } else if ends_authority {
                    let read = buffer.chars().count();
                    if at_sign_seen && read == 0 {
                        return None;
                    }
                    // Back to the start of the host.
                    at -= read;
                    buffer.clear();
                    state = State::Host;
                    continue;
                } else {
                    buffer.extend(c);
                }
            }
            State::Host => {
                if c == Some(':') && !inside_brackets {
                    if buffer.is_empty() {
                        return None;
                    }
                    url.host = Some(parse_host(&buffer, special)?);
                    buffer.clear();
                    state = State::Port;
                } else if ends_authority {
                    if special && buffer.is_empty() {
                        return None;
                    }
                    url.host = Some(parse_host(&buffer, special)?);
                    buffer.clear();
                    state = State::PathStart;
                    again = true;
                } else {
                    inside_brackets = match c {
                        Some('[') => true,
                        Some(']') => false,
                        _ => inside_brackets,
                    };
                    buffer.extend(c);
                }
            }
            State::Port => match c {
                Some(c) if c.is_ascii_digit() => buffer.push(c),
                _ if ends_authority => {
                    if !buffer.is_empty() {
                        let port = buffer.bytes().try_fold(0_u16, |sum, digit| {
                            sum.checked_mul(10)?.checked_add(u16::from(digit - b'0'))
                        })?;
                        url.port = (default_port(&url.scheme) != Some(port)).then_some(port);
                        buffer.clear();
                    }
                    state = State::PathStart;
                    again = true;
                }
                _ => return None,
            },
            State::File => {
                url.scheme = "file".to_owned();
                url.host = Some(String::new());
                let base = base.filter(|b| b.scheme == "file");
                if matches!(c, Some('/' | '\\')) {
                    state = State::FileSlash;
                } else if let Some(base) = base {
                    url.host.clone_from(&base.host);
                    url.path.clone_from(&base.path);
                    url.query.clone_from(&base.query);
                    match c {
                        Some('?') => {
                            url.query = Some(String::new());
                            state = State::Query;
                        }
                        Some('#') => {
                            url.fragment = Some(String::new());
                            state = State::Fragment;
                        }
                        Some(_) => {
                            url.query = None;
                            if starts_with_drive_letter(input.get(at..).unwrap_or_default()) {
                                url.path.clear();
                            } else {
                                shorten(&mut url);
                            }
                            state = State::Path;
                            again = true;
                        }
                        None => {}
                    }
                } else {
                    state = State::Path;
                    again = true;
                }
            }
            State::FileSlash => {
                if matches!(c, Some('/' | '\\')) {
                    state = State::FileHost;
                } else {
                    if let Some(base) = base.filter(|b| b.scheme == "file") {
                        url.host.clone_from(&base.host);
                        if !starts_with_drive_letter(input.get(at..).unwrap_or_default())
                            && let Some(first) = base.path.first()
                            && is_drive_letter(&first.chars().collect::<Vec<_>>(), true)
                        {
                            url.path.push(first.clone());
                        }
                    }
                    state = State::Path;
                    again = true;
                }
            }
            State::FileHost => {
                if matches!(c, None | Some('/' | '\\' | '?' | '#')) {
                    again = true;
                    if is_drive_letter(&buffer.chars().collect::<Vec<_>>(), false) {
                        // A drive letter where the host goes stays in the buffer for the path.
                        state = State::Path;
                    } else if buffer.is_empty() {
                        url.host = Some(String::new());
                        state = State::PathStart;
                    } else {
                        let host = parse_host(&buffer, true)?;
                        url.host = Some(if host == "localhost" {
                            String::new()
                        } else {
                            host
                        });
                        buffer.clear();
                        state = State::PathStart;
                    }
                } else {
                    buffer.extend(c);
                }
            }
            State::PathStart => {
                if special {
                    state = State::Path;
                    again = !matches!(c, Some('/' | '\\'));
                } else if c == Some('?') {
                    url.query = Some(String::new());
                    state = State::Query;
                } else if c == Some('#') {
                    url.fragment = Some(String::new());
                    state = State::Fragment;
                } else if c.is_some() {
                    state = State::Path;
                    again = c != Some('/');
                }
            }
            State::Path => {
                let slash = c == Some('/') || (special && c == Some('\\'));
                if c.is_none() || slash || matches!(c, Some('?' | '#')) {
                    if double_dot(&buffer) {
                        shorten(&mut url);
                        if !slash {
                            url.path.push(String::new());
                        }
                    } else if single_dot(&buffer) {
                        if !slash {
                            url.path.push(String::new());
                        }
                    } else {
                        if url.scheme == "file"
                            && url.path.is_empty()
                            && is_drive_letter(&buffer.chars().collect::<Vec<_>>(), false)
                        {
                            buffer = buffer.replace('|', ":");
                        }
                        url.path.push(buffer.clone());
                    }
                    buffer.clear();
                    if c == Some('?') {
                        url.query = Some(String::new());
                        state = State::Query;
                    }
                    if c == Some('#') {
                        url.fragment = Some(String::new());
                        state = State::Fragment;
                    }
                } else if let Some(c) = c {
                    encode(&mut buffer, c, path_set);
                }
            }
            State::OpaquePath => {
                let path = url.opaque.get_or_insert_default();
                match c {
                    Some('?') => {
                        url.query = Some(String::new());
                        state = State::Query;
                    }
                    Some('#') => {
                        url.fragment = Some(String::new());
                        state = State::Fragment;
                    }
                    Some(' ') => {
                        let last = matches!(rest.first(), Some('?' | '#'));
                        path.push_str(if last { "%20" } else { " " });
                    }
                    Some(c) => encode(path, c, c0_control),
                    None => {}
                }
            }
            State::Query => {
                if c.is_none() || c == Some('#') {
                    let set: EncodeSet = if special {
                        special_query_set
                    } else {
                        query_set
                    };
                    let query = url.query.get_or_insert_default();
                    std::mem::take(&mut buffer)
                        .chars()
                        .for_each(|c| encode(query, c, set));
                    if c == Some('#') {
                        url.fragment = Some(String::new());
                        state = State::Fragment;
                    }
                } else {
                    buffer.extend(c);
                }
            }
            State::Fragment => {
                if let Some(c) = c {
                    encode(url.fragment.get_or_insert_default(), c, fragment_set);
                }
            }
        }
        if again {
            continue;
        }
        if at >= input.len() {
            return Some(url);
        }
        at += 1;
    }
}

fn serialize(url: &Record) -> String {
    let mut out = format!("{}:", url.scheme);
    if let Some(host) = &url.host {
        out.push_str("//");
        if !url.username.is_empty() || !url.password.is_empty() {
            out.push_str(&url.username);
            if !url.password.is_empty() {
                out.push(':');
                out.push_str(&url.password);
            }
            out.push('@');
        }
        out.push_str(host);
        if let Some(port) = url.port {
            out.push_str(&format!(":{port}"));
        }
    }
    match &url.opaque {
        Some(path) => out.push_str(path),
        None => {
            if url.host.is_none()
                && url.path.len() > 1
                && url.path.first().is_some_and(String::is_empty)
            {
                out.push_str("/.");
            }
            for segment in &url.path {
                out.push('/');
                out.push_str(segment);
            }
        }
    }
    if let Some(query) = &url.query {
        out.push('?');
        out.push_str(query);
    }
    if let Some(fragment) = &url.fragment {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

fn properties(url: &Record) -> WhatwgUrl {
    let protocol = format!("{}:", url.scheme);
    let hostname = url.host.clone().unwrap_or_default();
    let port = url.port.map(|p| p.to_string()).unwrap_or_default();
    let host = if port.is_empty() {
        hostname.clone()
    } else {
        format!("{hostname}:{port}")
    };
    let origin = match url.scheme.as_str() {
        "http" | "https" | "ws" | "wss" | "ftp" => format!("{protocol}//{host}"),
        // A `blob:` URL has the origin of the http or https URL in its path.
        "blob" => url
            .opaque
            .clone()
            .or_else(|| Some(url.path.iter().map(|s| format!("/{s}")).collect()))
            .and_then(|path| parse_url(&path, None))
            .filter(|inner| matches!(inner.protocol.as_str(), "http:" | "https:"))
            .map_or_else(|| "null".to_owned(), |inner| inner.origin),
        _ => "null".to_owned(),
    };
    WhatwgUrl {
        href: serialize(url),
        protocol,
        hostname,
        port,
        host,
        origin,
    }
}

/// `new URL(input, base)`; `None` is its `TypeError: Invalid URL`.
pub fn parse_url(input: &str, base: Option<&str>) -> Option<WhatwgUrl> {
    let base = match base {
        Some(base) => Some(parse(base, None)?),
        None => None,
    };
    parse(input, base.as_ref()).map(|url| properties(&url))
}
