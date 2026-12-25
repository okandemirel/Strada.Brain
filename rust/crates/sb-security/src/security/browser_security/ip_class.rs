//! IP literals in every spelling, and the class of each address (`browser-security.ts`).

use sb_js::number::{number_to_string, parse_int};

/// One IPv4 "part" as the WHATWG URL parser reads it: `0x..` hex, leading-zero octal,
/// otherwise decimal.
fn parse_ipv4_part(part: &str) -> Option<f64> {
    if part.is_empty() {
        return None;
    }
    let (radix, digits) =
        if let Some(rest) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            (16, rest)
        } else if sb_js::len16(part) > 1 && part.starts_with('0') {
            let rest = part.strip_prefix('0')?;
            if rest.is_empty() || !rest.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
                return None;
            }
            (8, rest)
        } else {
            if !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (10, part)
        };
    Some(parse_int(digits, radix)).filter(|v| v.is_finite())
}

/// `parseIpv4Literal`: the canonical dotted quad of an IPv4 literal.
pub fn parse_ipv4_literal(host: &str) -> Option<String> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() > 4 {
        return None;
    }
    let values = parts
        .into_iter()
        .map(parse_ipv4_part)
        .collect::<Option<Vec<f64>>>()?;
    let (&last, head) = values.split_last()?;
    if head.iter().any(|&v| v > 255.0) {
        return None;
    }
    let scale = f64::powi(256.0, 4 - head.len() as i32);
    if last >= scale {
        return None;
    }
    let n = head.iter().fold(0.0, |n, v| n * 256.0 + v) * scale + last;
    // Below 2^32 by the two bounds above.
    let n = n as u32;
    let [a, b, c, d] = n.to_be_bytes();
    Some(format!("{a}.{b}.{c}.{d}"))
}

fn hex_or_dot_or_colon(b: u8) -> bool {
    b.is_ascii_hexdigit() || b == b':' || b == b'.'
}

/// 8 hextets, with `::` compression, embedded IPv4 tails and zone ids.
fn parse_ipv6(host: &str) -> Option<Vec<u32>> {
    let text = host.split_once('%').map_or(host, |(before, _)| before);
    if text.is_empty() || !text.bytes().all(hex_or_dot_or_colon) || !text.contains(':') {
        return None;
    }

    let double = text.split_once("::");
    // `indexOf("::", doubleColon + 1)`: `:::` is a second one.
    if let Some((_, rest)) = double
        && (rest.starts_with(':') || rest.contains("::"))
    {
        return None;
    }

    let Some((head, tail)) = double else {
        return to_groups(text).filter(|groups| groups.len() == 8);
    };
    let head = to_groups(head)?;
    let tail = to_groups(tail)?;
    if head.len() + tail.len() > 7 {
        return None;
    }
    let mut groups = head;
    groups.resize(8 - tail.len(), 0);
    groups.extend(tail);
    Some(groups)
}

fn to_groups(segment: &str) -> Option<Vec<u32>> {
    let mut groups = Vec::new();
    if segment.is_empty() {
        return Some(groups);
    }
    let mut raw = segment.split(':').peekable();
    while let Some(g) = raw.next() {
        if g.contains('.') {
            // Embedded IPv4 must be the final group.
            if raw.peek().is_some() {
                return None;
            }
            let quad = parse_ipv4_literal(g)?;
            if g.split('.').count() != 4 {
                return None;
            }
            let n = ipv4_to_number(&quad);
            groups.extend([n >> 16, n & 0xffff]);
            continue;
        }
        if !(1..=4).contains(&sb_js::len16(g)) || !g.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        groups.push(u32::from_str_radix(g, 16).ok()?);
    }
    Some(groups)
}

fn format_ipv6(groups: &[u32]) -> String {
    groups
        .iter()
        .map(|g| format!("{g:x}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// `normalizeIpLiteral`: a canonical string for any IP literal, with or without brackets and
/// zone id; `None` for a hostname.
pub fn normalize_ip_literal(host: &str) -> Option<String> {
    let lower = sb_js::to_lower_case(sb_js::trim(host));
    let trimmed = strip_brackets(&lower);
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains(':') {
        return parse_ipv6(trimmed).map(|groups| format_ipv6(&groups));
    }
    parse_ipv4_literal(trimmed)
}

/// `.replace(/^\[|\]$/g, "")`.
pub(crate) fn strip_brackets(host: &str) -> &str {
    let host = host.strip_prefix('[').unwrap_or(host);
    host.strip_suffix(']').unwrap_or(host)
}

fn ipv4_to_number(quad: &str) -> u32 {
    quad.split('.')
        .fold(0, |n, part| (n << 8) | parse_int(part, 10) as u32)
}

/// Why an IPv4 address (canonical dotted quad) is forbidden.
fn classify_ipv4(quad: &str) -> Option<&'static str> {
    const RANGES: [([u8; 4], u32, &str); 14] = [
        ([0, 0, 0, 0], 8, "unspecified (0.0.0.0/8)"),
        ([10, 0, 0, 0], 8, "private (10.0.0.0/8)"),
        ([100, 64, 0, 0], 10, "carrier-grade NAT (100.64.0.0/10)"),
        ([127, 0, 0, 0], 8, "loopback (127.0.0.0/8)"),
        ([169, 254, 0, 0], 16, "link-local (169.254.0.0/16)"),
        ([172, 16, 0, 0], 12, "private (172.16.0.0/12)"),
        ([192, 0, 0, 0], 24, "reserved (192.0.0.0/24)"),
        ([192, 0, 2, 0], 24, "documentation (192.0.2.0/24)"),
        ([192, 168, 0, 0], 16, "private (192.168.0.0/16)"),
        ([198, 18, 0, 0], 15, "benchmark (198.18.0.0/15)"),
        ([198, 51, 100, 0], 24, "documentation (198.51.100.0/24)"),
        ([203, 0, 113, 0], 24, "documentation (203.0.113.0/24)"),
        ([224, 0, 0, 0], 4, "multicast (224.0.0.0/4)"),
        ([240, 0, 0, 0], 4, "reserved / broadcast (240.0.0.0/4)"),
    ];
    let n = ipv4_to_number(quad);
    RANGES
        .iter()
        .find(|(base, bits, _)| (n ^ u32::from_be_bytes(*base)) >> (32 - bits) == 0)
        .map(|(_, _, reason)| *reason)
}

/// Why an IPv6 address (8 hextets) is forbidden.
fn classify_ipv6(g: &[u32]) -> Option<String> {
    let [g0, g1, g2, g3, g4, g5, g6, g7] = *<&[u32; 8]>::try_from(g).ok()?;
    let embedded = |hi: u32, lo: u32| {
        [hi >> 8, hi & 255, lo >> 8, lo & 255]
            .map(|octet| number_to_string(f64::from(octet)))
            .join(".")
    };
    let through = |label: &str, hi: u32, lo: u32| {
        let v4 = embedded(hi, lo);
        classify_ipv4(&v4).map(|reason| format!("{label} {v4}: {reason}"))
    };
    let all_zero_up_to = |count: usize| g.iter().take(count).all(|&x| x == 0);
    let fixed = |reason: &str| Some(reason.to_owned());

    if all_zero_up_to(8) {
        return fixed("unspecified (::)");
    }
    if all_zero_up_to(7) && g7 == 1 {
        return fixed("loopback (::1)");
    }
    // IPv4-mapped ::ffff:a.b.c.d.
    if all_zero_up_to(5) && g5 == 0xffff {
        return through("IPv4-mapped", g6, g7);
    }
    // IPv4-compatible ::a.b.c.d (deprecated).
    if all_zero_up_to(6) {
        return through("IPv4-compatible", g6, g7);
    }
    // NAT64 64:ff9b::/96.
    if g0 == 0x64 && g1 == 0xff9b && [g2, g3, g4, g5] == [0; 4] {
        return through("NAT64", g6, g7);
    }
    // Local-use NAT64 64:ff9b:1::/48.
    if g0 == 0x64 && g1 == 0xff9b && g2 == 1 {
        if [g3, g4, g5] != [0; 3] {
            return fixed("local-use NAT64 (64:ff9b:1::/48)");
        }
        return through("local-use NAT64", g6, g7);
    }
    // 6to4 2002:a.b.c.d::/48.
    if g0 == 0x2002 {
        return through("6to4", g1, g2);
    }
    if g0 == 0x2001 && g1 == 0 {
        return fixed("Teredo (2001::/32)");
    }
    if g0 == 0x0100 && g1 == 0 && g2 == 0 && g3 == 0 {
        return fixed("discard-only (100::/64)");
    }
    if g0 == 0x2001 && (g1 & 0xfff0) == 0x0010 {
        return fixed("ORCHID (2001:10::/28)");
    }
    if (g0 & 0xffc0) == 0xfe80 {
        return fixed("link-local (fe80::/10)");
    }
    if (g0 & 0xffc0) == 0xfec0 {
        return fixed("site-local (fec0::/10)");
    }
    if (g0 & 0xfe00) == 0xfc00 {
        return fixed("unique-local (fc00::/7)");
    }
    if (g0 & 0xff00) == 0xff00 {
        return fixed("multicast (ff00::/8)");
    }
    if g0 == 0x2001 && g1 == 0x0db8 {
        return fixed("documentation (2001:db8::/32)");
    }
    None
}

/// `classifyForbiddenAddress`: why `ip` must not be connected to, `None` for a public unicast
/// address. What is not an IP literal is refused.
pub fn classify_forbidden_address(ip: &str) -> Option<String> {
    let Some(literal) = normalize_ip_literal(ip) else {
        return Some("not an IP literal".to_owned());
    };
    if literal.contains(':') {
        return match parse_ipv6(&literal) {
            Some(groups) => classify_ipv6(&groups),
            None => Some("unparsable IPv6".to_owned()),
        };
    }
    classify_ipv4(&literal).map(str::to_owned)
}

/// `isForbiddenAddress`.
pub fn is_forbidden_address(ip: &str) -> bool {
    classify_forbidden_address(ip).is_some()
}
