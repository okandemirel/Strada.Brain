//! The paths a glob matches now, walked the way bash walks it: segment by segment, no
//! leading-dot match unless the pattern or dotglob allows it, `**` recursive only under
//! globstar.

use std::fs;

use sb_js::dir::{DirEntry, Kind, read_dir_sorted};
use sb_js::jsre::RegExp;
use sb_js::{JsError, path};

use super::{Part, Pattern, Scope, Wild, exec, fixed, group, lead_text, lossy, test, units};

fn resolve(p: &str) -> String {
    path::resolve(&[p], crate::agents::tools::js::cwd)
}

fn is_dir(at: &str, entry: &DirEntry) -> bool {
    match entry.kind {
        Kind::Directory => true,
        Kind::Symlink => fs::metadata(path::named(at)).is_ok_and(|m| m.is_dir()),
        _ => false,
    }
}

fn is_text(part: &Part) -> bool {
    matches!(part, Part::Text(_))
}

/// `None` when the walk would exceed the entry budget: the caller then judges the pattern
/// conservatively.
pub(crate) fn expand_glob(p: &Pattern, scope: &Scope<'_>) -> Result<Option<Vec<String>>, JsError> {
    // `scope.cmd || sep === "\\"`: Windows' own separator splits there whichever reading.
    let is_sep = |u: u16| {
        u == u16::from(b'/') || ((scope.cmd || path::SEP == '\\') && u == u16::from(b'\\'))
    };
    let mut segments: Vec<Vec<Part>> = vec![Vec::new()];
    for part in p {
        let Part::Text(text) = part else {
            if let Some(last) = segments.last_mut() {
                last.push(part.clone());
            }
            continue;
        };
        for (k, piece) in text.split(|&u| is_sep(u)).enumerate() {
            if k > 0 {
                segments.push(Vec::new());
            }
            if !piece.is_empty()
                && let Some(last) = segments.last_mut()
            {
                last.push(Part::Text(piece.to_vec()));
            }
        }
    }
    let lead = lead_text(p);
    let absolute = path::is_absolute(&lossy(lead));
    let root = if absolute {
        let upto = lead.iter().position(|&u| is_sep(u)).map_or(0, |at| at + 1);
        let head = lead.get(..upto).filter(|h| !h.is_empty()).unwrap_or(lead);
        resolve(&lossy(head))
    } else {
        resolve(scope.cwd)
    };
    // An absolute pattern's first segment is its root (`""` on POSIX).
    if absolute && !segments.is_empty() {
        segments.remove(0);
    }

    let mut budget = scope.glob_entry_budget;
    let mut current = vec![root];
    let mut globbed = false;
    let count = segments.len();
    for (k, segment) in segments.iter().enumerate() {
        let last = k + 1 == count;
        if segment.is_empty() {
            continue;
        }
        if segment.iter().all(is_text) {
            let name = lossy(lead_text(segment));
            current = current
                .iter()
                .map(|dir| path::join(&[dir, &name]))
                .collect();
            if globbed {
                current.retain(|at| fs::symlink_metadata(path::named(at)).is_ok());
            }
            continue;
        }
        globbed = true;
        let deep = scope.globstar
            && segment.len() == 1
            && matches!(
                segment.first(),
                Some(Part::Wild {
                    wild: Wild::Deep,
                    ..
                })
            );
        let mut walk = Walk {
            matcher: segment_regex(segment, scope)?,
            budget,
            last,
            next: Vec::new(),
        };
        for dir in &current {
            // `**/` also matches zero directories.
            if deep && !last {
                walk.next.push(dir.clone());
            }
            if !walk.dir(dir, deep)? {
                return Ok(None);
            }
        }
        budget = walk.budget;
        current = walk.next;
    }
    Ok(Some(current))
}

struct Walk {
    matcher: RegExp,
    budget: f64,
    last: bool,
    next: Vec<String>,
}

impl Walk {
    /// False when the budget ran out.
    fn dir(&mut self, dir: &str, recursive: bool) -> Result<bool, JsError> {
        // A directory that cannot be read lists nothing, at no cost.
        let entries = if dir.contains('\0') {
            Vec::new()
        } else {
            match read_dir_sorted(dir) {
                Ok(entries) => {
                    self.budget -= entries.len() as f64 + 1.0;
                    if self.budget < 0.0 {
                        return Ok(false);
                    }
                    entries
                }
                Err(_) => Vec::new(),
            }
        };
        for entry in &entries {
            let at = path::join(&[dir, &entry.name]);
            let directory = is_dir(&at, entry);
            if !test(&self.matcher, &units(&entry.name))? {
                continue;
            }
            if self.last || directory {
                self.next.push(at.clone());
            }
            if recursive && directory && entry.kind != Kind::Symlink && !self.dir(&at, true)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// `text.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&")`.
fn escape(text: &[u16], specials: &str, out: &mut Vec<u16>) {
    for &u in text {
        if char::from_u32(u32::from(u)).is_some_and(|c| specials.contains(c)) {
            out.push(u16::from(b'\\'));
        }
        out.push(u);
    }
}

/// One path segment of a glob as an anchored regex over a directory entry name.
fn segment_regex(segment: &[Part], scope: &Scope<'_>) -> Result<RegExp, JsError> {
    let mut out = units("^");
    for (index, part) in segment.iter().enumerate() {
        match part {
            Part::Text(text) => escape(text, r".*+?^${}()|[]\/", &mut out),
            Part::Wild { wild, cls, .. } => {
                // A glob does not match a leading dot unless the shell was told to.
                if index == 0 && !scope.dot_matches {
                    out.extend(units(r"(?!\.)"));
                }
                match wild {
                    Wild::One => out.extend(class_regex(cls.as_deref())?),
                    Wild::Any => out.extend(units(".*")),
                    Wild::Deep | Wild::Star => out.extend(units("[^/]*")),
                }
            }
        }
    }
    out.extend(units("$"));
    match RegExp::new(&out, if scope.nocase { "iu" } else { "u" }) {
        Ok(re) => Ok(re),
        // A class JavaScript cannot express: widen it to any character.
        Err(error) => {
            let has_class = segment
                .iter()
                .any(|p| matches!(p, Part::Wild { cls: Some(_), .. }));
            // Not reached: without a class the pattern is escaped text and fixed pieces, which
            // always compile.
            if !has_class {
                return Err(error);
            }
            let widened: Vec<Part> = segment
                .iter()
                .map(|p| match p {
                    Part::Wild {
                        raw, cls: Some(_), ..
                    } => Part::Wild {
                        wild: Wild::One,
                        raw: raw.clone(),
                        cls: None,
                    },
                    other => other.clone(),
                })
                .collect();
            segment_regex(&widened, scope)
        }
    }
}

/// `POSIX_CLASSES[name]`, with what a plain object answers for its prototype's names.
fn posix_class(name: &str) -> Option<String> {
    let class = match name {
        "alpha" => "a-zA-Z",
        "digit" => "0-9",
        "alnum" => "a-zA-Z0-9",
        "upper" => "A-Z",
        "lower" => "a-z",
        "xdigit" => "0-9a-fA-F",
        "space" => r"\s",
        "__proto__" => "[object Object]",
        "constructor" => "function Object() { [native code] }",
        other if super::PROTOTYPE_NAMES.contains(&other) => {
            return Some(format!("function {other}() {{ [native code] }}"));
        }
        _ => return None,
    };
    Some(class.to_owned())
}

fixed!(NAMED_CLASS, r"^\[:(\w+):\]", "");

/// A bash bracket expression as a JavaScript character class (`[!a-c]`, `[[:digit:]]`).
fn class_regex(body: Option<&[u16]>) -> Result<Vec<u16>, JsError> {
    let Some(body) = body else {
        return Ok(units("[^/]"));
    };
    let negate = body
        .first()
        .is_some_and(|&u| u == u16::from(b'!') || u == u16::from(b'^'));
    let first = usize::from(negate);
    let mut out = Vec::new();
    let mut i = first;
    while let Some(&ch) = body.get(i) {
        let rest = body.get(i..).unwrap_or_default();
        if let Some(named) = exec(&NAMED_CLASS, rest)? {
            let name = lossy(&group(&named, rest, 1).unwrap_or_default());
            let Some(class) = posix_class(&name) else {
                return Ok(units("[^/]"));
            };
            out.extend(units(&class));
            i += group(&named, rest, 0).unwrap_or_default().len();
            continue;
        }
        let range = ch == u16::from(b'-') && i > first && i + 1 < body.len();
        if range {
            out.push(ch);
        } else {
            escape(&[ch], r"\][^/-", &mut out);
        }
        i += 1;
    }
    let mut whole = units(if negate { "[^/" } else { "(?!/)[" });
    whole.extend(out);
    whole.extend(units("]"));
    Ok(whole)
}
