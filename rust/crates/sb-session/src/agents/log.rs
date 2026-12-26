//! `getLogger().<level>(message, meta)`: it throws when there is no logger.

use sb_js::json::Value;
use sb_log::logger::{Level, Meta};

use crate::SessionError;

fn log<const N: usize>(
    level: Level,
    message: &str,
    meta: [(String, Value); N],
) -> Result<(), SessionError> {
    let logger = sb_log::get_logger()?;
    let meta = (N > 0).then(|| {
        let mut out = Meta::new();
        for (key, value) in meta {
            out.insert(key, value);
        }
        out
    });
    logger.log(level, message, meta)?;
    Ok(())
}

pub(crate) fn debug<const N: usize>(
    message: &str,
    meta: [(String, Value); N],
) -> Result<(), SessionError> {
    log(Level::Debug, message, meta)
}

pub(crate) fn info<const N: usize>(
    message: &str,
    meta: [(String, Value); N],
) -> Result<(), SessionError> {
    log(Level::Info, message, meta)
}

pub(crate) fn warn<const N: usize>(
    message: &str,
    meta: [(String, Value); N],
) -> Result<(), SessionError> {
    log(Level::Warn, message, meta)
}

/// A meta entry.
pub(crate) fn field(key: &str, value: impl Into<Value>) -> (String, Value) {
    (key.to_owned(), value.into())
}
