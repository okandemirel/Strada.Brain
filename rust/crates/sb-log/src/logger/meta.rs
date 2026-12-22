//! The meta of a log call: plain data, and the values JSON cannot hold, which the logger has to
//! see as such because it converts them only where the original does.

use sb_js::date::{self, Zone};
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, ErrorKind, JsError, JsString};

use crate::secret_patterns::MAX_DEEP_DEPTH;

#[derive(Clone, Debug, PartialEq)]
pub enum MetaValue {
    Data(Value),
    /// A `Date`, as epoch milliseconds.
    Date(f64),
    Error(Box<ErrorValue>),
    Map(Vec<(JsString, MetaValue)>),
    Set(Vec<MetaValue>),
    /// An array that holds one of the above.
    Array(Vec<MetaValue>),
    /// An object that holds one of the above.
    Object(Meta),
}

/// The properties of an `Error` the logger reads.
#[derive(Clone, Debug, PartialEq)]
pub struct ErrorValue {
    pub name: JsString,
    pub message: JsString,
    pub stack: Option<JsString>,
    pub code: Option<MetaValue>,
    pub cause: Option<MetaValue>,
}

/// The properties of an object, in the order they were set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta(Vec<(JsString, MetaValue)>);

impl Meta {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets a property; one that is there keeps its place.
    pub fn insert(&mut self, key: impl Into<JsString>, value: impl Into<MetaValue>) {
        let (key, value) = (key.into(), value.into());
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = value,
            None => self.0.push((key, value)),
        }
    }

    pub fn get(&self, key: &str) -> Option<&MetaValue> {
        self.0.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&JsString, &MetaValue)> {
        self.0.iter().map(|(k, v)| (k, v))
    }
}

impl<K: Into<JsString>, V: Into<MetaValue>> FromIterator<(K, V)> for Meta {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
        let mut meta = Self::new();
        for (key, value) in entries {
            meta.insert(key, value);
        }
        meta
    }
}

macro_rules! data_from {
    ($($from:ty),+) => {$(
        impl From<$from> for MetaValue {
            fn from(value: $from) -> Self {
                MetaValue::Data(value.into())
            }
        }
    )+};
}

data_from!(Value, Object, JsString, String, &str, bool, f64);

impl From<Meta> for MetaValue {
    fn from(meta: Meta) -> Self {
        MetaValue::Object(meta)
    }
}

impl<T: Into<MetaValue>> From<Vec<T>> for MetaValue {
    fn from(items: Vec<T>) -> Self {
        MetaValue::Array(items.into_iter().map(Into::into).collect())
    }
}

/// An `Error`: name, message, the stack when there is one, then `code` and `cause`.
pub fn error_value(
    name: impl Into<JsString>,
    message: impl Into<JsString>,
    stack: Option<JsString>,
    code: Option<MetaValue>,
    cause: Option<MetaValue>,
) -> MetaValue {
    MetaValue::Error(Box::new(ErrorValue {
        name: name.into(),
        message: message.into(),
        stack,
        code,
        cause,
    }))
}

/// A `Date`.
pub fn date_value(ms: f64) -> MetaValue {
    MetaValue::Date(ms)
}

/// JavaScript's truth of a value.
pub(super) fn truthy(value: &MetaValue) -> bool {
    match value {
        MetaValue::Data(value) => match value {
            Value::Undefined | Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => *n != 0.0 && !n.is_nan(),
            Value::String(s) => !s.is_empty(),
            Value::Array(_) | Value::Object(_) => true,
        },
        _ => true,
    }
}

/// `String(value)`, as a template literal shows it. A `Date` is printed without the name of its
/// zone, which is ICU's and in the language of the process.
pub(super) fn to_js_string(value: &MetaValue, zone: &Zone) -> Result<JsString, JsError> {
    meta_text(value, zone, &mut DepthGuard::new(MAX_DEEP_DEPTH))
}

fn meta_text(value: &MetaValue, zone: &Zone, depth: &mut DepthGuard) -> Result<JsString, JsError> {
    Ok(match value {
        MetaValue::Data(value) => data_text(value, depth)?,
        MetaValue::Date(ms) => date_text(*ms, zone).into(),
        MetaValue::Error(e) => {
            let mut out = e.name.clone();
            if !e.name.is_empty() && !e.message.is_empty() {
                out.push_str(": ");
            }
            out.push(&e.message);
            out
        }
        MetaValue::Map(_) => "[object Map]".into(),
        MetaValue::Set(_) => "[object Set]".into(),
        MetaValue::Array(items) => join(items, depth, |item, depth| match item {
            MetaValue::Data(Value::Undefined | Value::Null) => Ok(JsString::new()),
            item => meta_text(item, zone, depth),
        })?,
        MetaValue::Object(meta) => plain_object(meta.get("toString").is_some())?,
    })
}

fn data_text(value: &Value, depth: &mut DepthGuard) -> Result<JsString, JsError> {
    Ok(match value {
        Value::Undefined => "undefined".into(),
        Value::Null => "null".into(),
        Value::Bool(b) => (if *b { "true" } else { "false" }).into(),
        Value::Number(n) => sb_js::number::number_to_string(*n).into(),
        Value::String(s) => s.clone(),
        Value::Array(items) => join(items, depth, |item, depth| match item {
            Value::Undefined | Value::Null => Ok(JsString::new()),
            item => data_text(item, depth),
        })?,
        Value::Object(o) => plain_object(o.contains_key("toString"))?,
    })
}

/// `Array.prototype.join`.
fn join<T>(
    items: &[T],
    depth: &mut DepthGuard,
    text: impl Fn(&T, &mut DepthGuard) -> Result<JsString, JsError>,
) -> Result<JsString, JsError> {
    depth.enter(|depth| {
        let mut out = JsString::new();
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                out.push_str(",");
            }
            out.push(&text(item, depth)?);
        }
        Ok(out)
    })?
}

/// A plain object with a `toString` of its own cannot be made into text: what the data holds
/// there is no function.
fn plain_object(own_to_string: bool) -> Result<JsString, JsError> {
    if own_to_string {
        return Err(JsError {
            kind: ErrorKind::TypeError,
            message: "Cannot convert object to primitive value".to_owned(),
        });
    }
    Ok("[object Object]".into())
}

/// `Date.prototype.toString` up to the zone's name: `Thu Jan 01 1970 02:00:00 GMT+0200`.
fn date_text(ms: f64, zone: &Zone) -> String {
    let t = date::time_value(ms);
    if t.is_nan() {
        return "Invalid Date".to_owned();
    }
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let f = date::local_fields(zone, t);
    // 1970-01-01 was a Thursday.
    let weekday = ((date::to_local(zone, t) / 86_400_000.0).floor() as i64 + 4).rem_euclid(7);
    let year = f.year as i64;
    let sign = if year < 0 { "-" } else { "" };
    let offset = (zone.offset(t) / 60_000.0) as i64;
    format!(
        "{} {} {:02} {sign}{:04} {:02}:{:02}:{:02} GMT{}{:02}{:02}",
        DAYS.get(weekday as usize).copied().unwrap_or_default(),
        MONTHS.get(f.month as usize).copied().unwrap_or_default(),
        f.date as i64,
        year.abs(),
        f.hours as i64,
        f.minutes as i64,
        f.seconds as i64,
        if offset < 0 { '-' } else { '+' },
        offset.abs() / 60,
        offset.abs() % 60,
    )
}
