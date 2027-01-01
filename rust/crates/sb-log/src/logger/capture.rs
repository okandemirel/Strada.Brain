//! A transport of a test's own: every line the logger takes, whole, from `start` to `take`.
//! The ring buffer keeps only the last lines and cuts long ones.

use std::sync::{Mutex, PoisonError};

use sb_js::json::{Object, Value};

use super::Level;

/// A line as a winston transport receives it, without its time and its service.
#[derive(Clone, Debug)]
pub struct CapturedLine {
    pub level: &'static str,
    pub message: String,
    pub meta: Object,
}

static LINES: Mutex<Option<Vec<CapturedLine>>> = Mutex::new(None);

fn lines() -> std::sync::MutexGuard<'static, Option<Vec<CapturedLine>>> {
    LINES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `logger.add(transport)`.
pub fn start() {
    *lines() = Some(Vec::new());
}

/// `logger.remove(transport)`, with what it received.
pub fn take() -> Vec<CapturedLine> {
    lines().take().unwrap_or_default()
}

/// The lines received so far.
pub fn so_far() -> Vec<CapturedLine> {
    lines().clone().unwrap_or_default()
}

pub(super) fn keep(level: Level, info: &Object) {
    if let Some(lines) = lines().as_mut() {
        let mut meta = Object::new();
        for (key, value) in info.iter() {
            let key = key.to_string_lossy();
            if !["level", "message", "timestamp", "service"].contains(&key.as_str()) {
                meta.insert(key.as_str(), value.clone());
            }
        }
        lines.push(CapturedLine {
            level: level.name(),
            message: info
                .get("message")
                .map(|m| match m {
                    Value::String(text) => text.to_string_lossy(),
                    other => sb_js::json::stringify(other).unwrap_or_default(),
                })
                .unwrap_or_default(),
            meta,
        });
    }
}
