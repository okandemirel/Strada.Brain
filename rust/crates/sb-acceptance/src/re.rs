//! JavaScript patterns kept as statics, and the calls the port makes on them.
// Each writer of the unit uses part of this; unused calls are removed once all are in.
#![allow(dead_code, unused_macros)]

use std::cell::RefCell;
use std::thread::LocalKey;

use sb_js::{Captures, JsError, Regex};

/// A `/pattern/flags` literal. Each use of the macro is a pattern of its own.
macro_rules! re {
    ($src:expr, $flags:expr) => {{
        thread_local! {
            static PATTERN: std::cell::RefCell<sb_js::Regex> = std::cell::RefCell::new(
                sb_js::Regex::new($src, $flags).expect("a literal pattern"),
            );
        }
        $crate::re::Pattern(&PATTERN)
    }};
}

/// One literal pattern. A `RangeError` is V8's backtracking stack running out.
#[derive(Clone, Copy)]
pub(crate) struct Pattern(pub(crate) &'static LocalKey<RefCell<Regex>>);

impl Pattern {
    pub(crate) fn test(self, input: &str) -> Result<bool, JsError> {
        self.0.with_borrow_mut(|r| {
            r.set_last_index(0);
            r.test(input)
        })
    }

    pub(crate) fn exec(self, input: &str) -> Result<Option<Captures>, JsError> {
        self.0.with_borrow_mut(|r| {
            r.set_last_index(0);
            r.exec(input)
        })
    }

    /// The first group of the first match.
    pub(crate) fn group(self, input: &str) -> Result<Option<String>, JsError> {
        Ok(self.exec(input)?.and_then(|m| group(&m, 1)))
    }

    /// `[...input.matchAll(re)]`, and `input.match(re)` of a global pattern.
    pub(crate) fn all(self, input: &str) -> Result<Vec<Captures>, JsError> {
        self.0.with_borrow(|r| r.match_all(input))
    }

    pub(crate) fn split(self, input: &str) -> Result<Vec<String>, JsError> {
        let parts = self.0.with_borrow(|r| r.split(input))?;
        Ok(parts.into_iter().flatten().collect())
    }

    pub(crate) fn replace(self, input: &str, replacement: &str) -> Result<String, JsError> {
        self.0.with_borrow_mut(|r| {
            r.set_last_index(0);
            r.replace(input, replacement)
        })
    }
}

/// The text of group `i`, where it took part.
pub(crate) fn group(m: &Captures, i: usize) -> Option<String> {
    m.groups.get(i).cloned().flatten()
}
