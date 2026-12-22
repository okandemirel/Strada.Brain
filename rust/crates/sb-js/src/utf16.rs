//! `String.prototype` positions on a Rust string: every index and length is in UTF-16 code
//! units. A cut through a surrogate pair gives U+FFFD, which is what Node writes when it turns
//! the lone half into UTF-8. Where the half can reach JSON or SQLite, use [`crate::JsString`].

use std::borrow::Cow;
use std::cmp::Ordering;

/// `s.length`. Like every function here it reads `s` from the start: in a loop over one text,
/// make a [`crate::JsString`] once and use its methods, which take constant time to measure and
/// cut.
pub fn len16(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// The bounds `slice(start, end)` takes from a string of `len` units.
pub(crate) fn slice_bounds(len: usize, start: i64, end: Option<i64>) -> (usize, usize) {
    let resolve = |index: i64| {
        let len = i64::try_from(len).unwrap_or(i64::MAX);
        let at = if index < 0 {
            len.saturating_add(index).max(0)
        } else {
            index.min(len)
        };
        usize::try_from(at).unwrap_or_default()
    };
    let from = resolve(start);
    let to = end.map_or(len, resolve);
    (from, to.max(from))
}

/// The bounds `substring(start, end)` takes: clamped to the string, the lower one first.
pub(crate) fn substring_bounds(len: usize, start: i64, end: Option<i64>) -> (usize, usize) {
    let clamp = |index: i64| usize::try_from(index.max(0)).map_or(len, |i| i.min(len));
    let a = clamp(start);
    let b = end.map_or(len, clamp);
    (a.min(b), a.max(b))
}

/// The byte where unit `n` starts, and whether unit `n` is the second half of a pair; the byte
/// is then that of the next character.
#[allow(clippy::disallowed_methods)]
fn byte_at(s: &str, n: usize) -> (usize, bool) {
    let mut unit = 0;
    for (byte, c) in s.char_indices() {
        if unit >= n {
            return (byte, unit > n);
        }
        unit += c.len_utf16();
    }
    (s.len(), unit > n)
}

fn cut(s: &str, from: usize, to: usize) -> Cow<'_, str> {
    if from >= to {
        return Cow::Borrowed("");
    }
    let (lo, lead) = byte_at(s, from);
    let (mut hi, tail) = byte_at(s, to);
    if tail {
        // The pair that straddles `to` is one four-byte character before `hi`.
        hi = hi.saturating_sub('\u{10000}'.len_utf8());
    }
    let middle = s.get(lo..hi).unwrap_or_default();
    if !lead && !tail {
        return Cow::Borrowed(middle);
    }
    let mut out = String::new();
    if lead {
        out.push('\u{FFFD}');
    }
    out.push_str(middle);
    if tail {
        out.push('\u{FFFD}');
    }
    Cow::Owned(out)
}

/// `s.slice(start, end)`.
pub fn slice16(s: &str, start: i64, end: Option<i64>) -> Cow<'_, str> {
    let (from, to) = slice_bounds(len16(s), start, end);
    cut(s, from, to)
}

/// `s.substring(start, end)`.
pub fn substring16(s: &str, start: i64, end: Option<i64>) -> Cow<'_, str> {
    let (from, to) = substring_bounds(len16(s), start, end);
    cut(s, from, to)
}

/// `s.charCodeAt(i)`, `None` where it gives NaN.
pub fn char_code_at(s: &str, i: usize) -> Option<u16> {
    s.encode_utf16().nth(i)
}

pub(crate) fn find_units(hay: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    let from = from.min(hay.len());
    if needle.is_empty() {
        return Some(from);
    }
    let tail = hay.get(from..)?;
    tail.windows(needle.len())
        .position(|w| w == needle)
        .map(|i| i + from)
}

/// `lastIndexOf` over code units; `from: None` searches from the end.
pub fn last_index_of_units(hay: &[u16], needle: &[u16], from: Option<usize>) -> Option<usize> {
    let last = hay.len().checked_sub(needle.len())?;
    let from = from.map_or(last, |f| f.min(last));
    let Some((first, rest)) = needle.split_first() else {
        return Some(from);
    };
    // The first unit alone rules out most positions, without a slice compare at each.
    (0..=from)
        .rev()
        .find(|&i| hay.get(i) == Some(first) && hay.get(i + 1..i + needle.len()) == Some(rest))
}

/// `s.indexOf(needle, from)`, `None` where it gives -1. A negative `from` is 0.
pub fn index_of16(s: &str, needle: &str, from: i64) -> Option<usize> {
    let hay: Vec<u16> = s.encode_utf16().collect();
    let needle: Vec<u16> = needle.encode_utf16().collect();
    find_units(
        &hay,
        &needle,
        usize::try_from(from.max(0)).unwrap_or(usize::MAX),
    )
}

/// `s.lastIndexOf(needle, from)`, `None` where it gives -1.
pub fn last_index_of16(s: &str, needle: &str, from: Option<i64>) -> Option<usize> {
    let hay: Vec<u16> = s.encode_utf16().collect();
    let needle: Vec<u16> = needle.encode_utf16().collect();
    let from = from.map(|f| usize::try_from(f.max(0)).unwrap_or(usize::MAX));
    last_index_of_units(&hay, &needle, from)
}

/// The order of `<` and of `sort()` without a comparator: by code unit, so a supplementary
/// character sorts before U+E000..U+FFFF.
pub fn cmp16(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}
