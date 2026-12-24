//! Module constants that are regular expressions, and the calls on UTF-16 text made with them.

use std::cell::RefCell;
use std::thread::LocalKey;

use sb_js::{JsString, Regex, jsre};

/// `const NAME = /source/flags;`, one per thread.
macro_rules! js_regex {
    ($name:ident, $source:expr, $flags:expr) => {
        thread_local! {
            static $name: std::cell::RefCell<sb_js::Regex> = std::cell::RefCell::new(
                sb_js::Regex::new($source, $flags).expect("a constant pattern of the original"),
            );
        }
    };
}

pub(crate) type Constant = LocalKey<RefCell<Regex>>;

/// `re.test(text)`.
pub(crate) fn test(re: &'static Constant, text: &[u16]) -> bool {
    re.with_borrow_mut(|re| {
        re.set_last_index(0);
        re.engine().test(text)
    })
}

/// `text.replace(re, replacement)`.
pub(crate) fn replace(re: &'static Constant, text: &[u16], replacement: &str) -> Vec<u16> {
    let replacement: Vec<u16> = replacement.encode_utf16().collect();
    re.with_borrow_mut(|re| jsre::replace(text, re.engine(), &replacement))
}

/// `text.split(re)` for a pattern with no groups.
pub(crate) fn split(re: &'static Constant, text: &[u16]) -> Vec<Vec<u16>> {
    re.with_borrow_mut(|re| {
        jsre::split(text, re.engine(), None)
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect()
    })
}

pub(crate) fn js(units: Vec<u16>) -> JsString {
    JsString::from_units(units)
}
