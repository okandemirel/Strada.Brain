//! The fixed expressions of this crate, run on Rust text.

use sb_js::JsError;
use sb_js::jsre::RegExp;
pub(crate) use sb_js::jsre::fixed as compile;

pub(crate) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `re.test(text)`, from the start of the text.
pub(crate) fn test(re: &RegExp, text: &str) -> Result<bool, JsError> {
    re.clone().try_test(&units(text))
}

/// A `static` expression, compiled on first use.
macro_rules! fixed {
    ($name:ident, $source:expr, $flags:expr) => {
        static $name: std::sync::LazyLock<sb_js::jsre::RegExp> =
            std::sync::LazyLock::new(|| $crate::re::compile($source, $flags));
    };
}
pub(crate) use fixed;
