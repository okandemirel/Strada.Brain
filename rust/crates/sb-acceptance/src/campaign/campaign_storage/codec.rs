//! The campaign's types as the JSON the original writes, and back.
//!
//! An encoder emits keys in the order the original's producers build those objects, and leaves
//! out what is absent. A decoder accepts any JSON: a missing or wrong-typed field reads as absent
//! or as the type's default, and arrays keep one element for each stored one. What a decoder
//! cannot hold stays in the stored JSON, which [`merge`] writes back.

mod evidence;
mod judge;
mod ledger;
mod merge;
mod milestone;

use sb_js::JsString;
use sb_js::json::{Object, Value};

pub use judge::{
    decode_green_input, decode_test_ref, decode_writer, encode_green_input, encode_judgement,
    encode_test_ref, encode_writer,
};
pub(crate) use ledger::{carried_order, forget_key, keep_order};
pub use ledger::{decode_ledger, encode_ledger};
pub use merge::merge;
pub use milestone::{decode_milestone, encode_milestone, write_milestone};

/// An object written key by key.
#[derive(Default)]
struct Obj(Object);

impl Obj {
    fn new() -> Self {
        Obj::default()
    }

    fn put(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.0.insert(key, value);
        self
    }

    /// Writes the key only when there is a value, as `JSON.stringify` does for `undefined`.
    fn opt(self, key: &str, value: Option<impl Into<Value>>) -> Self {
        match value {
            Some(value) => self.put(key, value),
            None => self,
        }
    }

    fn done(self) -> Value {
        Value::Object(self.0)
    }
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn js_text(value: &Value) -> JsString {
    value.as_str().cloned().unwrap_or_default()
}

fn js(value: &Value, key: &str) -> Option<JsString> {
    value.get(key)?.as_str().cloned()
}

fn string(value: &Value, key: &str) -> Option<String> {
    value.get(key)?.as_str().map(JsString::to_string_lossy)
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key)?.as_number()
}

fn flag(value: &Value, key: &str) -> Option<bool> {
    value.get(key)?.as_bool()
}

/// JavaScript's truthiness, for the fields the judge tests that way.
fn truthy(value: &Value, key: &str) -> bool {
    match value.get(key) {
        None | Some(Value::Undefined | Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

fn list<T>(value: &Value, key: &str, item: impl Fn(&Value) -> T) -> Option<Vec<T>> {
    Some(value.get(key)?.as_array()?.iter().map(item).collect())
}

fn strings(value: &Value, key: &str) -> Option<Vec<String>> {
    list(value, key, text)
}

fn js_strings(value: &Value, key: &str) -> Option<Vec<JsString>> {
    list(value, key, js_text)
}

/// The value under `key`, when it is an object.
fn object<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|v| v.as_object().is_some())
}

/// An enum read from its stored word.
fn word<T>(value: &Value, key: &str, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
    parse(&string(value, key)?)
}

fn array<T>(items: &[T], item: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(item).collect())
}
