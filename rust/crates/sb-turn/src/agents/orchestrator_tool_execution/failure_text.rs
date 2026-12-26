//! What a failing tool result says, for the log line: `firstMeaningfulLine` and
//! `failureTarget`.

use sb_js::json::{Value, parse_js};
use sb_js::jsre::{MatchResult, RegExp, try_match};
use sb_js::number::number_to_string;
use sb_js::{JsError, JsString, trim_units};

use crate::re::{compile, fixed, units};

fixed!(
    DETAIL_HEADINGS,
    r"^(problems?|errors?|failed|failures?):$",
    "i"
);
fixed!(FAILED_OPERATION, r#""success"\s*:\s*false"#, "");
fixed!(FAILED_OPERATIONS, r#""success"\s*:\s*false"#, "gu");
fixed!(SUCCEEDED_OPERATIONS, r#""success"\s*:\s*true"#, "gu");
fixed!(
    BATCH_REASON,
    r#""(?:error|message|reason)"\s*:\s*"((?:[^"\\]|\\.){1,200})""#,
    ""
);
fixed!(STATUS_TEXT, r#""status"\s*:\s*"([^"]+)""#, "");
fixed!(LOOKS_LIKE_JSON, r#""[A-Za-z_][\w]*"\s*:"#, "");

/// Fields a JSON tool result uses to say what went wrong, in order of directness.
const JSON_REASON_KEYS: [&str; 5] = ["error", "reason", "message", "detail", "summary"];

fn trimmed(text: &[u16]) -> JsString {
    JsString::from_units(trim_units(text).to_vec())
}

fn joined(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

fn head(text: &JsString) -> JsString {
    text.slice(0, Some(300))
}

/// The headline of a result and, where the tool lists its problems under a heading, the first of
/// them.
///
/// # Errors
///
/// The `RangeError` of an expression that runs out of stack.
pub fn first_meaningful_line(content: &JsString) -> Result<JsString, JsError> {
    if let Some(from_json) = json_failure_summary(content)?
        && !from_json.is_empty()
    {
        return Ok(head(&from_json));
    }

    let lines: Vec<&[u16]> = content
        .units()
        .split(|unit| *unit == u16::from(b'\n'))
        .map(trim_units)
        .collect();
    let headline = lines.iter().copied().find(|l| !l.is_empty()).unwrap_or(&[]);

    let mut detail = None;
    let mut re = DETAIL_HEADINGS.clone();
    for (at, line) in lines.iter().enumerate() {
        if re.try_test(line)? {
            detail = lines[at + 1..].iter().copied().find(|l| !l.is_empty());
            break;
        }
    }

    Ok(head(&match detail {
        Some(detail) => joined(&[headline, &units(" "), detail]),
        None => JsString::from_units(headline.to_vec()),
    }))
}

/// The failure a JSON result describes, or nothing when it is not JSON.
fn json_failure_summary(content: &JsString) -> Result<Option<JsString>, JsError> {
    let text = trimmed(content.units());
    if !matches!(text.units().first(), Some(&u) if u == u16::from(b'{') || u == u16::from(b'[')) {
        return Ok(None);
    }

    let Ok(parsed) = parse_js(&text) else {
        // A document too long to arrive whole still carries its reason near the front.
        return reason_from_unparsed_json(&text);
    };

    // In priority order, not in the order the document lists them.
    if let Some(at_root) = reason_key_in(&parsed) {
        return Ok(Some(at_root));
    }
    // A verdict document states its outcome at the top.
    if let Some(verdict) = verdict_summary(&parsed) {
        return Ok(Some(verdict));
    }
    // Breadth-first for the rest.
    let mut level = children_of(&parsed);
    let mut depth = 1;
    while depth <= 4 && !level.is_empty() {
        for node in &level {
            if let Some(found) = reason_key_in(node) {
                return Ok(Some(found));
            }
        }
        level = level.into_iter().flat_map(children_of).collect();
        depth += 1;
    }
    Ok(None)
}

fn non_blank(value: Option<&Value>) -> Option<JsString> {
    let text = trimmed(value?.as_str()?.units());
    (!text.is_empty()).then_some(text)
}

fn labelled(label: &str, text: &JsString) -> JsString {
    joined(&[&units(label), &units(": "), text.units()])
}

fn reason_key_in(node: &Value) -> Option<JsString> {
    let record = node.as_object()?;
    JSON_REASON_KEYS
        .iter()
        .find_map(|key| non_blank(record.get(*key)).map(|value| labelled(key, &value)))
}

fn children_of(node: &Value) -> Vec<&Value> {
    let values: Vec<&Value> = match node {
        Value::Array(items) => items.iter().collect(),
        Value::Object(object) => object.iter().map(|(_, value)| value).collect(),
        _ => Vec::new(),
    };
    values
        .into_iter()
        .flat_map(|value| match value {
            Value::Array(items) => items.iter().collect(),
            _ => vec![value],
        })
        .collect()
}

/// "status: failed (compileIssues=4)": the counts are the reason.
fn verdict_summary(parsed: &Value) -> Option<JsString> {
    let root = parsed.as_object()?;
    let status = non_blank(root.get("status"))?;

    let mut counts: Vec<Vec<u16>> = Vec::new();
    if let Some(summary) = root.get("summary").and_then(Value::as_object) {
        for (key, value) in summary.iter() {
            // Zero findings and absent findings are not the reason anything failed.
            let said = match value {
                Value::Number(n) if *n != 0.0 => number_to_string(*n),
                Value::Bool(false) => "false".to_owned(),
                _ => continue,
            };
            counts.push([key.units(), &units("="), &units(&said)].concat());
        }
    }

    let mut out = units("status: ");
    out.extend_from_slice(status.units());
    if !counts.is_empty() {
        out.extend(units(" ("));
        out.extend(counts.join(&units(", ")[..]));
        out.extend(units(")"));
    }
    Some(JsString::from_units(out))
}

fn count(re: &RegExp, text: &[u16]) -> Result<usize, JsError> {
    Ok(
        try_match(text, &mut re.clone())?.map_or(0, |found| match found {
            MatchResult::All(all) => all.len(),
            MatchResult::Single(_) => 1,
        }),
    )
}

/// The first capture of the first match.
fn capture(re: &RegExp, text: &[u16]) -> Result<Option<Vec<u16>>, JsError> {
    Ok(re.clone().try_exec(text)?.and_then(|found| {
        let (from, to) = found.captures.get(1).copied().flatten()?;
        Some(text[from..to].to_vec())
    }))
}

/// What a truncated batch result can still say: how many operations failed, and the first reason.
fn batch_failure_summary(text: &[u16]) -> Result<Option<JsString>, JsError> {
    let Some(first) = FAILED_OPERATION.clone().try_exec(text)? else {
        return Ok(None);
    };
    let failures = count(&FAILED_OPERATIONS, text)?;
    let total = failures + count(&SUCCEEDED_OPERATIONS, text)?;
    let reason = capture(&BATCH_REASON, &text[first.index..])?;
    let mut out = units(&format!("{failures} of {total} operation(s) failed"));
    if let Some(reason) = reason.filter(|r| !r.is_empty()) {
        out.extend(units(": "));
        out.extend(reason);
    }
    Ok(Some(JsString::from_units(out)))
}

fn reason_from_unparsed_json(text: &JsString) -> Result<Option<JsString>, JsError> {
    let text = text.units();
    // Before the single-reason scan: a batch states no reason of its own.
    if let Some(batch) = batch_failure_summary(text)? {
        return Ok(Some(batch));
    }

    for key in JSON_REASON_KEYS {
        let re = compile(&format!(r#""{key}"\s*:\s*"((?:[^"\\]|\\.)*)""#), "");
        if let Some(value) = capture(&re, text)? {
            let value = trimmed(&value);
            if !value.is_empty() {
                return Ok(Some(labelled(key, &head(&value))));
            }
        }
    }
    if let Some(status) = capture(&STATUS_TEXT, text)? {
        return Ok(Some(joined(&[
            &units("status: "),
            &status,
            &units(" (result truncated)"),
        ])));
    }

    // Text that merely starts with a brace is text, not a broken document.
    Ok(LOOKS_LIKE_JSON
        .clone()
        .try_test(text)?
        .then(|| JsString::from("unreadable result")))
}

/// Keys that identify what a call was aimed at.
const TARGET_KEYS: [&str; 11] = [
    "path",
    "file_path",
    "filePath",
    "directory",
    "dir",
    "scenePath",
    "pattern",
    "command",
    "testFilter",
    "query",
    "productId",
];

/// What the call was aimed at, when the input says.
pub fn failure_target(input: &sb_js::json::Object) -> Option<JsString> {
    TARGET_KEYS
        .iter()
        .find_map(|key| non_blank(input.get(*key)))
        .map(|value| value.slice(0, Some(160)))
}
