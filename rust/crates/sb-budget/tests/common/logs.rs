//! The process's logger, once per test binary; lines are read back from its ring.

use std::sync::OnceLock;

use sb_js::json::{Object, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer};

pub fn init() {
    static DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("sb-budget-logs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        create_logger("info", &dir.join("test.log").to_string_lossy()).unwrap();
        dir
    });
}

/// The meta of every line with this message.
pub fn metas(message: &str) -> Vec<Object> {
    get_log_ring_buffer()
        .into_iter()
        .filter(|e| e.message.to_string_lossy() == message)
        .map(|e| e.meta.unwrap_or_default())
        .collect()
}

pub fn text(meta: &Object, key: &str) -> Option<String> {
    match meta.get(key) {
        Some(Value::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// The metas of this message whose `key` reads `value`: what tells one test's lines apart.
pub fn metas_where(message: &str, key: &str, value: &str) -> Vec<Object> {
    metas(message)
        .into_iter()
        .filter(|m| text(m, key).as_deref() == Some(value))
        .collect()
}

/// An object of strings, to compare a whole meta with.
pub fn object(pairs: &[(&str, &str)]) -> Object {
    let mut out = Object::new();
    for (k, v) in pairs {
        out.insert((*k).to_owned(), Value::from(*v));
    }
    out
}
