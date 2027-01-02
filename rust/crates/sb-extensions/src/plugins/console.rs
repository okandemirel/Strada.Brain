//! What `console.info(message, fields)` prints of `fields`: `util.inspect` of an object.

use sb_js::inspect_value;
use sb_js::json::{Object, Value};

/// `util.inspect(fields)`.
pub fn inspect_object(fields: &[(&str, Value)]) -> String {
    let mut object = Object::new();
    for (key, value) in fields {
        object.insert(*key, value.clone());
    }
    inspect_value(&Value::Object(object))
}
