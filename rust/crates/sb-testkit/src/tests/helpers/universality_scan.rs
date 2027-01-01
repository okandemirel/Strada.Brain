//! `tests/helpers/universality-scan.ts`: how the universality guard reads a file. The
//! projections it compares, the rolling-hash prefilter, passages of a confidential document and
//! the checkout's own product terms. All offsets are in UTF-16 units.

use std::collections::{BTreeSet, HashSet};

use sb_js::jsre::{self, RegExp};

const ROLL_BASE: u32 = 131;
/// A quoted passage is this long.
pub const SHINGLE: usize = 36;

/// The line the unit at `offset` is on, from 1.
#[must_use]
pub fn line_at(text: &[u16], offset: usize) -> usize {
    1 + text
        .iter()
        .take(offset)
        .filter(|&&c| c == u16::from(b'\n'))
        .count()
}

const WRAP_SYNTAX: &str = r#"^[ \t]*(?:(?:\/\/+|\/\*+|\*+\/?|#+|-{2,}|>+)[ \t]*)+|["'`]\s*[+,]?\s*["'`]|\\(?:\r?\n|[nrt])"#;

const BREAK: u16 = 10;

fn is_small(c: u16) -> bool {
    (97..=122).contains(&c)
}
fn is_capital(c: u16) -> bool {
    (65..=90).contains(&c)
}
fn is_digit(c: u16) -> bool {
    (48..=57).contains(&c)
}
fn is_space(c: u16) -> bool {
    c == 32 || (9..=13).contains(&c) || c == 0xa0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Alnum,
    Prose,
    Words,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Projection {
    pub codes: Vec<u16>,
    pub origin: Vec<usize>,
}

/// The text as the char codes a matcher reads, each with the offset it came from.
#[must_use]
pub fn project(text: &[u16], mode: Mode) -> Projection {
    // Blanked to as many spaces, so every offset still points into `text`.
    let read = if mode == Mode::Alnum {
        text.to_vec()
    } else {
        let mut wrap = jsre::fixed(WRAP_SYNTAX, "gm");
        jsre::replace_fn(text, &mut wrap, &mut |m, _| vec![32; m.end - m.index])
    };
    let mut word_char = jsre::fixed(r"[\p{L}\p{N}]", "u");
    let mut codes: Vec<u16> = Vec::new();
    let mut origin: Vec<usize> = Vec::new();
    for i in 0..read.len() {
        let Some(&unit) = read.get(i) else { break };
        let mut c = unit;
        let capital = is_capital(c);
        if capital {
            c += 32;
        }
        let mut gap: Option<u16> = None;
        if mode == Mode::Alnum {
            if !(is_small(c) || is_digit(c)) {
                continue;
            }
        } else if mode == Mode::Prose {
            if is_space(c) {
                gap = Some(32);
            }
        } else if !(is_small(c) || is_digit(c) || (c > 127 && word_char.test(&[unit]))) {
            gap = Some(if is_space(c) || c == 95 || c == 45 {
                32
            } else {
                BREAK
            });
        } else if capital && codes.last().is_some_and(|&p| p != 32 && p != BREAK) {
            let before = i.checked_sub(1).and_then(|j| read.get(j)).copied();
            let after = read.get(i + 1).copied();
            if before.is_some_and(|b| {
                is_small(b) || is_digit(b) || (is_capital(b) && after.is_some_and(is_small))
            }) {
                codes.push(32);
                origin.push(i);
            }
        }
        if let Some(gap) = gap {
            // A run counts from where it ends.
            if let (Some(last), Some(at)) = (codes.last_mut(), origin.last_mut())
                && (*last == 32 || *last == BREAK)
            {
                if gap == BREAK {
                    *last = BREAK;
                }
                *at = i;
                continue;
            }
            c = gap;
        }
        codes.push(c);
        origin.push(i);
    }
    Projection { codes, origin }
}

/// Rolling hashes to look for, behind a 2^24-bit filter.
pub struct RollSet {
    bits: Vec<u32>,
    set: HashSet<u32>,
}

impl Default for RollSet {
    fn default() -> Self {
        RollSet {
            bits: vec![0; 1 << 19],
            set: HashSet::new(),
        }
    }
}

impl RollSet {
    pub fn add(&mut self, h: u32) {
        self.set.insert(h);
        let b = h >> 8;
        if let Some(word) = self.bits.get_mut((b >> 5) as usize) {
            *word |= 1 << (b & 31);
        }
    }

    #[must_use]
    pub fn has(&self, h: u32) -> bool {
        let b = h >> 8;
        self.bits
            .get((b >> 5) as usize)
            .is_some_and(|w| w & (1 << (b & 31)) != 0)
            && self.set.contains(&h)
    }
}

/// Start offsets (into `codes`) of every window of `length` whose rolling hash is in `hashes`.
#[must_use]
pub fn rolling_hits(codes: &[u16], length: usize, hashes: &RollSet) -> Vec<usize> {
    let mut top = 1u32;
    for _ in 1..length {
        top = top.wrapping_mul(ROLL_BASE);
    }
    let mut hits = Vec::new();
    let mut h = 0u32;
    for (i, &code) in codes.iter().enumerate() {
        if let Some(&gone) = i.checked_sub(length).and_then(|j| codes.get(j)) {
            h = h.wrapping_sub(u32::from(gone).wrapping_mul(top));
        }
        h = h.wrapping_mul(ROLL_BASE).wrapping_add(u32::from(code));
        if i + 1 >= length && hashes.has(h) {
            hits.push(i + 1 - length);
        }
    }
    hits
}

fn roll_of(codes: &[u16]) -> u32 {
    codes.iter().fold(0u32, |h, &c| {
        h.wrapping_mul(ROLL_BASE).wrapping_add(u32::from(c))
    })
}

/// Every SHINGLE-long window of the documents' prose, and its rolling hash.
#[derive(Default)]
pub struct QuoteIndex {
    pub windows: HashSet<Vec<u16>>,
    pub rolls: RollSet,
}

#[must_use]
pub fn quote_index<S: AsRef<[u16]>>(documents: &[S]) -> QuoteIndex {
    let mut index = QuoteIndex::default();
    for document in documents {
        let codes = project(document.as_ref(), Mode::Prose).codes;
        for slice in codes.windows(SHINGLE) {
            // A lone path or identifier is shared vocabulary, not a quoted passage.
            if sb_js::trim_units(slice).split(|&c| c == 32).count() < 3 {
                continue;
            }
            index.windows.insert(slice.to_vec());
            index.rolls.add(roll_of(slice));
        }
    }
    index
}

/// The lines of `text` where a passage of an indexed document starts.
#[must_use]
pub fn quoted_lines(text: &[u16], index: &QuoteIndex) -> Vec<usize> {
    let Projection { codes, origin } = project(text, Mode::Prose);
    let mut seen = BTreeSet::new();
    let mut lines = Vec::new();
    for start in rolling_hits(&codes, SHINGLE, &index.rolls) {
        if codes
            .get(start..start + SHINGLE)
            .is_some_and(|w| index.windows.contains(w))
            && let Some(&at) = origin.get(start)
        {
            let line = line_at(text, at);
            if seen.insert(line) {
                lines.push(line);
            }
        }
    }
    lines
}

/// A product-terms.txt list, compiled.
pub struct ProductTerms {
    pub line: RegExp,
    pub words: RegExp,
}

const PLAIN_TERM: &str = r"^(?:\\b)?[\p{L}\p{N} _-]+(?:\\b)?$";
const INNER_JOINT: &str = r"(?<=[\p{L}\p{N}])[_-]+(?=[\p{L}\p{N}])";

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Errors are the `SyntaxError` of `new RegExp` on a term that is no regular expression.
pub fn compile_terms(list: &[u16]) -> Result<Option<ProductTerms>, sb_js::jsre::JsError> {
    let terms: Vec<&[u16]> = list
        .split(|&c| c == u16::from(b'\n'))
        .map(sb_js::trim_units)
        .filter(|l| !l.is_empty() && l.first() != Some(&u16::from(b'#')))
        .collect();
    if terms.is_empty() {
        return Ok(None);
    }
    let mut plain = jsre::fixed(PLAIN_TERM, "u");
    let joined = |parts: &[Vec<u16>]| {
        let grouped: Vec<Vec<u16>> = parts
            .iter()
            .map(|t| [units("(?:"), t.clone(), units(")")].concat())
            .collect();
        grouped.join(&u16::from(b'|'))
    };
    // Outside a plain term `_` and `-` may be regex syntax, and a space already followed by a
    // quantifier says how many it means.
    let apart: Vec<Vec<u16>> = terms
        .iter()
        .map(|t| {
            let source = if plain.test(t) {
                "[ _-]+"
            } else {
                " +(?![?*+{])"
            };
            let mut re = jsre::fixed(source, "g");
            jsre::replace(t, &mut re, &units(" ?"))
        })
        .collect();
    let written: Vec<Vec<u16>> = terms.iter().map(|t| t.to_vec()).collect();
    Ok(Some(ProductTerms {
        line: RegExp::new(&joined(&written), "i")?,
        words: RegExp::new(&joined(&apart), "gi")?,
    }))
}

/// The lines of `text` that name a term.
#[must_use]
pub fn term_lines(text: &[u16], terms: &ProductTerms) -> Vec<usize> {
    let mut lines = BTreeSet::new();
    let mut joint = jsre::fixed(INNER_JOINT, "gu");
    let mut line_re = terms.line.clone();
    for (i, line) in text.split(|&c| c == u16::from(b'\n')).enumerate() {
        if line_re.test(line) || line_re.test(&jsre::replace(line, &mut joint, &[])) {
            lines.insert(i + 1);
        }
    }
    let Projection { codes, origin } = project(text, Mode::Words);
    let mut words = terms.words.clone();
    words.last_index = 0;
    while let Some(found) = words.exec(&codes) {
        // An empty match after the last code has no origin: `lineAt(text, undefined)` is 1.
        lines.insert(origin.get(found.index).map_or(1, |&at| line_at(text, at)));
        if found.index == found.end {
            words.last_index = found.end + 1;
        }
    }
    lines.into_iter().collect()
}
