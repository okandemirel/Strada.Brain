//! `minimatch` 10 as the app and `glob` call it: comments and negation off, extended globs off.
//! Every caller that hands over a pattern of a user's passes `noext`; the rest pass fixed
//! literals, none of which holds an extended glob.

use std::borrow::Cow;
use std::cell::RefCell;

use crate::jsre::RegExp;
use crate::{ErrorKind, JsError};

use super::{Platform, brace_expand};

const MAX_PATTERN_LENGTH: usize = 65_536;
const MAX_GLOBSTAR_DEPTH: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Braces stay as they are; the caller has expanded them.
    pub nobrace: bool,
    pub nocase: bool,
    pub dot: bool,
    /// `glob` compares literal parts itself, so it asks for no expression for their case.
    pub nocase_magic_only: bool,
    /// 0 or 2; nothing asks for the library's default of 1.
    pub optimization_level: u8,
    pub platform: Platform,
}

/// The library's shortcuts, which answer in place of the expression for the commonest parts.
#[derive(Clone, Debug)]
enum Fast {
    Star,
    /// `*.cs`: the end of the name, lower-cased when case is ignored.
    StarDotExt(String),
    /// `???.cs`: the length of the whole run and the end of the name.
    QuestionMarks(usize, String),
    StarDotStar,
    DotStar,
}

/// A path part with wildcards in it.
#[derive(Clone, Debug)]
pub struct Magic {
    source: String,
    flags: String,
    regex: RefCell<RegExp>,
    fast: Option<Fast>,
    dot: bool,
    nocase: bool,
}

impl Magic {
    /// The source of the expression, without its anchors.
    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn flags(&self) -> &str {
        &self.flags
    }

    /// `part.test(name)`.
    pub fn test(&self, name: &str) -> bool {
        let lower = |s: &str| {
            if self.nocase {
                s.to_lowercase()
            } else {
                s.to_owned()
            }
        };
        let hidden = if self.dot {
            name == "." || name == ".."
        } else {
            name.starts_with('.')
        };
        match &self.fast {
            Some(Fast::Star) => !name.is_empty() && !hidden,
            Some(Fast::StarDotExt(ext)) => {
                // With `dot`, this one lets `.` and `..` through too.
                (self.dot || !name.starts_with('.')) && lower(name).ends_with(ext.as_str())
            }
            Some(Fast::QuestionMarks(length, ext)) => {
                crate::len16(name) == *length && !hidden && lower(name).ends_with(ext.as_str())
            }
            Some(Fast::StarDotStar) => !hidden && name.contains('.'),
            Some(Fast::DotStar) => name != "." && name != ".." && name.starts_with('.'),
            None => {
                let units: Vec<u16> = name.encode_utf16().collect();
                // A name is at most a few hundred units: the engine cannot run out of stack.
                self.regex.borrow_mut().try_test(&units).unwrap_or(false)
            }
        }
    }
}

/// One part of a parsed pattern, between two slashes.
#[derive(Clone, Debug)]
pub enum Part {
    /// `**`.
    GlobStar,
    Literal(String),
    Magic(Box<Magic>),
}

impl Part {
    /// Whether a name is this part. `**` is never asked.
    fn matches(&self, name: &str) -> bool {
        match self {
            Part::GlobStar => false,
            Part::Literal(text) => text == name,
            Part::Magic(magic) => magic.test(name),
        }
    }
}

fn is_drive(part: &str) -> bool {
    matches!(part.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())
}

fn is_bare_drive(part: &str) -> bool {
    matches!(part.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic())
}

// --- Character classes and the expression of one part ------------------------------------------

/// `[...]` as expression source, and how many units of the glob it took (0: not a class).
struct Class {
    source: Vec<u16>,
    unicode: bool,
    consumed: usize,
    /// A class of one character is not a wildcard.
    magic: bool,
}

const POSIX_CLASSES: [(&str, &str, bool, bool); 14] = [
    ("[:alnum:]", "\\p{L}\\p{Nl}\\p{Nd}", true, false),
    ("[:alpha:]", "\\p{L}\\p{Nl}", true, false),
    ("[:ascii:]", "\\x00-\\x7f", false, false),
    ("[:blank:]", "\\p{Zs}\\t", true, false),
    ("[:cntrl:]", "\\p{Cc}", true, false),
    ("[:digit:]", "\\p{Nd}", true, false),
    ("[:graph:]", "\\p{Z}\\p{C}", true, true),
    ("[:lower:]", "\\p{Ll}", true, false),
    ("[:print:]", "\\p{C}", true, false),
    ("[:punct:]", "\\p{P}", true, false),
    ("[:space:]", "\\p{Z}\\t\\r\\n\\v\\f", true, false),
    ("[:upper:]", "\\p{Lu}", true, false),
    ("[:word:]", "\\p{L}\\p{Nl}\\p{Nd}\\p{Pc}", true, false),
    ("[:xdigit:]", "A-Fa-f0-9", false, false),
];

fn is(unit: u16, c: char) -> bool {
    u32::from(unit) == u32::from(c)
}

fn starts_with_at(glob: &[u16], at: usize, text: &str) -> bool {
    let mut units = glob.iter().skip(at);
    text.encode_utf16().all(|u| units.next() == Some(&u))
}

/// `[[\]\\-]` escaped, which is all a class needs.
fn class_escape(out: &mut Vec<u16>, unit: u16) {
    if ['[', ']', '\\', '-'].iter().any(|&c| is(unit, c)) {
        out.push(u16::from(b'\\'));
    }
    out.push(unit);
}

/// `regExpEscape`: `[-[\]{}()*+?.,\\^$|#\s]`.
fn regex_escape(out: &mut Vec<u16>, unit: u16) {
    let special = "-[]{}()*+?.,\\^$|#".chars().any(|c| is(unit, c))
        || char::from_u32(u32::from(unit)).is_some_and(crate::is_js_space);
    if special {
        out.push(u16::from(b'\\'));
    }
    out.push(unit);
}

fn parse_class(glob: &[u16], position: usize) -> Class {
    let not_a_class = Class {
        source: Vec::new(),
        unicode: false,
        consumed: 0,
        magic: false,
    };
    // A class nothing can satisfy, which takes the rest of the part with it.
    let poison = || Class {
        source: "$.".encode_utf16().collect(),
        unicode: false,
        consumed: glob.len() - position,
        magic: true,
    };
    let mut ranges: Vec<Vec<u16>> = Vec::new();
    let mut negations: Vec<u16> = Vec::new();
    let mut i = position + 1;
    let mut saw_start = false;
    let mut unicode = false;
    let mut escaping = false;
    let mut negate = false;
    let mut end = position;
    let mut range_start: Option<u16> = None;
    'outer: while let Some(&c) = glob.get(i) {
        if (is(c, '!') || is(c, '^')) && i == position + 1 {
            negate = true;
            i += 1;
            continue;
        }
        if is(c, ']') && saw_start && !escaping {
            end = i + 1;
            break;
        }
        saw_start = true;
        if is(c, '\\') && !escaping {
            escaping = true;
            i += 1;
            continue;
        }
        if is(c, '[') && !escaping {
            for (name, class, needs_unicode, negated) in POSIX_CLASSES {
                if starts_with_at(glob, i, name) {
                    if range_start.is_some() {
                        return poison();
                    }
                    i += name.encode_utf16().count();
                    if negated {
                        negations.extend(class.encode_utf16());
                    } else {
                        ranges.push(class.encode_utf16().collect());
                    }
                    unicode |= needs_unicode;
                    continue 'outer;
                }
            }
        }
        escaping = false;
        if let Some(from) = range_start.take() {
            let mut range = Vec::new();
            if c > from {
                class_escape(&mut range, from);
                range.push(u16::from(b'-'));
                class_escape(&mut range, c);
                ranges.push(range);
            } else if c == from {
                class_escape(&mut range, c);
                ranges.push(range);
            }
            i += 1;
            continue;
        }
        let mut single = Vec::new();
        class_escape(&mut single, c);
        if starts_with_at(glob, i + 1, "-]") {
            class_escape(&mut single, u16::from(b'-'));
            ranges.push(single);
            i += 2;
            continue;
        }
        if starts_with_at(glob, i + 1, "-") {
            range_start = Some(c);
            i += 2;
            continue;
        }
        ranges.push(single);
        i += 1;
    }
    if end < i {
        return not_a_class;
    }
    if ranges.is_empty() && negations.is_empty() {
        return poison();
    }
    // A class of one character, like `[_]`, is that character.
    if negations.is_empty()
        && !negate
        && let [only] = ranges.as_slice()
    {
        let line_end = |u: u16| matches!(u, 0x0a | 0x0d | 0x2028 | 0x2029);
        let one = match only.as_slice() {
            [c] if !line_end(*c) => Some(*c),
            [slash, c] if is(*slash, '\\') && !line_end(*c) => Some(*c),
            _ => None,
        };
        if let Some(c) = one {
            let mut source = Vec::new();
            regex_escape(&mut source, c);
            return Class {
                source,
                unicode: false,
                consumed: end - position,
                magic: false,
            };
        }
    }
    let class = |negate: bool, inner: Vec<u16>| {
        let mut out = vec![u16::from(b'[')];
        if negate {
            out.push(u16::from(b'^'));
        }
        out.extend(inner);
        out.push(u16::from(b']'));
        out
    };
    let has_ranges = !ranges.is_empty();
    let positive = class(negate, ranges.concat());
    let negative = class(!negate, negations.clone());
    let source = if has_ranges && !negations.is_empty() {
        let mut both = vec![u16::from(b'(')];
        both.extend(positive);
        both.push(u16::from(b'|'));
        both.extend(negative);
        both.push(u16::from(b')'));
        both
    } else if has_ranges {
        positive
    } else {
        negative
    };
    Class {
        source,
        unicode,
        consumed: end - position,
        magic: true,
    }
}

/// `AST.#parseGlob`: the source, whether it has a wildcard, and whether it needs `u`.
fn parse_glob(glob: &[u16]) -> (Vec<u16>, bool, bool) {
    let mut out: Vec<u16> = Vec::new();
    let mut escaping = false;
    let mut unicode = false;
    let mut magic = false;
    let mut in_star = false;
    let only_stars = glob.iter().all(|&u| is(u, '*'));
    let mut i = 0;
    while let Some(&c) = glob.get(i) {
        let at = i;
        i += 1;
        if escaping {
            escaping = false;
            if "().*{}+?[]^$\\!".chars().any(|s| is(c, s)) {
                out.push(u16::from(b'\\'));
            }
            out.push(c);
            continue;
        }
        if is(c, '*') {
            if !in_star {
                in_star = true;
                out.extend(if only_stars { "[^/]+?" } else { "[^/]*?" }.encode_utf16());
                magic = true;
            }
            continue;
        }
        in_star = false;
        if is(c, '\\') {
            if at + 1 == glob.len() {
                out.extend("\\\\".encode_utf16());
            } else {
                escaping = true;
            }
            continue;
        }
        if is(c, '[') {
            let class = parse_class(glob, at);
            if class.consumed > 0 {
                magic |= class.magic;
                unicode |= class.unicode;
                out.extend(class.source);
                i = at + class.consumed;
                continue;
            }
        }
        if is(c, '?') {
            out.extend("[^/]".encode_utf16());
            magic = true;
            continue;
        }
        regex_escape(&mut out, c);
    }
    (out, magic, unicode)
}

/// `unescape`: `[x]` and then `\x` become `x`.
fn unescape(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let plain = |c: char| c != '/' && c != '\\';
    let line_end = |c: char| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    // `/((?!\\).|^)\[([^/\\])\]/g`
    let mut first = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let class_at = |at: usize| match chars.get(at..at + 3) {
            Some(['[', c, ']']) if plain(*c) => Some(*c),
            _ => None,
        };
        let here = chars.get(i).copied().unwrap_or_default();
        if here != '\\'
            && !line_end(here)
            && let Some(c) = class_at(i + 1)
        {
            first.push(here);
            first.push(c);
            i += 4;
        } else if i == 0
            && let Some(c) = class_at(0)
        {
            first.push(c);
            i += 3;
        } else {
            first.push(here);
            i += 1;
        }
    }
    // `/\\([^/])/g`
    let mut out = String::new();
    let mut rest = first.into_iter().peekable();
    while let Some(c) = rest.next() {
        match rest.peek() {
            Some(&next) if c == '\\' && next != '/' => {
                out.push(next);
                rest.next();
            }
            _ => out.push(c),
        }
    }
    out
}

/// Which shortcut a part gets, from the library's five expressions over its text.
fn fast_test(part: &str, nocase: bool) -> Option<Fast> {
    let lower = |s: &str| {
        if nocase {
            s.to_lowercase()
        } else {
            s.to_owned()
        }
    };
    let wild = |c: char| "+@!?*[(".contains(c);
    let stars = |s: &str| !s.is_empty() && s.chars().all(|c| c == '*');
    // `^\*+$`
    if stars(part) {
        return Some(Fast::Star);
    }
    // `^\*+([^+@!?*[(]*)$`
    let after_stars = part.trim_start_matches('*');
    if part.starts_with('*') && !after_stars.contains(wild) {
        return Some(Fast::StarDotExt(lower(after_stars)));
    }
    // `^\?+([^+@!?*[(]*)?$`
    let after_marks = part.trim_start_matches('?');
    if part.starts_with('?') && !after_marks.contains(wild) {
        // The shortcut measures the marks and the extension together.
        return Some(Fast::QuestionMarks(crate::len16(part), lower(after_marks)));
    }
    // `^\*+\.\*+$`
    if part.starts_with('*') && after_stars.strip_prefix('.').is_some_and(stars) {
        return Some(Fast::StarDotStar);
    }
    // `^\.\*+$`
    part.strip_prefix('.')
        .is_some_and(stars)
        .then_some(Fast::DotStar)
}

// --- The pattern -------------------------------------------------------------------------------

/// `new Minimatch(pattern, options)`.
#[derive(Clone, Debug)]
pub struct Minimatch {
    options: Options,
    empty: bool,
    set: Vec<Vec<Part>>,
    glob_parts: Vec<Vec<String>>,
}

/// `String.split(/\/+/)`.
fn split_slashes(path: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = path;
    while let Some((head, tail)) = rest.split_once('/') {
        parts.push(head.to_owned());
        rest = tail.trim_start_matches('/');
    }
    parts.push(rest.to_owned());
    parts
}

fn part_at(parts: &[String], at: usize) -> Option<&str> {
    parts.get(at).map(String::as_str)
}

/// Removes `.` and `` parts inside a path, and a `.` that stands for nothing.
fn drop_dot_parts(parts: &mut Vec<String>) -> bool {
    let mut changed = false;
    let mut i = 1;
    while i + 1 < parts.len() {
        let part = part_at(parts, i).unwrap_or_default();
        let root = i == 1 && part.is_empty() && part_at(parts, 0) == Some("");
        if !root && (part == "." || part.is_empty()) {
            parts.remove(i);
            changed = true;
        } else {
            i += 1;
        }
    }
    if parts.len() == 2
        && part_at(parts, 0) == Some(".")
        && matches!(part_at(parts, 1), Some("." | ""))
    {
        parts.pop();
        changed = true;
    }
    changed
}

/// The next position after `from` (which may be before the start) holding `text`.
fn position_after(parts: &[String], text: &str, from: isize) -> Option<isize> {
    let start = usize::try_from(from + 1).unwrap_or(0);
    let found = parts.iter().skip(start).position(|p| p == text)?;
    isize::try_from(start + found).ok()
}

fn usize_of(i: isize) -> usize {
    usize::try_from(i).unwrap_or(0)
}

impl Minimatch {
    pub fn new(pattern: &str, options: Options) -> Result<Self, JsError> {
        if crate::len16(pattern) > MAX_PATTERN_LENGTH {
            return Err(JsError {
                kind: ErrorKind::TypeError,
                message: "pattern is too long".to_owned(),
            });
        }
        let mut this = Self {
            options,
            empty: pattern.is_empty(),
            set: Vec::new(),
            glob_parts: Vec::new(),
        };
        if this.empty {
            return Ok(this);
        }
        let mut expanded = if options.nobrace {
            vec![pattern.to_owned()]
        } else {
            brace_expand(pattern, None)
        };
        let mut seen = std::collections::HashSet::new();
        expanded.retain(|p| seen.insert(p.clone()));
        let windows = options.platform == Platform::Win32;
        let raw: Vec<Vec<String>> = expanded.iter().map(|p| this.slash_split(p)).collect();
        this.glob_parts = this.preprocess(raw);
        for parts in &this.glob_parts {
            let mut from = 0;
            let mut parsed = Vec::with_capacity(parts.len());
            if windows && options.nocase {
                let magic = |s: &str| {
                    s.contains(['?', '*'])
                        || s.contains(['[', ']'])
                        || ["+(", "@(", "!("]
                            .iter()
                            .any(|e| s.contains(e) && s.contains(')'))
                };
                let unc = part_at(parts, 0) == Some("")
                    && part_at(parts, 1) == Some("")
                    && (part_at(parts, 2) == Some("?") || !part_at(parts, 2).is_some_and(magic))
                    && !part_at(parts, 3).is_some_and(magic);
                if unc {
                    from = 4;
                } else if part_at(parts, 0).is_some_and(is_drive) {
                    from = 1;
                }
            }
            for (i, part) in parts.iter().enumerate() {
                parsed.push(if i < from {
                    Part::Literal(part.clone())
                } else {
                    this.parse(part)?
                });
            }
            this.set.push(parsed);
        }
        if windows {
            for (parsed, parts) in this.set.iter_mut().zip(&this.glob_parts) {
                let unc_drive = matches!(parsed.as_slice(), [Part::Literal(a), Part::Literal(b), _, Part::Literal(d), ..]
                    if a.is_empty() && b.is_empty() && is_bare_drive(d));
                if unc_drive
                    && part_at(parts, 2) == Some("?")
                    && let Some(slot) = parsed.get_mut(2)
                {
                    *slot = Part::Literal("?".to_owned());
                }
            }
        }
        Ok(this)
    }

    /// `.set`: the parsed alternatives.
    pub fn set(&self) -> &[Vec<Part>] {
        &self.set
    }

    /// `.globParts`: the text of each part of each alternative, after the optimisations.
    pub fn glob_parts(&self) -> &[Vec<String>] {
        &self.glob_parts
    }

    fn slash_split(&self, path: &str) -> Vec<String> {
        let unc = self.options.platform == Platform::Win32
            && path
                .strip_prefix("//")
                .is_some_and(|rest| rest.chars().next().is_some_and(|c| c != '/'));
        let mut parts = split_slashes(path);
        if unc {
            parts.insert(0, String::new());
        }
        parts
    }

    fn preprocess(&self, mut parts: Vec<Vec<String>>) -> Vec<Vec<String>> {
        if self.options.optimization_level >= 2 {
            Self::first_phase(&mut parts);
            self.second_phase(parts)
        } else {
            for p in &mut parts {
                p.dedup_by(|a, b| a == "**" && b == "**");
            }
            parts
        }
    }

    fn first_phase(all: &mut Vec<Vec<String>>) {
        loop {
            let mut changed = false;
            let mut n = 0;
            while let Some(mut parts) = all.get_mut(n).map(std::mem::take) {
                let mut added: Vec<Vec<String>> = Vec::new();
                let mut gs: isize = -1;
                while let Some(found) = position_after(&parts, "**", gs) {
                    gs = found;
                    let at = usize_of(gs);
                    while part_at(&parts, at + 1) == Some("**") {
                        parts.remove(at + 1);
                    }
                    // `**/../a/b` is also `../a/b` with `**` after the `..`.
                    let real = |p: Option<&str>| !matches!(p, None | Some("" | "." | ".."));
                    if part_at(&parts, at + 1) != Some("..")
                        || !real(part_at(&parts, at + 2))
                        || !real(part_at(&parts, at + 3))
                    {
                        continue;
                    }
                    changed = true;
                    parts.remove(at);
                    let mut other = parts.clone();
                    if let Some(slot) = other.get_mut(at) {
                        "**".clone_into(slot);
                    }
                    added.push(other);
                    gs -= 1;
                }
                changed |= drop_dot_parts(&mut parts);
                let mut dd: isize = 0;
                while let Some(found) = position_after(&parts, "..", dd) {
                    dd = found;
                    let at = usize_of(dd);
                    let before = at.checked_sub(1).and_then(|i| part_at(&parts, i));
                    if !matches!(before, None | Some("" | "." | ".." | "**")) {
                        changed = true;
                        let need_dot = at == 1 && part_at(&parts, at + 1) == Some("**");
                        parts.splice(at - 1..=at, need_dot.then(|| ".".to_owned()));
                        if parts.is_empty() {
                            parts.push(String::new());
                        }
                        dd -= 2;
                    }
                }
                if let Some(slot) = all.get_mut(n) {
                    *slot = parts;
                }
                all.append(&mut added);
                n += 1;
            }
            if !changed {
                return;
            }
        }
    }

    /// Merges alternatives that one other alternative covers.
    fn second_phase(&self, mut all: Vec<Vec<String>>) -> Vec<Vec<String>> {
        for i in 0..all.len().saturating_sub(1) {
            for j in i + 1..all.len() {
                let merged = match (all.get(i), all.get(j)) {
                    (Some(a), Some(b)) => self.parts_match(a, b),
                    _ => None,
                };
                if let Some(merged) = merged {
                    if let Some(slot) = all.get_mut(i) {
                        slot.clear();
                    }
                    if let Some(slot) = all.get_mut(j) {
                        *slot = merged;
                    }
                    break;
                }
            }
        }
        all.retain(|p| !p.is_empty());
        all
    }

    fn parts_match(&self, a: &[String], b: &[String]) -> Option<Vec<String>> {
        let (mut ai, mut bi) = (0, 0);
        let mut result = Vec::new();
        let mut which = ' ';
        while let (Some(x), Some(y)) = (part_at(a, ai), part_at(b, bi)) {
            let covers = |star: &str, other: &str| {
                star == "*"
                    && !other.is_empty()
                    && (self.options.dot || !other.starts_with('.'))
                    && other != "**"
            };
            if x == y {
                result.push(if which == 'b' { y } else { x }.to_owned());
                ai += 1;
                bi += 1;
            } else if x == "**" && part_at(a, ai + 1) == Some(y) {
                result.push(x.to_owned());
                ai += 1;
            } else if y == "**" && part_at(b, bi + 1) == Some(x) {
                result.push(y.to_owned());
                bi += 1;
            } else if covers(x, y) {
                if which == 'b' {
                    return None;
                }
                which = 'a';
                result.push(x.to_owned());
                ai += 1;
                bi += 1;
            } else if covers(y, x) {
                if which == 'a' {
                    return None;
                }
                which = 'b';
                result.push(y.to_owned());
                ai += 1;
                bi += 1;
            } else {
                return None;
            }
        }
        (a.len() == b.len()).then_some(result)
    }

    fn parse(&self, part: &str) -> Result<Part, JsError> {
        if part == "**" {
            return Ok(Part::GlobStar);
        }
        if part.is_empty() {
            return Ok(Part::Literal(String::new()));
        }
        let Options {
            nocase,
            dot,
            nocase_magic_only,
            ..
        } = self.options;
        let units: Vec<u16> = part.encode_utf16().collect();
        let (body, magic, unicode) = parse_glob(&units);
        let body_text = String::from_utf16_lossy(&body);
        let case_matters =
            nocase && !nocase_magic_only && part.to_uppercase() != part.to_lowercase();
        if !magic && !case_matters {
            return Ok(Part::Literal(unescape(&body_text)));
        }
        // What keeps a wildcard from taking a hidden name, or `.` and `..`.
        let dot_alone = part == "." || part == "..";
        let starts = |prefix: &str| {
            body_text
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with(['[', '.']))
        };
        let start = if dot_alone {
            ""
        } else if (dot && starts("")) || starts("\\.") || starts("\\.\\.") {
            "(?!(?:^|/)\\.\\.?(?:$|/))"
        } else if !dot && starts("") {
            "(?!\\.)"
        } else {
            ""
        };
        let mut source: Vec<u16> = start.encode_utf16().collect();
        source.extend(body);
        let mut anchored: Vec<u16> = vec![u16::from(b'^')];
        anchored.extend_from_slice(&source);
        anchored.push(u16::from(b'$'));
        let mut flags = String::new();
        if nocase {
            flags.push('i');
        }
        if unicode {
            flags.push('u');
        }
        let regex = RegExp::new(&anchored, &flags)?;
        Ok(Part::Magic(Box::new(Magic {
            source: String::from_utf16_lossy(&source),
            flags,
            regex: RefCell::new(regex),
            fast: fast_test(part, nocase),
            dot,
            nocase,
        })))
    }

    /// `.match(path)`.
    pub fn matches(&self, path: &str) -> bool {
        if self.empty {
            return path.is_empty();
        }
        let windows = self.options.platform == Platform::Win32;
        let path = if windows {
            path.replace('\\', "/")
        } else {
            path.to_owned()
        };
        let mut file = self.slash_split(&path);
        self.set
            .iter()
            .any(|pattern| self.match_one(&mut file, pattern))
    }

    fn match_one(&self, file: &mut Vec<String>, pattern: &[Part]) -> bool {
        let (mut file_from, mut pattern_from) = (0, 0);
        // Only a drive letter is ever rewritten, so the parts are not copied for every path.
        let mut pattern = Cow::Borrowed(pattern);
        if self.options.platform == Platform::Win32 {
            let drive_at = |first: Option<&str>, unc: bool| {
                if first.is_some_and(is_bare_drive) {
                    Some(0)
                } else {
                    unc.then_some(3)
                }
            };
            let literal = |i: usize| match pattern.get(i) {
                Some(Part::Literal(s)) => Some(s.as_str()),
                _ => None,
            };
            let file_unc = part_at(file, 0) == Some("")
                && part_at(file, 1) == Some("")
                && part_at(file, 2) == Some("?")
                && part_at(file, 3).is_some_and(is_bare_drive);
            let pattern_unc = literal(0) == Some("")
                && literal(1) == Some("")
                && literal(2) == Some("?")
                && literal(3).is_some_and(is_bare_drive);
            if let (Some(f), Some(p)) = (
                drive_at(part_at(file, 0), file_unc),
                drive_at(literal(0), pattern_unc),
            ) && let (Some(a), Some(b)) = (part_at(file, f), literal(p))
                && a.to_lowercase() == b.to_lowercase()
            {
                let drive = a.to_owned();
                if let Some(slot) = pattern.to_mut().get_mut(p) {
                    *slot = Part::Literal(drive);
                }
                pattern_from = p;
                file_from = f;
            }
        }
        if self.options.optimization_level >= 2 {
            self.optimize_file(file);
        }
        if pattern.iter().any(|p| matches!(p, Part::GlobStar)) {
            self.match_globstar(file, &pattern, file_from, pattern_from)
        } else {
            match_parts(file, &pattern, file_from, pattern_from)
        }
    }

    fn optimize_file(&self, parts: &mut Vec<String>) {
        loop {
            let mut changed = drop_dot_parts(parts);
            let mut dd: isize = 0;
            while let Some(found) = position_after(parts, "..", dd) {
                dd = found;
                let at = usize_of(dd);
                let before = at.checked_sub(1).and_then(|i| part_at(parts, i));
                let drive =
                    self.options.platform == Platform::Win32 && before.is_some_and(is_bare_drive);
                if !matches!(before, None | Some("" | "." | ".." | "**")) && !drive {
                    changed = true;
                    parts.drain(at - 1..=at);
                    dd -= 2;
                }
            }
            if !changed {
                break;
            }
        }
        if parts.is_empty() {
            parts.push(String::new());
        }
    }

    /// A name `**` will not take.
    fn hidden(&self, name: &str) -> bool {
        name == "." || name == ".." || (!self.options.dot && name.starts_with('.'))
    }

    fn match_globstar(
        &self,
        file: &[String],
        pattern: &[Part],
        mut file_at: usize,
        pattern_at: usize,
    ) -> bool {
        let is_star = |p: &Part| matches!(p, Part::GlobStar);
        let first = pattern
            .iter()
            .skip(pattern_at)
            .position(is_star)
            .map_or(pattern_at, |i| i + pattern_at);
        let last = pattern.iter().rposition(is_star).unwrap_or(first);
        let head = pattern.get(pattern_at..first).unwrap_or_default();
        let body = pattern.get(first + 1..last).unwrap_or_default();
        let tail = pattern.get(last + 1..).unwrap_or_default();
        if !head.is_empty() {
            let end = (file_at + head.len()).min(file.len());
            let slice = file.get(file_at..end).unwrap_or_default();
            if !match_parts(slice, head, 0, 0) {
                return false;
            }
            file_at += head.len();
        }
        let mut tail_matched = 0;
        if !tail.is_empty() {
            if tail.len() + file_at > file.len() {
                return false;
            }
            let start = file.len() - tail.len();
            if match_parts(file, tail, start, 0) {
                tail_matched = tail.len();
            } else {
                // A trailing slash does not count against the tail.
                if file.last().is_none_or(|l| !l.is_empty()) || file_at + tail.len() == file.len() {
                    return false;
                }
                if start == 0 || !match_parts(file, tail, start - 1, 0) {
                    return false;
                }
                tail_matched = tail.len() + 1;
            }
        }
        if body.is_empty() {
            let mut saw_some = tail_matched > 0;
            for name in file
                .iter()
                .take(file.len().saturating_sub(tail_matched))
                .skip(file_at)
            {
                saw_some = true;
                if self.hidden(name) {
                    return false;
                }
            }
            return saw_some;
        }
        // The runs between the globstars, each with the last place it may start at.
        let segments: Vec<&[Part]> = body.split(is_star).collect();
        let file_length = isize::try_from(file.len() - tail_matched.min(file.len())).unwrap_or(0);
        let mut taken = 0;
        let mut sums = Vec::with_capacity(segments.len());
        for segment in &segments {
            sums.push(taken);
            taken += segment.len();
        }
        let sections: Vec<(&[Part], isize)> = segments
            .iter()
            .zip(sums.iter().rev())
            .map(|(segment, sum)| {
                let need = isize::try_from(sum + segment.len()).unwrap_or(isize::MAX);
                (*segment, file_length - need)
            })
            .collect();
        self.match_sections(file, &sections, file_at, 0, tail_matched > 0) == Some(true)
    }

    /// `None` is the original's `null`: no match here, and none further on either.
    fn match_sections(
        &self,
        file: &[String],
        sections: &[(&[Part], isize)],
        mut file_at: usize,
        depth: usize,
        saw_tail: bool,
    ) -> Option<bool> {
        let Some(&(body, after)) = sections.get(depth) else {
            let mut saw_tail = saw_tail;
            for name in file.iter().skip(file_at) {
                saw_tail = true;
                if self.hidden(name) {
                    return Some(false);
                }
            }
            return Some(saw_tail);
        };
        while isize::try_from(file_at).is_ok_and(|at| at <= after) {
            let end = (file_at + body.len()).min(file.len());
            let slice = file.get(..end).unwrap_or_default();
            if match_parts(slice, body, file_at, 0) && depth < MAX_GLOBSTAR_DEPTH {
                let rest =
                    self.match_sections(file, sections, file_at + body.len(), depth + 1, saw_tail);
                if rest != Some(false) {
                    return rest;
                }
            }
            if file.get(file_at).is_some_and(|name| self.hidden(name)) {
                return Some(false);
            }
            file_at += 1;
        }
        None
    }
}

/// `#matchOne`: name by part, with no `**`.
fn match_parts(file: &[String], pattern: &[Part], mut fi: usize, mut pi: usize) -> bool {
    while let (Some(name), Some(part)) = (file.get(fi), pattern.get(pi)) {
        if !part.matches(name) {
            return false;
        }
        fi += 1;
        pi += 1;
    }
    if fi >= file.len() {
        return pi == pattern.len();
    }
    // The pattern ran out: a trailing slash is still a match.
    fi + 1 == file.len() && file.get(fi).is_some_and(String::is_empty)
}
