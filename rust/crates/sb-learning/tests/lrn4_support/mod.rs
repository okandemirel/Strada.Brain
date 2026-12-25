//! The fake collaborators of `record.ts`, and the calls it makes.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, dead_code)]

pub mod convert;
pub mod world;

use std::rc::Rc;

use sb_js::json::Value;

pub use world::run;

/// A JSON object of the given fields.
pub fn obj<const N: usize>(fields: [(&str, Value); N]) -> Value {
    sb_replay::object(fields)
}

pub fn s(text: impl Into<sb_js::JsString>) -> Value {
    Value::String(text.into())
}

pub fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

pub fn rc<T>(value: T) -> Rc<T> {
    Rc::new(value)
}
