//! The wire side of Playwright: values in and out of an evaluation, and errors as the JS client
//! words them.

use std::collections::HashMap;

use playwright_rs::Error;
use sb_contracts::AppError;
use sb_js::DepthGuard;
use sb_js::json::Value;
use serde_json::{Value as Json, json};

use crate::agents::tools::browser_automation::JsValue;

const MAX_DEPTH: usize = 2_000;

/// What `JSON.stringify` puts on the wire of a protocol message.
pub(super) fn to_wire(value: &Value) -> Json {
    sb_js::json::stringify(value)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Json::Null)
}

/// `typeof value` as the protocol validator names what it got.
pub(super) fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Undefined => "undefined",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Null | Value::Array(_) | Value::Object(_) => "object",
    }
}

/// `{ value, handles }` of `serializeArgument`.
pub(super) fn argument(value: &Value) -> Json {
    let mut next = 0;
    json!({ "value": serialize(value, &mut next, 0), "handles": [] })
}

fn serialize(value: &Value, next: &mut u32, depth: usize) -> Json {
    match value {
        Value::Undefined => json!({ "v": "undefined" }),
        Value::Null => json!({ "v": "null" }),
        Value::Bool(b) => json!({ "b": b }),
        Value::Number(n) if n.is_nan() => json!({ "v": "NaN" }),
        Value::Number(n) if n.is_infinite() => {
            json!({ "v": if *n > 0.0 { "Infinity" } else { "-Infinity" } })
        }
        Value::Number(n) if *n == 0.0 && n.is_sign_negative() => json!({ "v": "-0" }),
        Value::Number(n) => json!({ "n": n }),
        Value::String(s) => json!({ "s": s.to_string_lossy() }),
        Value::Array(_) | Value::Object(_) if depth >= MAX_DEPTH => json!({ "v": "null" }),
        Value::Array(items) => {
            *next += 1;
            let id = *next;
            let items: Vec<Json> = items
                .iter()
                .map(|item| serialize(item, next, depth + 1))
                .collect();
            json!({ "a": items, "id": id })
        }
        Value::Object(object) => {
            *next += 1;
            let id = *next;
            let entries: Vec<Json> = object
                .iter()
                .map(|(k, v)| json!({ "k": k.to_string_lossy(), "v": serialize(v, next, depth + 1) }))
                .collect();
            json!({ "o": entries, "id": id })
        }
    }
}

/// `parseSerializedValue`.
pub(super) fn parse_value(wire: &Json) -> Result<JsValue, AppError> {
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
    wire: &Json,
    refs: &mut HashMap<u64, Option<JsValue>>,
    path: &mut Vec<Level>,
    guard: &mut DepthGuard,
) -> Result<JsValue, AppError> {
    let text = |name: &str| wire.get(name).and_then(Json::as_str);
    if let Some(special) = text("v") {
        return Ok(match special {
            "null" => JsValue::Null,
            "NaN" => JsValue::Number(f64::NAN),
            "Infinity" => JsValue::Number(f64::INFINITY),
            "-Infinity" => JsValue::Number(f64::NEG_INFINITY),
            "-0" => JsValue::Number(-0.0),
            _ => JsValue::Undefined,
        });
    }
    if let Some(n) = wire.get("n").and_then(Json::as_f64) {
        return Ok(JsValue::Number(n));
    }
    if let Some(b) = wire.get("b").and_then(Json::as_bool) {
        return Ok(JsValue::Bool(b));
    }
    if let Some(s) = text("s") {
        return Ok(JsValue::String(s.into()));
    }
    if let Some(d) = text("d") {
        return Ok(JsValue::Date(Some(d.to_owned())));
    }
    if let Some(u) = text("u") {
        return Ok(JsValue::Url(u.to_owned()));
    }
    if let Some(digits) = text("bi") {
        return Ok(JsValue::BigInt(digits.to_owned()));
    }
    if wire.get("r").is_some() {
        return Ok(JsValue::RegExp);
    }
    if let Some(error) = wire.get("e") {
        let name = error.get("n").and_then(Json::as_str).unwrap_or_default();
        return Ok(JsValue::Error(name.to_owned()));
    }
    if let Some(id) = wire.get("ref").and_then(Json::as_u64) {
        return Ok(match refs.get(&id) {
            Some(Some(value)) => value.clone(),
            _ => JsValue::Circular(circle(path, id)),
        });
    }
    let id = wire.get("id").and_then(Json::as_u64);
    if let Some(id) = id {
        refs.insert(id, None);
    }
    let deep = |e: sb_js::JsError| AppError::new(e.to_string());
    let built = if let Some(items) = wire.get("a").and_then(Json::as_array) {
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
    } else if let Some(entries) = wire.get("o").and_then(Json::as_array) {
        let mut out = Vec::new();
        let level = enter(path, id, "Object");
        for entry in entries {
            let key = entry.get("k").and_then(Json::as_str).unwrap_or_default();
            member(path, level, || format!("property '{key}'"));
            let value = entry.get("v").unwrap_or(&Json::Null);
            let value = guard
                .enter(|guard| parse(value, refs, path, guard))
                .map_err(deep)??;
            out.push((key.into(), value));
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

/// The error of a call, as the JS client throws it: `<apiName>: <message><call log>`. The call
/// log is put into the message by the relay, since the library drops it.
pub(super) fn api_error(api: &str, error: Error) -> AppError {
    let (name, message) = match error {
        Error::Timeout(text) => ("TimeoutError", without_stack(text)),
        Error::ProtocolError(text) => ("Error", without_stack(text)),
        Error::BrowserNotInstalled { message, .. } => ("Error", message),
        other => ("Error", other.to_string()),
    };
    let mut error = AppError::new(format!("{api}: {message}"));
    error.name = name.to_owned();
    error
}

/// The library appends ` \n <stack>` to what the server said.
fn without_stack(text: String) -> String {
    match text.rsplit_once(" \n ") {
        Some((message, _)) => message.to_owned(),
        None => text,
    }
}

/// `validator: <name>: expected <what>, got <typeof>`.
pub(super) fn invalid(api: &str, name: &str, expected: &str, got: &Value) -> AppError {
    AppError::new(format!(
        "{api}: {name}: expected {expected}, got {}",
        type_name(got)
    ))
}

/// Appends the call log of an error response to its message, where the client appends it.
pub(super) fn with_call_log(mut message: Json) -> Json {
    let log: Vec<&str> = message
        .get("log")
        .and_then(Json::as_array)
        .map(|lines| lines.iter().filter_map(Json::as_str).collect())
        .unwrap_or_default();
    if log.iter().all(|line| line.is_empty()) {
        return message;
    }
    let colors = std::env::var_os("FORCE_COLOR").is_none_or(|v| v != "0");
    let tail = format!("\nCall log:\n{}\n", dim(&log.join("\n"), colors));
    if let Some(Json::String(text)) = message.pointer_mut("/error/error/message") {
        text.push_str(&tail);
    }
    message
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
pub(super) fn all_headers(headers: &[Json]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for header in headers {
        let field = |name: &str| header.get(name).and_then(Json::as_str).unwrap_or_default();
        let name = sb_js::to_lower_case(field("name"));
        let value = field("value");
        match out.iter_mut().find(|(n, _)| *n == name) {
            Some((_, held)) => {
                held.push_str(match name.as_str() {
                    "cookie" => "; ",
                    "set-cookie" => "\n",
                    _ => ", ",
                });
                held.push_str(value);
            }
            None => out.push((name, value.to_owned())),
        }
    }
    out
}
