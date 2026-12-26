//! `JSON.parse` and `JSON.stringify` over a value that keeps what a JavaScript one would: the
//! order of keys, every number as a double, and strings with their lone surrogates.

mod convert;
mod object;
mod parse;
mod stringify;

pub use convert::{from_value, to_value};
pub use object::Object;
pub(crate) use object::array_index;
pub use parse::{MAX_DEPTH, parse, parse_js, parse_js_worded};
pub use stringify::{stringify, stringify_pretty};

use crate::JsString;

/// `Clone`, `==`, `Debug` and `Drop` are written out: derived, they overflow the stack on a
/// deeply nested value, which [`parse`] reads and a caller can build.
#[derive(Default)]
pub enum Value {
    /// Omitted from an object, `null` in an array.
    Undefined,
    #[default]
    Null,
    Bool(bool),
    Number(f64),
    String(JsString),
    Array(Vec<Value>),
    Object(Object),
}

/// `!!value`.
#[must_use]
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// Runs one level of a walk down a value, on a new piece of stack when little is left.
fn level<T>(run: impl FnOnce() -> T) -> T {
    const RED_ZONE: usize = 128 * 1024;
    const PIECE: usize = 2 * 1024 * 1024;
    stacker::maybe_grow(RED_ZONE, PIECE, run)
}

/// Arrays are taken apart on a list, not by recursion. [`Object`] guards its own drop.
impl Drop for Value {
    fn drop(&mut self) {
        let Value::Array(items) = self else { return };
        if !items.iter().any(|item| matches!(item, Value::Array(_))) {
            return;
        }
        let mut pending = std::mem::take(items);
        while let Some(mut item) = pending.pop() {
            if let Value::Array(inner) = &mut item {
                pending.append(inner);
            }
        }
    }
}

impl Clone for Value {
    fn clone(&self) -> Self {
        match self {
            Value::Undefined => Value::Undefined,
            Value::Null => Value::Null,
            Value::Bool(b) => Value::Bool(*b),
            Value::Number(n) => Value::Number(*n),
            Value::String(s) => Value::String(s.clone()),
            Value::Array(a) => level(|| Value::Array(a.clone())),
            Value::Object(o) => level(|| Value::Object(o.clone())),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Value::Undefined, Value::Undefined) | (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Number(a), Value::Number(b)) => a == b,
            (Value::String(a), Value::String(b)) => a == b,
            (Value::Array(a), Value::Array(b)) => level(|| a == b),
            (Value::Object(a), Value::Object(b)) => level(|| a == b),
            _ => false,
        }
    }
}

impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Undefined => f.write_str("Undefined"),
            Value::Null => f.write_str("Null"),
            Value::Bool(b) => f.debug_tuple("Bool").field(b).finish(),
            Value::Number(n) => f.debug_tuple("Number").field(n).finish(),
            Value::String(s) => f.debug_tuple("String").field(s).finish(),
            Value::Array(a) => level(|| f.debug_tuple("Array").field(a).finish()),
            Value::Object(o) => level(|| f.debug_tuple("Object").field(o).finish()),
        }
    }
}

impl Value {
    /// How many arrays and objects stand inside one another, counted without recursion.
    fn depth(&self) -> usize {
        let mut deepest = 0;
        let mut open = vec![(self, 1)];
        while let Some((value, at)) = open.pop() {
            match value {
                Value::Array(a) => open.extend(a.iter().map(|v| (v, at + 1))),
                Value::Object(o) => open.extend(o.iter().map(|(_, v)| (v, at + 1))),
                _ => continue,
            }
            deepest = deepest.max(at);
        }
        deepest
    }

    pub fn as_str(&self) -> Option<&JsString> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    /// The property `key` of an object.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_object().and_then(|o| o.get(key))
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}

impl From<f64> for Value {
    fn from(n: f64) -> Self {
        Value::Number(n)
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::String(s.into())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::String(s.into())
    }
}

impl From<JsString> for Value {
    fn from(s: JsString) -> Self {
        Value::String(s)
    }
}

impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(items: Vec<T>) -> Self {
        Value::Array(items.into_iter().map(Into::into).collect())
    }
}

impl From<Object> for Value {
    fn from(o: Object) -> Self {
        Value::Object(o)
    }
}
