//! The two loggers the file uses: `getLogger()`, which throws before there is one, and the
//! file's own `getLoggerSafe()`, which falls back to the console.

use sb_js::inspect_str;
use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_log::logger::{Level, Meta, MetaValue, NotInitialized, get_logger};

pub(super) type Fields<'a> = &'a [(&'a str, MetaValue)];

fn meta(fields: Fields<'_>) -> Option<Meta> {
    if fields.is_empty() {
        return None;
    }
    let mut meta = Meta::new();
    for (key, value) in fields {
        meta.insert(*key, value.clone());
    }
    Some(meta)
}

/// `getLogger().level(message, fields)`.
pub(super) fn strict(
    level: Level,
    message: &str,
    fields: Fields<'_>,
) -> Result<(), NotInitialized> {
    let logger = get_logger()?;
    // A log call never fails its caller.
    let _ = logger.log(level, message, meta(fields));
    Ok(())
}

/// As [`strict`], where nothing is left to do with a missing logger.
pub(super) fn log(level: Level, message: &str, fields: Fields<'_>) {
    let _ = strict(level, message, fields);
}

fn inspect(value: &MetaValue) -> String {
    match value {
        MetaValue::Data(Value::String(s)) => inspect_str(&s.to_string_lossy()),
        MetaValue::Data(Value::Number(n)) => number_to_string(*n),
        other => format!("{other:?}"),
    }
}

/// The file's `getLoggerSafe()`.
pub(super) fn safe(level: Level, message: &str, fields: Fields<'_>) {
    if strict(level, message, fields).is_ok() {
        return;
    }
    let shown: Vec<String> = fields
        .iter()
        .map(|(key, value)| format!("{key}: {}", inspect(value)))
        .collect();
    let line = if shown.is_empty() {
        message.to_owned()
    } else {
        format!("{message} {{ {} }}", shown.join(", "))
    };
    match level {
        Level::Error | Level::Warn => sb_log::patient::console_error(&line),
        _ => sb_log::patient::console_log(&line),
    }
}
