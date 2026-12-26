//! The serialized files of Unity, as far as the scene tools read and write them.

pub mod document;
pub mod sprite_meta;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::jsre::RegExp;

use super::tool_input::thrown;

/// An error whose message quotes a caller's text, which may hold half a surrogate pair.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{}", .0.to_string_lossy())]
pub struct Said(pub JsString);

impl From<AppError> for Said {
    fn from(error: AppError) -> Self {
        Said(error.message.as_str().into())
    }
}

/// The strings one after another.
pub(crate) fn said(parts: &[&[u16]]) -> Said {
    Said(JsString::from_units(parts.concat()))
}

/// A literal, as units.
pub(crate) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// A `RegExp` literal of the original.
fn re(source: &str, flags: &str) -> Result<RegExp, AppError> {
    RegExp::from_str(source, flags).map_err(thrown)
}

/// `regex.test(text)`.
pub(crate) fn test(source: &str, flags: &str, text: &[u16]) -> Result<bool, AppError> {
    re(source, flags)?.try_test(text).map_err(thrown)
}

/// Group `i` of `regex.exec(text)`.
pub(crate) fn group(
    source: &str,
    flags: &str,
    text: &[u16],
    i: usize,
) -> Result<Option<Vec<u16>>, AppError> {
    Ok(re(source, flags)?
        .try_exec(text)
        .map_err(thrown)?
        .and_then(|found| found.group(text, i).map(<[u16]>::to_vec)))
}

/// `text.replace(regex, replacement)` for a regex without `g`.
pub(crate) fn replace(
    source: &str,
    flags: &str,
    text: &[u16],
    replacement: &str,
) -> Result<Vec<u16>, AppError> {
    let replacement: Vec<u16> = replacement.encode_utf16().collect();
    Ok(sb_js::jsre::replace(
        text,
        &mut re(source, flags)?,
        &replacement,
    ))
}
