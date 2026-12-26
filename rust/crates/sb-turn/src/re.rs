//! The fixed expressions of this crate, run on Rust text.

use sb_js::JsError;
use sb_js::jsre::RegExp;

pub(crate) fn compile(source: &str, flags: &str) -> RegExp {
    match RegExp::from_str(source, flags) {
        Ok(re) => re,
        Err(e) => panic!(
            "a fixed expression does not compile: {source}: {}",
            e.message
        ),
    }
}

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

/// `text.replace(re, replacement)` of a global expression; the text itself where the match
/// gives up.
#[allow(dead_code)]
pub(crate) fn replace_all(re: &RegExp, text: &str, replacement: &str) -> String {
    let mut re = re.clone();
    sb_js::jsre::replace_all(&units(text), &mut re, &units(replacement)).map_or_else(
        |_| text.to_owned(),
        |replaced| String::from_utf16_lossy(&replaced),
    )
}
