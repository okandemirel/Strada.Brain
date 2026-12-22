//! Between [`Value`] and serde: ports hold structs, and their JSON text must be Node's.

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{MAX_DEPTH, Object, Value, level};

/// A serde value as JavaScript would hold it. Fails only where `serde_json` does (a map with
/// keys that are not strings, for one).
pub fn to_value<T: Serialize + ?Sized>(value: &T) -> Result<Value, serde_json::Error> {
    serde_json::to_value(value).map(Value::from)
}

/// Reads a struct out of a parsed value, through [`Value::to_serde`].
pub fn from_value<T: DeserializeOwned>(value: &Value) -> Result<T, serde_json::Error> {
    // `serde_json` recurses on its own: a deep value is read on a stack made for it.
    const SHALLOW: usize = 64;
    const PER_LEVEL: usize = 8 * 1024;
    let serde = value.to_serde()?;
    let depth = value.depth();
    if depth <= SHALLOW {
        serde_json::from_value(serde)
    } else {
        stacker::grow(depth * PER_LEVEL, || serde_json::from_value(serde))
    }
}

impl From<serde_json::Value> for Value {
    fn from(value: serde_json::Value) -> Self {
        match value {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Bool(b),
            serde_json::Value::Number(n) => Value::Number(n.as_f64().unwrap_or(f64::NAN)),
            serde_json::Value::String(s) => Value::String(s.into()),
            serde_json::Value::Array(a) => level(|| a.into()),
            serde_json::Value::Object(o) => {
                level(|| Value::Object(o.into_iter().collect::<Object>()))
            }
        }
    }
}

impl Value {
    /// The `serde_json` value: a whole number (`-0` too, which JavaScript reads and writes as
    /// `0`) is an integer, so it reads into integer fields, a lone surrogate is U+FFFD, and
    /// `Undefined` is left out of objects. An error where two keys of one object differ only in
    /// their lone surrogates, which `serde_json` cannot hold apart, and past [`MAX_DEPTH`],
    /// since a `serde_json` value drops by recursion.
    pub fn to_serde(&self) -> Result<serde_json::Value, serde_json::Error> {
        if self.depth() > MAX_DEPTH {
            return Err(serde::de::Error::custom("recursion limit exceeded"));
        }
        self.serde_value()
    }

    fn serde_value(&self) -> Result<serde_json::Value, serde_json::Error> {
        Ok(match self {
            Value::Undefined | Value::Null => serde_json::Value::Null,
            Value::Bool(b) => (*b).into(),
            Value::Number(n) => number(*n),
            Value::String(s) => s.to_string_lossy().into(),
            Value::Array(a) => level(|| {
                a.iter()
                    .map(Value::serde_value)
                    .collect::<Result<Vec<_>, _>>()
            })?
            .into(),
            Value::Object(o) => level(|| entries(o))?,
        })
    }
}

fn entries(object: &Object) -> Result<serde_json::Value, serde_json::Error> {
    let mut map = serde_json::Map::new();
    for (key, value) in object.iter() {
        if *value == Value::Undefined {
            continue;
        }
        let key = key.to_string_lossy();
        if map.insert(key.clone(), value.serde_value()?).is_some() {
            return Err(serde::de::Error::custom(format!(
                "two keys differ only in a lone surrogate: {key:?}"
            )));
        }
    }
    Ok(serde_json::Value::Object(map))
}

fn number(n: f64) -> serde_json::Value {
    // 2^63: below it every whole double is an `i64` exactly.
    let whole = n.fract() == 0.0 && n.abs() < 9_223_372_036_854_775_808.0;
    if whole {
        (n as i64).into()
    } else {
        serde_json::Number::from_f64(n).map_or(serde_json::Value::Null, serde_json::Value::Number)
    }
}
