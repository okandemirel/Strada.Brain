//! The part of C# that `ModuleSourceTemplates.cs` is written in: the lexing, syntax and
//! evaluation halves of `module-templates.ts`.

pub(crate) mod eval;
pub(crate) mod lexer;
pub(crate) mod syntax;

use sb_js::{JsError, JsString};

/// What reading or running a template file throws; only its message is ever shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure(pub(crate) JsString);

impl From<JsError> for Failure {
    fn from(e: JsError) -> Self {
        Failure(JsString::from(e.message.as_str()))
    }
}

pub(crate) fn fail<T>(message: impl AsRef<str>) -> Result<T, Failure> {
    Err(Failure(JsString::from(message.as_ref())))
}

/// A message made of text and pieces that may hold a lone surrogate.
pub(crate) fn fail_parts<T>(parts: &[&[u16]]) -> Result<T, Failure> {
    Err(Failure(JsString::from_units(parts.concat())))
}

pub(crate) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}
