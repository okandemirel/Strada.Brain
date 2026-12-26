//! A JavaScript string as it is: UTF-16 code units, lone surrogates included.

use std::fmt;

use crate::utf16::{find_units, last_index_of_units, slice_bounds, substring_bounds};

/// Ordered by code unit, as `sort()` without a comparator orders strings.
#[derive(Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JsString(Vec<u16>);

impl JsString {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_units(units: Vec<u16>) -> Self {
        Self(units)
    }

    pub fn units(&self) -> &[u16] {
        &self.0
    }

    pub fn into_units(self) -> Vec<u16> {
        self.0
    }

    /// `.length`.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn slice(&self, start: i64, end: Option<i64>) -> Self {
        let (from, to) = slice_bounds(self.0.len(), start, end);
        Self(self.0.get(from..to).unwrap_or_default().to_vec())
    }

    pub fn substring(&self, start: i64, end: Option<i64>) -> Self {
        let (from, to) = substring_bounds(self.0.len(), start, end);
        Self(self.0.get(from..to).unwrap_or_default().to_vec())
    }

    pub fn index_of(&self, needle: &Self, from: usize) -> Option<usize> {
        find_units(&self.0, &needle.0, from)
    }

    pub fn last_index_of(&self, needle: &Self, from: Option<usize>) -> Option<usize> {
        last_index_of_units(&self.0, &needle.0, from)
    }

    pub fn push_str(&mut self, s: &str) {
        self.0.extend(s.encode_utf16());
    }

    pub fn push(&mut self, s: &Self) {
        self.0.extend_from_slice(&s.0);
    }

    /// The text if it has no lone surrogate.
    pub fn to_utf8(&self) -> Option<String> {
        String::from_utf16(&self.0).ok()
    }

    /// The text as Node writes it to a file or a socket: a lone surrogate is U+FFFD.
    pub fn to_string_lossy(&self) -> String {
        String::from_utf16_lossy(&self.0)
    }
}

/// The parts one after another.
#[must_use]
pub fn js_concat(parts: &[&JsString]) -> JsString {
    let mut out = JsString::new();
    for part in parts {
        out.push(part);
    }
    out
}

/// `parts.join(separator)`.
#[must_use]
pub fn js_join(parts: &[JsString], separator: &str) -> JsString {
    let mut out = JsString::new();
    for (at, part) in parts.iter().enumerate() {
        if at > 0 {
            out.push_str(separator);
        }
        out.push(part);
    }
    out
}

impl From<&str> for JsString {
    fn from(s: &str) -> Self {
        Self(s.encode_utf16().collect())
    }
}

impl From<&JsString> for JsString {
    fn from(s: &JsString) -> Self {
        s.clone()
    }
}

impl From<String> for JsString {
    fn from(s: String) -> Self {
        Self::from(s.as_str())
    }
}

impl PartialEq<str> for JsString {
    fn eq(&self, other: &str) -> bool {
        self.0.iter().copied().eq(other.encode_utf16())
    }
}

impl PartialEq<&str> for JsString {
    fn eq(&self, other: &&str) -> bool {
        *self == **other
    }
}

impl fmt::Display for JsString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_string_lossy())
    }
}

impl fmt::Debug for JsString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.to_string_lossy(), f)
    }
}
