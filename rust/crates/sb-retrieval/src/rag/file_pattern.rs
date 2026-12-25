//! `rag/file-pattern.ts`: a glob over the path relative to a root, matched without backtracking,
//! and the limits a pattern is held to before glob compiles it. Patterns are read in UTF-16
//! units.

use std::cell::RefCell;
use std::collections::HashMap;

use sb_js::glob::{Minimatch, Options, Part, Platform, brace_expand};
use sb_js::{JsError, path};

/// Longest file pattern accepted.
pub const MAX_FILE_PATTERN_LENGTH: usize = 256;
/// Most patterns `{a,b}` alternatives may expand into.
const MAX_BRACE_ALTERNATIVES: usize = 64;
/// Most units the expanded patterns may hold together.
const MAX_EXPANDED_LENGTH: usize = 4 * MAX_FILE_PATTERN_LENGTH;
/// Most `*` runs one path segment may hold when glob matches it.
const MAX_GLOB_STARS_PER_SEGMENT: usize = 3;
/// What the segments holding several `*` runs may cost together.
const MAX_GLOB_MULTI_STAR_COST: u64 = 8;

/// What the functions of this module throw.
#[derive(Debug, thiserror::Error)]
pub enum FilePatternError {
    /// A refusal, in the words of the original.
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Js(#[from] JsError),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FilterOptions {
    pub nocase: Option<bool>,
}

fn cwd() -> String {
    std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The file pattern as a predicate over an indexed path.
pub struct FilePatternFilter {
    matcher: Matcher,
    roots: Vec<String>,
    /// A scoped search asks about every chunk; a file holds many.
    verdicts: RefCell<HashMap<String, bool>>,
}

/// A path is in scope when it lies under one of `roots` and its path relative to that root
/// matches.
pub fn create_file_pattern_filter(
    pattern: &[u16],
    roots: &[&str],
    options: FilterOptions,
) -> Result<FilePatternFilter, FilePatternError> {
    let nocase = options.nocase.unwrap_or_else(case_insensitive_platform);
    let matcher = compile_file_pattern(pattern, nocase, "file_pattern")?;
    let mut resolved: Vec<String> = Vec::new();
    for root in roots {
        let root = resolve(&[root]);
        if !resolved.contains(&root) {
            resolved.push(root);
        }
    }
    Ok(FilePatternFilter {
        matcher,
        roots: resolved,
        verdicts: RefCell::default(),
    })
}

#[cfg(not(windows))]
fn resolve(parts: &[&str]) -> String {
    path::resolve(parts, cwd)
}

#[cfg(windows)]
fn resolve(parts: &[&str]) -> String {
    path::win32::resolve(parts, cwd)
}

/// `relative` in the form the pattern is written in, or nothing outside `root`.
fn inside(root: &str, file_path: &str) -> Option<String> {
    let target = resolve(&[root, file_path]);
    #[cfg(not(windows))]
    let (rel, absolute, up, sep) = {
        let rel = path::relative(root, &target, cwd);
        let absolute = path::is_absolute(&rel);
        (rel, absolute, "../", '/')
    };
    #[cfg(windows)]
    let (rel, absolute, up, sep) = {
        let rel = path::win32::relative(root, &target, cwd);
        let absolute = path::win32::is_absolute(&rel);
        (rel, absolute, "..\\", '\\')
    };
    if rel.is_empty() || rel == ".." || rel.starts_with(up) || absolute {
        return None;
    }
    Some(rel.replace(sep, "/"))
}

impl FilePatternFilter {
    pub fn matches(&self, file_path: &str) -> bool {
        if let Some(&verdict) = self.verdicts.borrow().get(file_path) {
            return verdict;
        }
        let verdict = self
            .roots
            .iter()
            .any(|root| inside(root, file_path).is_some_and(|rel| self.matcher.matches(&rel)));
        self.verdicts
            .borrow_mut()
            .insert(file_path.to_owned(), verdict);
        verdict
    }
}

/// Why `pattern` cannot be matched, or nothing when it can; `label` names it in the answer.
pub fn file_pattern_problem(pattern: &[u16], label: Option<&str>) -> Option<String> {
    compile_file_pattern(pattern, false, label.unwrap_or("file_pattern"))
        .err()
        .map(|error| match error {
            FilePatternError::Refused(message) => message,
            FilePatternError::Js(error) => error.message,
        })
}

/// Why `pattern` cannot be handed to glob, or nothing when it can. Every limit is checked on the
/// alternatives glob compiles. The answer is text: a lone surrogate in it is replaced.
pub fn glob_pattern_problem(
    pattern: &[u16],
    label: Option<&str>,
) -> Result<Option<String>, FilePatternError> {
    let label = label.unwrap_or("file_pattern");
    if let Some(problem) = file_pattern_problem(pattern, Some(label)) {
        return Ok(Some(problem));
    }
    let pattern = String::from_utf16_lossy(pattern);
    let alternatives = brace_expand(&pattern, Some(MAX_BRACE_ALTERNATIVES + 1));
    if alternatives.len() > MAX_BRACE_ALTERNATIVES {
        return Ok(Some(too_many_alternatives(label)));
    }
    if alternatives.iter().map(|a| sb_js::len16(a)).sum::<usize>() > MAX_EXPANDED_LENGTH {
        return Ok(Some(expands_too_long(label)));
    }
    for alternative in &alternatives {
        if escapes_glob_root(alternative) || glob_reads_outside(alternative)? {
            return Ok(Some(format!(
                "{label} must not contain '..' or absolute paths, also once glob expands its {{a,b}} alternatives and escapes"
            )));
        }
    }
    if alternatives
        .iter()
        .any(|a| has_extglob(&a.encode_utf16().collect::<Vec<_>>()))
    {
        return Ok(Some(extglob_refused(label)));
    }
    let mut cost: u64 = 0;
    for alternative in &alternatives {
        for part in alternative.split('/') {
            let units: Vec<u16> = part.encode_utf16().collect();
            let Segment::Name { tokens, .. } = parse_segment(&units, false) else {
                continue;
            };
            let stars = tokens.iter().filter(|t| matches!(t, Token::Star)).count();
            if stars > MAX_GLOB_STARS_PER_SEGMENT {
                return Ok(Some(format!(
                    "{label} segment '{part}' holds {stars} '*' wildcards; one path segment may hold at most {MAX_GLOB_STARS_PER_SEGMENT}, because glob tries every way of splitting each file name between them. Use fewer '*' and narrow the results afterwards."
                )));
            }
            if stars >= 2 {
                cost += 8_u64.pow(stars as u32 - 2);
            }
        }
    }
    if cost > MAX_GLOB_MULTI_STAR_COST {
        return Ok(Some(format!(
            "{label} puts several '*' wildcards into too many path segments, counting every {{a,b}} alternative: a segment with two counts 1 and one with three counts 8, at most {MAX_GLOB_MULTI_STAR_COST} in all, because glob tries every way of splitting each file name between them. Use fewer alternatives or fewer '*'."
        )));
    }
    Ok(None)
}

/// Does `pattern` spell a way out of the directory it is matched under?
pub fn escapes_glob_root(pattern: &str) -> bool {
    pattern.contains("..") || pattern.starts_with('/') || starts_with_drive(pattern)
}

fn starts_with_drive(text: &str) -> bool {
    matches!(text.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())
}

/// Does glob, having parsed one expanded alternative, walk out of where it starts?
fn glob_reads_outside(alternative: &str) -> Result<bool, JsError> {
    let parsed = Minimatch::new(
        alternative,
        Options {
            nobrace: true,
            nocase: false,
            dot: false,
            nocase_magic_only: false,
            optimization_level: 0,
            platform: Platform::current(),
        },
    )?;
    Ok(parsed.set().iter().any(|parts| {
        let first = parts.first();
        if matches!(first, Some(Part::Literal(text)) if text.is_empty()) && parts.len() > 1 {
            return true;
        }
        if matches!(first, Some(Part::Literal(text)) if starts_with_drive(text.as_str())) {
            return true;
        }
        parts
            .iter()
            .any(|part| matches!(part, Part::Literal(text) if text.contains("..")))
    }))
}

fn too_many_alternatives(label: &str) -> String {
    format!("{label} expands to more than {MAX_BRACE_ALTERNATIVES} {{a,b}} alternatives")
}

fn expands_too_long(label: &str) -> String {
    format!("{label}'s {{a,b}} alternatives expand past {MAX_EXPANDED_LENGTH} characters")
}

fn extglob_refused(label: &str) -> String {
    format!(
        "{label} uses extglob syntax such as +(a|b) or @(a|b), which is not supported; list alternatives as {{a,b}}"
    )
}

/// glob matches without case on these platforms.
fn case_insensitive_platform() -> bool {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(insensitive) = PLATFORM_CASE.get() {
        return insensitive;
    }
    cfg!(any(target_os = "macos", windows))
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static PLATFORM_CASE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Stands in for a platform whose glob matches without case, or with it, on this thread.
#[cfg(any(test, feature = "test-hooks"))]
pub fn pretend_case_insensitive_platform(insensitive: Option<bool>) {
    PLATFORM_CASE.set(insensitive);
}

#[derive(Clone, Debug)]
enum Token {
    Literal(Vec<u16>),
    AnyChar,
    Class {
        negated: bool,
        items: Vec<(Vec<u16>, Vec<u16>)>,
    },
    Star,
}

#[derive(Clone, Debug)]
enum Segment {
    Globstar,
    Name { tokens: Vec<Token>, dot: bool },
}

struct Matcher {
    compiled: Vec<Vec<Segment>>,
    nocase: bool,
}

impl Matcher {
    fn matches(&self, rel_path: &str) -> bool {
        let names: Vec<&str> = rel_path.split('/').collect();
        self.compiled
            .iter()
            .any(|segments| match_segments(segments, &names, self.nocase))
    }
}

const fn u(c: u8) -> u16 {
    c as u16
}

fn compile_file_pattern(
    pattern: &[u16],
    nocase: bool,
    label: &str,
) -> Result<Matcher, FilePatternError> {
    if pattern.len() > MAX_FILE_PATTERN_LENGTH {
        return Err(FilePatternError::Refused(format!(
            "{label} is too long ({} characters, max {MAX_FILE_PATTERN_LENGTH})",
            pattern.len()
        )));
    }
    if has_extglob(pattern) {
        return Err(FilePatternError::Refused(extglob_refused(label)));
    }
    let kept = pattern
        .iter()
        .rposition(|&c| c != u(b'/'))
        .map_or(0, |last| last + 1);
    let directory = match pattern.get(..kept) {
        Some(trimmed) if !trimmed.is_empty() => trimmed,
        _ => pattern,
    };
    let alternatives = expand_braces(directory, label)?;
    // `{+,@}(a|b)` spells no extglob until its braces are expanded.
    if alternatives.iter().any(|a| has_extglob(a)) {
        return Err(FilePatternError::Refused(extglob_refused(label)));
    }
    let compiled = alternatives
        .iter()
        .map(|alternative| {
            let mut rest = alternative.as_slice();
            while let [a, b, tail @ ..] = rest
                && *a == u(b'.')
                && *b == u(b'/')
            {
                rest = tail;
            }
            rest
        })
        // An absolute alternative never names a project-relative path.
        .filter(|alternative| alternative.first() != Some(&u(b'/')))
        .map(|alternative| {
            let mut segments: Vec<Segment> = alternative
                .split(|&c| c == u(b'/'))
                .filter(|part| !part.is_empty())
                .map(|part| parse_segment(part, nocase))
                .collect();
            // A pattern naming a directory also takes the files under it. Only the one object
            // the original appends is left out, and a parsed globstar is that object.
            if !matches!(segments.last(), Some(Segment::Globstar)) {
                segments.push(Segment::Globstar);
            }
            segments
        })
        .collect();
    Ok(Matcher { compiled, nocase })
}

fn has_extglob(pattern: &[u16]) -> bool {
    let mut i = 0;
    while i + 1 < pattern.len() {
        let c = pattern.get(i).copied();
        if c == Some(u(b'\\')) {
            i += 2;
            continue;
        }
        if c.is_some_and(|c| b"@!+*?".iter().any(|&m| u(m) == c))
            && pattern.get(i + 1) == Some(&u(b'('))
        {
            return true;
        }
        i += 1;
    }
    false
}

struct BraceGroup {
    open: usize,
    close: usize,
    alternatives: Vec<Vec<u16>>,
}

struct Expansion<'a> {
    out: Vec<Vec<u16>>,
    length: usize,
    label: &'a str,
}

impl Expansion<'_> {
    fn expand(&mut self, p: &[u16]) -> Result<(), FilePatternError> {
        let Some(group) = find_brace_group(p) else {
            self.length += p.len();
            self.out.push(p.to_vec());
            if self.out.len() > MAX_BRACE_ALTERNATIVES {
                return Err(FilePatternError::Refused(too_many_alternatives(self.label)));
            }
            if self.length > MAX_EXPANDED_LENGTH {
                return Err(FilePatternError::Refused(expands_too_long(self.label)));
            }
            return Ok(());
        };
        let prefix = p.get(..group.open).unwrap_or_default();
        let suffix = p.get(group.close + 1..).unwrap_or_default();
        for alternative in &group.alternatives {
            self.expand(&[prefix, alternative, suffix].concat())?;
        }
        Ok(())
    }
}

/// `{a,b}` alternatives, nested ones included, expanded into whole patterns.
fn expand_braces(pattern: &[u16], label: &str) -> Result<Vec<Vec<u16>>, FilePatternError> {
    let mut expansion = Expansion {
        out: Vec::new(),
        length: 0,
        label,
    };
    expansion.expand(pattern)?;
    Ok(expansion.out)
}

/// The first brace pair with a comma of its own.
fn find_brace_group(p: &[u16]) -> Option<BraceGroup> {
    let mut open = 0;
    while open < p.len() {
        let c = p.get(open).copied();
        if c == Some(u(b'\\')) {
            open += 2;
            continue;
        }
        if c != Some(u(b'{')) {
            open += 1;
            continue;
        }
        let mut depth = 0_i64;
        let mut commas: Vec<usize> = Vec::new();
        let mut i = open;
        while i < p.len() {
            let c = p.get(i).copied();
            if c == Some(u(b'\\')) {
                i += 1;
            } else if c == Some(u(b'{')) {
                depth += 1;
            } else if c == Some(u(b'}')) {
                depth -= 1;
                if depth == 0 {
                    // `{a}` is literal; a group may still open after it.
                    if commas.is_empty() {
                        break;
                    }
                    let mut bounds = vec![open];
                    bounds.extend(&commas);
                    bounds.push(i);
                    let alternatives = bounds
                        .windows(2)
                        .filter_map(|w| match w {
                            [from, to] => p.get(from + 1..*to).map(<[u16]>::to_vec),
                            _ => None,
                        })
                        .collect();
                    return Some(BraceGroup {
                        open,
                        close: i,
                        alternatives,
                    });
                }
            } else if c == Some(u(b',')) && depth == 1 {
                commas.push(i);
            }
            i += 1;
        }
        open += 1;
    }
    None
}

fn parse_segment(part: &[u16], nocase: bool) -> Segment {
    if part.len() >= 2 && part.iter().all(|&c| c == u(b'*')) {
        return Segment::Globstar;
    }
    let mut tokens = Vec::new();
    let mut i = 0;
    while let Some(&c) = part.get(i) {
        if c == u(b'\\') && i + 1 < part.len() {
            i += 1;
            tokens.extend(part.get(i).map(|&c| literal(c, nocase)));
        } else if c == u(b'*') {
            while part.get(i + 1) == Some(&u(b'*')) {
                i += 1;
            }
            tokens.push(Token::Star);
        } else if c == u(b'?') {
            tokens.push(Token::AnyChar);
        } else if c == u(b'[') {
            match parse_class(part, i, nocase) {
                Some((token, end)) => {
                    tokens.push(token);
                    i = end;
                }
                None => tokens.push(literal(c, nocase)),
            }
        } else {
            tokens.push(literal(c, nocase));
        }
        i += 1;
    }
    let dot = matches!(tokens.first(), Some(Token::Literal(c)) if c.as_slice() == [u(b'.')]);
    Segment::Name { tokens, dot }
}

/// `toLowerCase` of a one-unit string.
fn lower(c: u16) -> Vec<u16> {
    match char::from_u32(u32::from(c)) {
        Some(c) => sb_js::to_lower_case(c.encode_utf8(&mut [0; 4]))
            .encode_utf16()
            .collect(),
        None => vec![c],
    }
}

fn cased(c: u16, nocase: bool) -> Vec<u16> {
    if nocase { lower(c) } else { vec![c] }
}

fn literal(c: u16, nocase: bool) -> Token {
    Token::Literal(cased(c, nocase))
}

/// The class opening at `start` and where it closes, or nothing when it never does.
fn parse_class(part: &[u16], start: usize, nocase: bool) -> Option<(Token, usize)> {
    let mut i = start + 1;
    let negated = matches!(part.get(i), Some(&c) if c == u(b'!') || c == u(b'^'));
    if negated {
        i += 1;
    }
    let mut items = Vec::new();
    let mut first = true;
    while let Some(&unit) = part.get(i) {
        let mut c = unit;
        if c == u(b']') && !first {
            return Some((Token::Class { negated, items }, i));
        }
        first = false;
        if c == u(b'\\')
            && let Some(&escaped) = part.get(i + 1)
        {
            i += 1;
            c = escaped;
        }
        let mut to = c;
        if part.get(i + 1) == Some(&u(b'-'))
            && let Some(&end) = part.get(i + 2)
            && end != u(b']')
        {
            let escaped = end == u(b'\\');
            to = match part.get(i + 3) {
                Some(&next) if escaped => next,
                _ => end,
            };
            i += if escaped { 3 } else { 2 };
        }
        items.push((cased(c, nocase), cased(to, nocase)));
        i += 1;
    }
    None
}

/// `reach[j]`: the segments so far consume `names[..j]`.
fn match_segments(segments: &[Segment], names: &[&str], nocase: bool) -> bool {
    let n = names.len();
    let mut reach = vec![false; n + 1];
    if let Some(first) = reach.first_mut() {
        *first = true;
    }
    for segment in segments {
        let mut next = vec![false; n + 1];
        let mut any = false;
        match segment {
            Segment::Globstar => {
                // Any run of names, none of them hidden.
                let mut running = false;
                for (j, (&reached, slot)) in reach.iter().zip(next.iter_mut()).enumerate() {
                    running |= reached;
                    if running {
                        *slot = true;
                        any = true;
                    }
                    if names.get(j).is_some_and(|name| name.starts_with('.')) {
                        running = false;
                    }
                }
            }
            Segment::Name { tokens, dot } => {
                for ((&reached, name), slot) in reach.iter().zip(names).zip(next.iter_mut().skip(1))
                {
                    if reached && match_name(tokens, *dot, name, nocase) {
                        *slot = true;
                        any = true;
                    }
                }
            }
        }
        if !any {
            return false;
        }
        reach = next;
    }
    reach.last() == Some(&true)
}

/// A set of positions within one name: O(tokens x name length).
fn match_name(tokens: &[Token], dot: bool, name: &str, nocase: bool) -> bool {
    if name.starts_with('.') && !dot {
        return false;
    }
    let text: Vec<u16> = if nocase {
        sb_js::to_lower_case(name).encode_utf16().collect()
    } else {
        name.encode_utf16().collect()
    };
    let n = text.len();
    let mut reach = vec![false; n + 1];
    if let Some(first) = reach.first_mut() {
        *first = true;
    }
    for token in tokens {
        let mut next = vec![false; n + 1];
        let mut any = false;
        if matches!(token, Token::Star) {
            let mut running = false;
            for (&reached, slot) in reach.iter().zip(next.iter_mut()) {
                running |= reached;
                if running {
                    *slot = true;
                    any = true;
                }
            }
        } else {
            for ((&reached, &c), slot) in reach.iter().zip(&text).zip(next.iter_mut().skip(1)) {
                if reached && match_char(token, c) {
                    *slot = true;
                    any = true;
                }
            }
        }
        if !any {
            return false;
        }
        reach = next;
    }
    reach.last() == Some(&true)
}

fn match_char(token: &Token, c: u16) -> bool {
    match token {
        Token::Literal(literal) => literal.as_slice() == [c],
        Token::AnyChar => true,
        Token::Class { negated, items } => {
            let one = [c];
            let in_class = items.iter().any(|(from, to)| {
                one.as_slice() >= from.as_slice() && one.as_slice() <= to.as_slice()
            });
            in_class != *negated
        }
        Token::Star => false,
    }
}
