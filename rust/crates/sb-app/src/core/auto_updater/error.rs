//! What the updater throws. Each message is the original's, lone surrogates of a cut command
//! output included.

use std::io;

use sb_js::JsString;
use sb_log::node_fs;

#[derive(Clone, Debug, thiserror::Error)]
pub enum UpdateError {
    /// An `Error` with this message.
    #[error("{0}")]
    Failed(JsString),
    /// A refusal of the file system.
    #[error("{message}")]
    Fs { code: String, message: String },
    /// A `TypeError` or `RangeError` of the language.
    #[error("{message}")]
    Js { name: &'static str, message: String },
}

impl UpdateError {
    pub fn new(message: impl Into<JsString>) -> Self {
        Self::Failed(message.into())
    }

    pub fn type_error(message: &str) -> Self {
        Self::Js {
            name: "TypeError",
            message: message.to_owned(),
        }
    }

    pub fn range_error(message: &str) -> Self {
        Self::Js {
            name: "RangeError",
            message: message.to_owned(),
        }
    }

    /// `error.message`.
    pub fn message(&self) -> JsString {
        match self {
            Self::Failed(message) => message.clone(),
            Self::Fs { message, .. } | Self::Js { message, .. } => message.as_str().into(),
        }
    }

    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Fs { code, .. } => Some(code),
            _ => None,
        }
    }

    /// `ENOENT: no such file or directory, open '/path'`.
    pub(crate) fn fs(error: &io::Error, syscall: &str, path: &str) -> Self {
        Self::fs_text(error, format!("{syscall} '{path}'"))
    }

    /// A failed `write`, which names no path.
    pub(crate) fn fs_write(error: &io::Error) -> Self {
        Self::fs_text(error, "write".to_owned())
    }

    /// The same for a call with two paths.
    pub(crate) fn fs2(error: &io::Error, syscall: &str, from: &str, to: &str) -> Self {
        Self::fs_text(error, format!("{syscall} '{from}' -> '{to}'"))
    }

    fn fs_text(error: &io::Error, rest: String) -> Self {
        let reason = node_fs::reason(error);
        let code = reason.split(':').next().unwrap_or_default().to_owned();
        Self::Fs {
            code,
            message: format!("{reason}, {rest}"),
        }
    }
}
