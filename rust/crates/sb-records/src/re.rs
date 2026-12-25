//! JavaScript patterns kept as statics, matched on UTF-16 units.

use std::cell::RefCell;
use std::thread::LocalKey;

use sb_js::JsError;
use sb_js::jsre::Match;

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
pub(crate) struct Pattern(pub(crate) &'static LocalKey<RefCell<sb_js::Regex>>);

impl Pattern {
    pub(crate) fn test(self, input: &[u16]) -> Result<bool, JsError> {
        Ok(self.exec(input)?.is_some())
    }

    /// The first match, wherever `lastIndex` was left.
    pub(crate) fn exec(self, input: &[u16]) -> Result<Option<Match>, JsError> {
        self.0.with_borrow_mut(|r| {
            r.set_last_index(0);
            r.engine().try_exec(input)
        })
    }

    /// `input.match(re)` of a global pattern: the text of every match.
    pub(crate) fn all(self, input: &[u16]) -> Result<Vec<Vec<u16>>, JsError> {
        self.0.with_borrow(|r| {
            let mut engine = r.clone();
            let found = sb_js::jsre::match_all(input, engine.engine())?;
            Ok(found.iter().map(|m| m.as_slice(input).to_vec()).collect())
        })
    }

    pub(crate) fn replace(self, input: &str, replacement: &str) -> Result<String, JsError> {
        self.0.with_borrow_mut(|r| {
            r.set_last_index(0);
            r.replace(input, replacement)
        })
    }
}
