//! The string, regex, log and await operations the modules share.

use std::future::Future;

use sb_js::JsString;
use sb_js::jsre::{self, RegExp};
use sb_log::get_logger_safe;
use sb_log::logger::{Meta, MetaValue};
use sb_rt::yield_now;

pub(crate) fn test(source: &str, flags: &str, text: &[u16]) -> bool {
    RegExp::from_str(source, flags).is_ok_and(|mut re| re.test(text))
}

/// `text.replace(/source/flags, replacement)`.
pub(crate) fn replace(text: &[u16], source: &str, flags: &str, replacement: &str) -> Vec<u16> {
    let replacement: Vec<u16> = replacement.encode_utf16().collect();
    match RegExp::from_str(source, flags) {
        Ok(mut re) => jsre::replace(text, &mut re, &replacement),
        Err(_) => text.to_vec(),
    }
}

/// `text.trim()`.
pub(crate) fn trimmed(text: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(text.units()).to_vec())
}

/// `text.slice(0, max)`.
pub(crate) fn head(text: &JsString, max: i64) -> JsString {
    text.slice(0, Some(max))
}

/// `text.toLowerCase()`, a lone surrogate kept as it is.
pub(crate) fn lower(text: &JsString) -> JsString {
    let mut out: Vec<u16> = Vec::with_capacity(text.len());
    let mut part = String::new();
    let flush = |part: &mut String, out: &mut Vec<u16>| {
        out.extend(sb_js::to_lower_case(part).encode_utf16());
        part.clear();
    };
    for unit in char::decode_utf16(text.units().iter().copied()) {
        match unit {
            Ok(c) => part.push(c),
            Err(lone) => {
                flush(&mut part, &mut out);
                out.push(lone.unpaired_surrogate());
            }
        }
    }
    flush(&mut part, &mut out);
    JsString::from_units(out)
}

/// `text.includes(needle)`.
pub(crate) fn includes(text: &JsString, needle: &str) -> bool {
    text.index_of(&needle.into(), 0).is_some()
}

/// A message's parts put together: a template literal.
pub(crate) fn cat(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

pub(crate) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `await promise`, for a call that borrows what it works on: it goes on one tick after the
/// promise settles.
pub(crate) async fn awaited<T>(promise: impl Future<Output = T>) -> T {
    let value = promise.await;
    yield_now().await;
    value
}

/// `await import(...)` of a module that is already loaded: it comes seven ticks later.
pub(crate) async fn loaded_import() {
    for _ in 0..7 {
        yield_now().await;
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

/// One logger call; a log call never fails its caller.
pub(crate) fn log<const N: usize>(level: Level, message: &str, fields: [(&str, MetaValue); N]) {
    let mut meta = Meta::new();
    for (key, value) in fields {
        meta.insert(key, value);
    }
    log_meta(level, message, meta);
}

pub(crate) fn log_meta(level: Level, message: &str, meta: Meta) {
    let logger = get_logger_safe();
    let meta = Some(meta);
    let _ = match level {
        Level::Debug => logger.debug(message, meta),
        Level::Info => logger.info(message, meta),
        Level::Warn => logger.warn(message, meta),
        Level::Error => logger.error(message, meta),
    };
}
