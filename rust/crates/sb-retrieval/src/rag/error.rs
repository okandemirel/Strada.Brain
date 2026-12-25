//! What the two stores throw. `Display` is the message; [`StoreError::name`] is the name of the
//! error's class, which a message built from `${error}` starts with.

use std::io;

use sb_contracts::AppError;
use sb_js::{ErrorKind, JsError};
use sb_log::{Meta, MetaValue, logger::error_value, node_fs};
use sb_rt::common::atomic_file::{AtomicFileError, InvalidTime};

#[derive(Clone, Debug, thiserror::Error)]
pub enum StoreError {
    /// An `Error` with this message.
    #[error("{0}")]
    Failed(String),
    #[error("{0}")]
    Type(String),
    #[error("{0}")]
    Range(String),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
    /// A file system call that failed, as Node words it.
    #[error("{message}")]
    Fs { code: String, message: String },
}

impl StoreError {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Type(_) => "TypeError",
            Self::Range(_) => "RangeError",
            Self::Js(error) => match error.kind {
                ErrorKind::SyntaxError => "SyntaxError",
                ErrorKind::TypeError => "TypeError",
                ErrorKind::RangeError => "RangeError",
            },
            Self::Failed(_) | Self::Fs { .. } => "Error",
        }
    }

    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Fs { code, .. } => Some(code),
            _ => None,
        }
    }

    /// The error object as the logger reads it.
    pub(crate) fn meta_value(&self) -> MetaValue {
        error_value(
            self.name(),
            self.to_string().as_str(),
            None,
            self.code().map(MetaValue::from),
            None,
        )
    }

    /// What a system call of `node:fs` throws; `call` is how Node names it (`open '/a'`).
    pub(crate) fn fs(error: &io::Error, call: &str) -> Self {
        let reason = node_fs::reason(error);
        let code = reason.split(':').next().unwrap_or_default().to_owned();
        Self::Fs {
            code,
            message: format!("{reason}, {call}"),
        }
    }
}

impl From<AtomicFileError> for StoreError {
    fn from(error: AtomicFileError) -> Self {
        match error {
            AtomicFileError::Fs(fs) => Self::Fs {
                code: fs.code.clone(),
                message: fs.to_string(),
            },
            AtomicFileError::Random(message) => Self::Failed(message),
        }
    }
}

impl From<InvalidTime> for StoreError {
    fn from(error: InvalidTime) -> Self {
        Self::Range(error.to_string())
    }
}

impl From<StoreError> for AppError {
    fn from(error: StoreError) -> Self {
        AppError {
            name: error.name().to_owned(),
            code: error.code().map(str::to_owned),
            ..AppError::new(error.to_string())
        }
    }
}

/// `{ a, b }` for the logger.
pub(crate) fn meta<const N: usize>(members: [(&str, MetaValue); N]) -> Option<Meta> {
    let mut out = Meta::new();
    for (key, value) in members {
        out.insert(key, value);
    }
    Some(out)
}
