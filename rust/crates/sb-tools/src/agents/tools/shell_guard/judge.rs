//! Which parts of a word can be a path, and whether what they can become is protected.

use sb_js::{JsError, path};
use sb_security::security::path_guard::is_sensitive_path;

use super::glob_fs::expand_glob;
use super::{
    Part, Pattern, Scope, Wild, any_pattern, drop_lead, exec, fixed, group, lead_text, lossy,
    merge, test, units,
};
use crate::agents::tools::js::cwd;

/// Names a protected path can take below some directory, used only when an expansion cannot be
/// evaluated. Membership is not what refuses; the blocklist still decides for the whole path.
const SAMPLE_NAMES: [&str; 35] = [
    ".env",
    ".env.local",
    ".env.production",
    "x.env",
    ".strada-lease-owner.json",
    ".strada-lease-seed.json",
    "config",
    "credentials",
    ".git/config",
    ".git/credentials",
    ".ssh/id_rsa",
    ".ssh/config",
    "credentials.json",
    "secret.json",
    "secrets.json",
    "secret.yml",
    "secrets.yaml",
    "secrets.yml",
    "secret.yaml",
    "id_rsa",
    "id_ed25519",
    "x.pem",
    "x.key",
    "x.pfx",
    "x.p12",
    "x.keystore",
    "x.jks",
    "keystore.properties",
    "google-services.json",
    "GoogleService-Info.plist",
    ".npmrc",
    ".netrc",
    ".git-credentials",
    ".pgpass",
    "config.json",
];
const MORE_SAMPLE_NAMES: [&str; 4] = ["auth.json", "hosts.yml", "hosts.yaml", "x.operator.json"];

fn sample_tails() -> Vec<String> {
    let names = || SAMPLE_NAMES.iter().chain(&MORE_SAMPLE_NAMES);
    names()
        .map(|name| (*name).to_owned())
        .chain(names().map(|name| format!("x/{name}")))
        .collect()
}

const ONE_CHARS: &str = "abcdefghijklmnopqrstuvwxyz0123456789._-";

fn is(u: u16, byte: u8) -> bool {
    u == u16::from(byte)
}

fn separator(u: u16) -> bool {
    is(u, b'/') || is(u, b'\\')
}

fn resolve(parts: &[&str]) -> String {
    path::resolve(parts, cwd)
}

fixed!(ASSIGNMENT_LEAD, r"^[A-Za-z_]\w*=", "");

/// The parts of a word that can be a path: all of it, a flag's or assignment's value, an
/// `@file`.
pub(crate) fn candidates(p: &Pattern) -> Result<Vec<Pattern>, JsError> {
    let lead = lead_text(p);
    let mut out: Vec<Pattern> = Vec::new();
    if lead.first().is_some_and(|&u| is(u, b'-')) {
        match lead.iter().position(|&u| is(u, b'=')) {
            Some(eq) if eq > 0 => out.push(drop_lead(p, eq + 1)),
            _ => {
                if !lead.get(1).is_some_and(|&u| is(u, b'-')) {
                    out.push(drop_lead(p, lead.len().min(2)));
                }
            }
        }
    } else {
        out.push(p.clone());
        if let Some(found) = exec(&ASSIGNMENT_LEAD, lead)? {
            out.push(drop_lead(
                p,
                group(&found, lead, 0).unwrap_or_default().len(),
            ));
        }
    }
    let files: Vec<Pattern> = out
        .iter()
        .filter(|c| lead_text(c).first().is_some_and(|&u| is(u, b'@')))
        .map(|c| drop_lead(c, 1))
        .collect();
    out.extend(files);
    out.retain(|c| !c.is_empty());
    Ok(out)
}

pub(crate) fn judge(p: &Pattern, scope: &Scope<'_>, is_file: bool) -> Result<bool, JsError> {
    let lead = lead_text(p);
    let mut pattern = p.clone();
    if lead.first().is_some_and(|&u| is(u, b'~')) {
        // `~` and `~/…` are this user's home; `~name`, `~+`, `~-` are not known here.
        let prefix = lead
            .iter()
            .position(|&u| separator(u))
            .map_or(lead, |end| lead.get(..end).unwrap_or_default());
        let mut parts = if prefix == [u16::from(b'~')] {
            vec![Part::Text(units(&scope.home))]
        } else {
            any_pattern()
        };
        parts.push(Part::Text(
            lead.get(prefix.len()..).unwrap_or_default().to_vec(),
        ));
        parts.extend(p.iter().skip(1).cloned());
        pattern = merge(parts);
    }
    if pattern.iter().all(|part| matches!(part, Part::Text(_))) {
        return judge_literal(lead_text(&pattern), lead, scope, is_file);
    }
    let unknown = pattern.iter().any(|part| {
        matches!(
            part,
            Part::Wild {
                wild: Wild::Any,
                ..
            }
        )
    });
    if unknown {
        return could_be_sensitive(&pattern, scope);
    }
    // A glob is expanded by the shell against the disk: judge what it matches. One that
    // matches nothing stays as written (bash's default), so judge that.
    let Some(matches) = expand_glob(&pattern, scope)? else {
        return could_be_sensitive(&pattern, scope);
    };
    if matches.is_empty() {
        let literal: Vec<u16> = pattern
            .iter()
            .flat_map(|part| match part {
                Part::Text(text) => text,
                Part::Wild { raw, .. } => raw,
            })
            .copied()
            .collect();
        return judge_literal(&literal, lead, scope, is_file);
    }
    for at in &matches {
        if is_sensitive_path(at)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Only names shaped like paths (or redirection targets): `environment` is not `.env`,
/// `grep process.env` names a pattern, not a file.
fn judge_literal(
    text: &[u16],
    lead: &[u16],
    scope: &Scope<'_>,
    is_file: bool,
) -> Result<bool, JsError> {
    let path_shaped = is_file
        || text.iter().any(|&u| separator(u))
        || lead.first().is_some_and(|&u| is(u, b'.') || is(u, b'~'));
    if !path_shaped {
        return Ok(false);
    }
    let text = lossy(text);
    if path::is_absolute(&text) {
        is_sensitive_path(&text)
    } else {
        is_sensitive_path(&resolve(&[scope.cwd, &text]))
    }
}

/// Could some expansion of the pattern be a protected path? Three views, each decided by the
/// blocklist itself: the fixed directory the expansion happens in, the sample names the
/// expansion can take there, and the shortest text each wildcard can supply.
fn could_be_sensitive(p: &Pattern, scope: &Scope<'_>) -> Result<bool, JsError> {
    let first_wild = p
        .iter()
        .position(|part| matches!(part, Part::Wild { .. }))
        .unwrap_or(p.len().saturating_sub(1));
    let lead: Vec<u16> = p
        .iter()
        .take(first_wild)
        .flat_map(|part| match part {
            Part::Text(text) => text.as_slice(),
            Part::Wild { .. } => &[],
        })
        .copied()
        .collect();
    let cut = lead
        .iter()
        .rposition(|&u| separator(u))
        .map_or(0, |i| i + 1);
    let dir = lossy(lead.get(..cut).unwrap_or_default());
    let base_dir = if dir.is_empty() {
        resolve(&[scope.cwd])
    } else {
        resolve(&[scope.cwd, &dir])
    };
    // One separator at its end, whether `resolve` left one (a drive's or the system's root) or not.
    let base = format!("{}{}", base_dir.trim_end_matches(path::SEP), path::SEP);
    if is_sensitive_path(&format!("{base}x"))? {
        return Ok(true);
    }

    let mut parts = vec![Part::Text(lead.get(cut..).unwrap_or_default().to_vec())];
    parts.extend(p.iter().skip(first_wild).cloned());
    let rest = merge(parts);
    let mut source = units("^");
    source.extend(to_regex(&rest, scope.dot_matches));
    source.extend(units("$"));
    let matcher = sb_js::jsre::RegExp::new(&source, "i")?;
    for tail in sample_tails() {
        if test(&matcher, &units(&tail))? && is_sensitive_path(&format!("{base}{tail}"))? {
            return Ok(true);
        }
    }

    for text in instantiations(p, scope.dot_matches) {
        let text = lossy(&text);
        let at = if path::is_absolute(&text) {
            resolve(&[&text])
        } else {
            resolve(&[scope.cwd, &text])
        };
        if is_sensitive_path(&at)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn to_regex(p: &[Part], dot_matches: bool) -> Vec<u16> {
    let mut out = Vec::new();
    let mut segment_start = true;
    for part in p {
        match part {
            Part::Text(text) => {
                for &u in text {
                    if separator(u) {
                        out.extend(units(r"[/\\]"));
                    } else {
                        if char::from_u32(u32::from(u))
                            .is_some_and(|c| r".*+?^${}()|[]\".contains(c))
                        {
                            out.push(u16::from(b'\\'));
                        }
                        out.push(u);
                    }
                    segment_start = separator(u);
                }
            }
            Part::Wild { wild, .. } => {
                // A glob does not match a leading dot unless the shell was told to;
                // `**` obeys that in every directory it crosses.
                if segment_start && !dot_matches && *wild != Wild::Any {
                    out.extend(units(r"(?!\.)"));
                }
                out.extend(units(match wild {
                    Wild::Any => ".*",
                    Wild::Deep if dot_matches => ".*",
                    Wild::Deep => r"(?:[^/\\]*(?:[/\\](?!\.)[^/\\]*)*)",
                    Wild::Star => r"[^/\\]*",
                    Wild::One => r"[^/\\]",
                }));
                segment_start = false;
            }
        }
    }
    out
}

fn fill_with(p: &[Part], mut pick: impl FnMut(Wild, usize) -> Vec<u16>) -> Vec<u16> {
    let mut out = Vec::new();
    for (index, part) in p.iter().enumerate() {
        match part {
            Part::Text(text) => out.extend_from_slice(text),
            Part::Wild { wild, .. } => out.extend(pick(*wild, index)),
        }
    }
    out
}

/// The pattern with each `*`/unknown filled by "" or "x" and each `?` by every name character;
/// then each `*`/unknown in turn as a protected directory.
fn instantiations(p: &[Part], dot_matches: bool) -> Vec<Vec<u16>> {
    let ones = p
        .iter()
        .filter(|part| {
            matches!(
                part,
                Part::Wild {
                    wild: Wild::One,
                    ..
                }
            )
        })
        .count();
    let one_fills = if ones <= 2 {
        product(ones)
    } else {
        vec![vec![u16::from(b'x'); ones]]
    };
    let mut out = Vec::new();
    for fill in ["", "x"] {
        let fill = units(fill);
        for chars in &one_fills {
            let mut k = 0;
            out.push(fill_with(p, |wild, _| {
                if wild == Wild::One {
                    let ch = chars.get(k).copied().unwrap_or(u16::from(b'x'));
                    k += 1;
                    vec![ch]
                } else {
                    fill.clone()
                }
            }));
        }
    }
    for (at, part) in p.iter().enumerate() {
        let Part::Wild { wild, .. } = part else {
            continue;
        };
        if *wild == Wild::One {
            continue;
        }
        let segment_start = match at.checked_sub(1).and_then(|i| p.get(i)) {
            None => true,
            Some(Part::Text(text)) => text.last().is_some_and(|&u| separator(u)),
            Some(Part::Wild { .. }) => false,
        };
        if *wild != Wild::Any && !dot_matches && (segment_start || *wild == Wild::Deep) {
            continue;
        }
        out.push(fill_with(p, |_, index| {
            units(if index == at { ".ssh" } else { "x" })
        }));
    }
    out
}

fn product(n: usize) -> Vec<Vec<u16>> {
    let mut out: Vec<Vec<u16>> = vec![Vec::new()];
    for _ in 0..n {
        out = out
            .iter()
            .flat_map(|prefix| {
                ONE_CHARS.encode_utf16().map(|ch| {
                    let mut next = prefix.clone();
                    next.push(ch);
                    next
                })
            })
            .collect();
    }
    out
}
