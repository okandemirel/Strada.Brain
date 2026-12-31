//! The wire side of Playwright: values in and out of an evaluation, and errors as the JS client
//! words them.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sb_contracts::AppError;
use sb_js::DepthGuard;
use sb_js::json::{Object, Value};

use super::connection::{CallError, prefixed};
use crate::agents::tools::browser_automation::{Headers, JsValue, header_entries, set_header};

const MAX_DEPTH: usize = 2_000;

pub(super) fn object<const N: usize>(entries: [(&str, Value); N]) -> Object {
    entries.into_iter().collect()
}

pub(super) fn text_at(holder: &Value, name: &str) -> Option<String> {
    Some(holder.get(name)?.as_str()?.to_string_lossy())
}

/// A buffer on the wire.
pub(super) fn bytes_at(holder: &Value, name: &str) -> Result<Vec<u8>, AppError> {
    STANDARD
        .decode(text_at(holder, name).unwrap_or_default())
        .map_err(|e| AppError::new(e.to_string()))
}

pub(super) fn encoded(bytes: &[u8]) -> Value {
    STANDARD.encode(bytes).into()
}

/// `{ value, handles }` of `serializeArgument`.
pub(super) fn argument(value: &Value) -> Value {
    let mut next = 0.0;
    let handles: Vec<Value> = Vec::new();
    let value = serialize(value, &mut next, 0);
    object([("value", value), ("handles", handles.into())]).into()
}

fn serialize(value: &Value, next: &mut f64, depth: usize) -> Value {
    let one = |name: &str, value: Value| object([(name, value)]).into();
    match value {
        Value::Undefined => one("v", "undefined".into()),
        Value::Null => one("v", "null".into()),
        Value::Bool(_) => one("b", value.clone()),
        Value::Number(n) if n.is_nan() => one("v", "NaN".into()),
        Value::Number(n) if n.is_infinite() => {
            let name = if *n > 0.0 { "Infinity" } else { "-Infinity" };
            one("v", name.into())
        }
        Value::Number(n) if *n == 0.0 && n.is_sign_negative() => one("v", "-0".into()),
        Value::Number(_) => one("n", value.clone()),
        Value::String(_) => one("s", value.clone()),
        Value::Array(_) | Value::Object(_) if depth >= MAX_DEPTH => one("v", "null".into()),
        Value::Array(items) => {
            *next += 1.0;
            let id = *next;
            let items: Vec<Value> = items
                .iter()
                .map(|item| serialize(item, next, depth + 1))
                .collect();
            object([("a", items.into()), ("id", id.into())]).into()
        }
        Value::Object(held) => {
            *next += 1.0;
            let id = *next;
            let entries: Vec<Value> = held
                .iter()
                .map(|(k, v)| {
                    let v = serialize(v, next, depth + 1);
                    object([("k", k.clone().into()), ("v", v)]).into()
                })
                .collect();
            object([("o", entries.into()), ("id", id.into())]).into()
        }
    }
}

/// `parseSerializedValue`.
pub(super) fn parse_value(wire: &Value) -> Result<JsValue, AppError> {
    parse(
        wire,
        &mut HashMap::new(),
        &mut Vec::new(),
        &mut DepthGuard::new(MAX_DEPTH),
    )
}

/// An array or object being parsed: its id, its constructor and the member being read.
struct Level {
    id: u64,
    constructor: &'static str,
    member: String,
}

/// Puts an array or object on the path and returns its place; one without an id cannot be
/// referred to.
fn enter(path: &mut Vec<Level>, id: Option<u64>, constructor: &'static str) -> usize {
    path.push(Level {
        id: id.unwrap_or(u64::MAX),
        constructor,
        member: String::new(),
    });
    path.len() - 1
}

fn member(path: &mut [Level], level: usize, name: impl FnOnce() -> String) {
    if let Some(level) = path.get_mut(level) {
        level.member = name();
    }
}

/// The lines V8 adds to "Converting circular structure to JSON": the object the circle starts at,
/// the members that lead on (the first two and the last) and the member that closes it.
fn circle(path: &[Level], id: u64) -> String {
    let Some(from) = path.iter().position(|level| level.id == id) else {
        return String::new();
    };
    let levels = path.get(from..).unwrap_or_default();
    let Some((first, last)) = levels.first().zip(levels.last()) else {
        return String::new();
    };
    let mut out = format!(
        "\n    --> starting at object with constructor '{}'",
        first.constructor
    );
    let line = |i: usize| {
        let (held, holder) = (levels.get(i)?, levels.get(i.checked_sub(1)?)?);
        Some(format!(
            "\n    |     {} -> object with constructor '{}'",
            holder.member, held.constructor
        ))
    };
    let prefix = levels.len().min(3);
    out.extend((1..prefix).filter_map(line));
    if levels.len() > 4 {
        out.push_str("\n    |     ...");
    }
    out.extend((prefix.max(levels.len() - 1)..levels.len()).filter_map(line));
    out.push_str(&format!("\n    --- {} closes the circle", last.member));
    out
}

/// `refs` holds each finished array and object by its id; an id still being built is `None`.
fn parse(
    wire: &Value,
    refs: &mut HashMap<u64, Option<JsValue>>,
    path: &mut Vec<Level>,
    guard: &mut DepthGuard,
) -> Result<JsValue, AppError> {
    let text = |name: &str| text_at(wire, name);
    let id_at = |name: &str| wire.get(name).and_then(Value::as_number).map(|n| n as u64);
    if let Some(special) = text("v") {
        return Ok(match special.as_str() {
            "null" => JsValue::Null,
            "NaN" => JsValue::Number(f64::NAN),
            "Infinity" => JsValue::Number(f64::INFINITY),
            "-Infinity" => JsValue::Number(f64::NEG_INFINITY),
            "-0" => JsValue::Number(-0.0),
            _ => JsValue::Undefined,
        });
    }
    if let Some(n) = wire.get("n").and_then(Value::as_number) {
        return Ok(JsValue::Number(n));
    }
    if let Some(b) = wire.get("b").and_then(Value::as_bool) {
        return Ok(JsValue::Bool(b));
    }
    if let Some(s) = wire.get("s").and_then(Value::as_str) {
        return Ok(JsValue::String(s.clone()));
    }
    if let Some(d) = text("d") {
        return Ok(JsValue::Date(Some(d)));
    }
    if let Some(u) = text("u") {
        return Ok(JsValue::Url(u));
    }
    if let Some(digits) = text("bi") {
        return Ok(JsValue::BigInt(digits));
    }
    if wire.get("r").is_some() {
        return Ok(JsValue::RegExp);
    }
    if let Some(error) = wire.get("e") {
        return Ok(JsValue::Error(text_at(error, "n").unwrap_or_default()));
    }
    if let Some(typed) = wire.get("ta") {
        let kind = text_at(typed, "k").unwrap_or_default();
        return Ok(typed_array(&kind, &bytes_at(typed, "b")?));
    }
    if let Some(id) = id_at("ref") {
        return Ok(match refs.get(&id) {
            Some(Some(value)) => value.clone(),
            _ => JsValue::Circular(circle(path, id)),
        });
    }
    let id = id_at("id");
    if let Some(id) = id {
        refs.insert(id, None);
    }
    let deep = |e: sb_js::JsError| AppError::new(e.to_string());
    let built = if let Some(items) = wire.get("a").and_then(Value::as_array) {
        let mut out = Vec::new();
        let level = enter(path, id, "Array");
        for (at, item) in items.iter().enumerate() {
            member(path, level, || format!("index {at}"));
            out.push(
                guard
                    .enter(|guard| parse(item, refs, path, guard))
                    .map_err(deep)??,
            );
        }
        path.truncate(level);
        JsValue::Array(out)
    } else if let Some(entries) = wire.get("o").and_then(Value::as_array) {
        let mut out = Vec::new();
        let level = enter(path, id, "Object");
        for entry in entries {
            let key = entry.get("k").and_then(Value::as_str);
            let key = key.cloned().unwrap_or_default();
            member(path, level, || {
                format!("property '{}'", key.to_string_lossy())
            });
            let value = entry.get("v").cloned().unwrap_or(Value::Undefined);
            let value = guard
                .enter(|guard| parse(&value, refs, path, guard))
                .map_err(deep)??;
            // Assigning it sets the prototype.
            if key.to_string_lossy() != "__proto__" {
                out.push((key, value));
            }
        }
        path.truncate(level);
        JsValue::Object(out)
    } else {
        JsValue::Undefined
    };
    if let Some(id) = id {
        refs.insert(id, Some(built.clone()));
    }
    Ok(built)
}

/// A typed array: `JSON.stringify` sees an object of its elements.
fn typed_array(kind: &str, bytes: &[u8]) -> JsValue {
    fn elements<const N: usize>(bytes: &[u8], read: impl Fn([u8; N]) -> JsValue) -> Vec<JsValue> {
        let (items, _) = bytes.as_chunks::<N>();
        items.iter().map(|item| read(*item)).collect()
    }
    let number = |n: f64| JsValue::Number(n);
    let items = match kind {
        "i8" => elements(bytes, |b| number(i8::from_le_bytes(b).into())),
        "ui8" | "ui8c" => elements(bytes, |b| number(u8::from_le_bytes(b).into())),
        "i16" => elements(bytes, |b| number(i16::from_le_bytes(b).into())),
        "ui16" => elements(bytes, |b| number(u16::from_le_bytes(b).into())),
        "i32" => elements(bytes, |b| number(i32::from_le_bytes(b).into())),
        "ui32" => elements(bytes, |b| number(u32::from_le_bytes(b).into())),
        "f32" => elements(bytes, |b| number(f32::from_le_bytes(b).into())),
        "f64" => elements(bytes, |b| number(f64::from_le_bytes(b))),
        "bi64" => elements(bytes, |b| {
            JsValue::BigInt(i64::from_le_bytes(b).to_string())
        }),
        "bui64" => elements(bytes, |b| {
            JsValue::BigInt(u64::from_le_bytes(b).to_string())
        }),
        _ => Vec::new(),
    };
    let entries = items.into_iter().enumerate();
    JsValue::Object(
        entries
            .map(|(i, v)| (i.to_string().as_str().into(), v))
            .collect(),
    )
}

/// `parseError` of what the driver answered, with the name of the API and the call log.
pub(super) fn call_error(api: &str, error: &Value, log: Option<&Value>) -> CallError {
    let text = |name: &str| text_at(error.get("error")?, name);
    let name: String = text("name").unwrap_or_default();
    let message: String = text("message").unwrap_or_default();
    let target_closed = name == "TargetClosedError";
    let mut error = AppError::new(prefixed(api, &(message + &call_log(log))));
    error.name = if target_closed {
        "Error".to_owned()
    } else {
        name
    };
    CallError {
        error,
        target_closed,
    }
}

/// `formatCallLog`.
fn call_log(log: Option<&Value>) -> String {
    let lines: Vec<String> = log
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|line| Some(line.as_str()?.to_string_lossy()))
        .collect();
    if lines.iter().all(String::is_empty) {
        return String::new();
    }
    let colors = sb_log::runtime_paths::env_var_os("FORCE_COLOR").is_none_or(|v| v != "0");
    format!("\nCall log:\n{}\n", dim(&lines.join("\n"), colors))
}

/// `formatLogRecording`, of what a waiter noted.
pub(super) fn waiter_log(lines: &[String]) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let (half, whole) = ("=".repeat(27), "=".repeat(60));
    format!("\n{half} logs {half}\n{}\n{whole}", lines.join("\n"))
}

/// `colors.dim` of the client's `ansi-colors`: every line is wrapped by itself, and colours are
/// on unless `FORCE_COLOR` is `0`.
fn dim(text: &str, colors: bool) -> String {
    const OPEN: &str = "\u{1b}[2m";
    const CLOSE: &str = "\u{1b}[22m";
    if !colors || text.is_empty() {
        return text.to_owned();
    }
    let text = text.replace(CLOSE, &format!("{CLOSE}{OPEN}"));
    let mut out = OPEN.to_owned();
    let mut rest = text.as_str();
    while let Some((line, after)) = rest.split_once('\n') {
        let bare = line.trim_end_matches('\r');
        let returns = line.strip_prefix(bare).unwrap_or_default();
        out.push_str(&format!("{bare}{CLOSE}{returns}\n{OPEN}"));
        rest = after;
    }
    out + rest + CLOSE
}

/// `request.allHeaders()`: lower-case names, the values of a name joined.
pub(super) fn all_headers(headers: &[Value]) -> Headers {
    let mut out = Object::new();
    for header in headers {
        let field = |name: &str| text_at(header, name).unwrap_or_default();
        let name = sb_js::to_lower_case(&field("name"));
        let separator = if name == "set-cookie" { "\n" } else { ", " };
        let value = match out.get(name.as_str()).and_then(Value::as_str) {
            Some(held) => held.to_string_lossy() + separator + &field("value"),
            None => field("value"),
        };
        set_header(&mut out, &name, &value);
    }
    header_entries(&out)
}

/// `headersObjectToArray`.
pub(super) fn name_values(headers: Headers) -> Value {
    let items: Vec<Value> = headers
        .into_iter()
        .map(|(name, value)| object([("name", name.into()), ("value", value.into())]).into())
        .collect();
    items.into()
}
