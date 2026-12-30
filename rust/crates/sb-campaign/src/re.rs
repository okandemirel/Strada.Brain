//! JavaScript patterns kept as constants, and the calls the port makes on them, on UTF-16 text.

use std::cell::RefCell;
use std::thread::LocalKey;

use sb_js::jsre::{self, Match};
use sb_js::{JsError, Regex};

/// `const NAME = /source/flags;`, one per thread.
macro_rules! js_regex {
    ($name:ident, $source:expr, $flags:expr) => {
        thread_local! {
            pub(crate) static $name: std::cell::RefCell<sb_js::Regex> = std::cell::RefCell::new(
                sb_js::Regex::new($source, $flags).expect("a constant pattern of the original"),
            );
        }
    };
}
pub(crate) use js_regex;

pub(crate) type Key = LocalKey<RefCell<Regex>>;

pub(crate) trait Rx {
    fn test(&'static self, input: &[u16]) -> Result<bool, JsError>;
    fn exec(&'static self, input: &[u16]) -> Result<Option<Match>, JsError>;
    /// `[...input.matchAll(re)]`, and `input.match(re)` of a global pattern.
    fn all(&'static self, input: &[u16]) -> Result<Vec<Match>, JsError>;
    fn sub(&'static self, input: &[u16], with: &str) -> Result<Vec<u16>, JsError>;
    fn sub_fn(
        &'static self,
        input: &[u16],
        with: &mut dyn FnMut(&Match, &[u16]) -> Vec<u16>,
    ) -> Result<Vec<u16>, JsError>;
    fn split(&'static self, input: &[u16]) -> Result<Vec<Vec<u16>>, JsError>;
}

fn with<T>(
    key: &'static Key,
    call: impl FnOnce(&mut Regex) -> Result<T, sb_js::jsre::JsError>,
) -> Result<T, JsError> {
    key.with_borrow_mut(|re| {
        re.set_last_index(0);
        call(re).map_err(JsError::from)
    })
}

impl Rx for Key {
    fn test(&'static self, input: &[u16]) -> Result<bool, JsError> {
        with(self, |re| re.engine().try_test(input))
    }

    fn exec(&'static self, input: &[u16]) -> Result<Option<Match>, JsError> {
        with(self, |re| re.engine().try_exec(input))
    }

    fn all(&'static self, input: &[u16]) -> Result<Vec<Match>, JsError> {
        with(self, |re| jsre::match_all(input, re.engine()))
    }

    fn sub(&'static self, input: &[u16], with_text: &str) -> Result<Vec<u16>, JsError> {
        let replacement: Vec<u16> = with_text.encode_utf16().collect();
        with(self, |re| {
            jsre::try_replace(input, re.engine(), &replacement)
        })
    }

    fn sub_fn(
        &'static self,
        input: &[u16],
        with_fn: &mut dyn FnMut(&Match, &[u16]) -> Vec<u16>,
    ) -> Result<Vec<u16>, JsError> {
        with(self, |re| jsre::try_replace_fn(input, re.engine(), with_fn))
    }

    fn split(&'static self, input: &[u16]) -> Result<Vec<Vec<u16>>, JsError> {
        with(self, |re| {
            let parts = jsre::try_split(input, re.engine(), None)?;
            Ok(parts.into_iter().map(Option::unwrap_or_default).collect())
        })
    }
}
