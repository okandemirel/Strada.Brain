use sb_js::json::Value;
use sb_log::{Level, Meta, get_logger_safe};

fn log<'a>(level: Level, message: &str, meta: impl IntoIterator<Item = (&'a str, Value)>) {
    let mut fields: Option<Meta> = None;
    for (key, value) in meta {
        fields.get_or_insert_with(Meta::new).insert(key, value);
    }
    let _ = get_logger_safe().log(level, message, fields);
}

pub(super) fn error<'a>(message: &str, meta: impl IntoIterator<Item = (&'a str, Value)>) {
    log(Level::Error, message, meta);
}

pub(super) fn warn<'a>(message: &str, meta: impl IntoIterator<Item = (&'a str, Value)>) {
    log(Level::Warn, message, meta);
}

pub(super) fn info<'a>(message: &str, meta: impl IntoIterator<Item = (&'a str, Value)>) {
    log(Level::Info, message, meta);
}

pub(super) fn debug<'a>(message: &str, meta: impl IntoIterator<Item = (&'a str, Value)>) {
    log(Level::Debug, message, meta);
}
