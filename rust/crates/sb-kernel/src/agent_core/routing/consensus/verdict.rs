//! What a reviewer's reply says: the shape asked for, and the reading of it. It fails closed.

use sb_contracts::agents::providers::provider_interface::ResponseSchema;
use sb_js::json::{Object, Value, parse_js};
use sb_js::{JsString, to_lower_case, trim, trim_units};

/// The shape requested from a reviewer that supports constrained decoding. The keys are the
/// ones the reading below looks for, so a schema-capable provider and a prose-only one meet the
/// same parser.
pub(super) fn verdict_schema() -> ResponseSchema {
    let property = |r#type: &str, description: &str| {
        object([("type", r#type.into()), ("description", description.into())])
    };
    let properties = object([
        (
            "approved",
            Value::Object(property(
                "boolean",
                "true if the work under review is correct",
            )),
        ),
        (
            "reason",
            Value::Object(property(
                "string",
                "one or two sentences justifying the verdict",
            )),
        ),
    ]);
    ResponseSchema {
        name: "consensus_verdict".to_owned(),
        schema: object([
            ("type", "object".into()),
            ("properties", Value::Object(properties)),
            (
                "required",
                Value::Array(vec!["approved".into(), "reason".into()]),
            ),
            ("additionalProperties", Value::Bool(false)),
        ]),
    }
}

fn object<const N: usize>(members: [(&str, Value); N]) -> Object {
    let mut object = Object::new();
    for (key, value) in members {
        object.insert(key, value);
    }
    object
}

const FENCE: [u16; 3] = [b'`' as u16; 3];

/// Strips markdown code fences so a fenced JSON verdict still parses: first
/// `/```[a-zA-Z]*\n?/g`, then `/```/g`.
fn strip_code_fences(text: &[u16]) -> Vec<u16> {
    let mut opened = Vec::with_capacity(text.len());
    let mut i = 0;
    while let Some(&unit) = text.get(i) {
        if text.get(i..i + 3) != Some(&FENCE) {
            opened.push(unit);
            i += 1;
            continue;
        }
        i += 3;
        while text
            .get(i)
            .is_some_and(|&u| u8::try_from(u).is_ok_and(|b| b.is_ascii_alphabetic()))
        {
            i += 1;
        }
        if text.get(i) == Some(&u16::from(b'\n')) {
            i += 1;
        }
    }
    let mut stripped = Vec::with_capacity(opened.len());
    let mut i = 0;
    while let Some(&unit) = opened.get(i) {
        if opened.get(i..i + 3) == Some(&FENCE) {
            i += 3;
        } else {
            stripped.push(unit);
            i += 1;
        }
    }
    stripped
}

/// The index of the brace that closes the object opening at `start`, minding strings and
/// escapes.
fn closing_brace(text: &[u16], start: usize) -> Option<usize> {
    let mut depth = 0i64;
    let mut in_string = false;
    let mut escaped = false;
    for (j, &unit) in text.iter().enumerate().skip(start) {
        if escaped {
            escaped = false;
        } else if unit == u16::from(b'\\') {
            escaped = true;
        } else if unit == u16::from(b'"') {
            in_string = !in_string;
        } else if in_string {
        } else if unit == u16::from(b'{') {
            depth += 1;
        } else if unit == u16::from(b'}') {
            depth -= 1;
            if depth == 0 {
                return Some(j);
            }
        }
    }
    None
}

struct JsonVerdict {
    verdict: Option<bool>,
    saw_object: bool,
}

/// The verdict carried by the first of `keys` found on a top-level object. An object that parses
/// is skipped past, never descended into; two that disagree, or a value that is no verdict, are a
/// rejection.
fn extract_json_verdict(text: &[u16], keys: &[&str]) -> JsonVerdict {
    let rejected = JsonVerdict {
        verdict: Some(false),
        saw_object: true,
    };
    let mut verdict = None;
    let mut saw_object = false;
    let mut i = 0;
    while let Some(&unit) = text.get(i) {
        let end = (unit == u16::from(b'{'))
            .then(|| closing_brace(text, i))
            .flatten();
        let parsed = end.and_then(|end| {
            let slice = JsString::from_units(text.get(i..=end)?.to_vec());
            Some((end, parse_js(&slice).ok()?))
        });
        // It opened with a brace, so what parses is an object.
        let Some((end, Value::Object(ref parsed))) = parsed else {
            i += 1;
            continue;
        };
        saw_object = true;
        if let Some(found) = keys.iter().find_map(|&key| parsed.get(key)) {
            match boolean_verdict(found) {
                Some(value) if verdict.is_none_or(|seen| seen == value) => verdict = Some(value),
                _ => return rejected,
            }
        }
        i = end + 1;
    }
    JsonVerdict {
        verdict,
        saw_object,
    }
}

/// A boolean, or exactly "true"/"false" in any case; anything else is no verdict.
fn boolean_verdict(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(value) => Some(*value),
        Value::String(text) => match to_lower_case(trim(&text.to_string_lossy())).as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

const REJECTING: [&str; 7] = [
    "not approved",
    "reject",
    "disagree",
    "do not agree",
    "don't agree",
    "not correct",
    "incorrect",
];

pub(super) fn parse_approval(text: &JsString) -> bool {
    if text.is_empty() {
        return false;
    }
    let stripped = strip_code_fences(text.units());
    let cleaned = trim_units(&stripped);

    let found = extract_json_verdict(cleaned, &["approved", "agreed"]);
    if let Some(verdict) = found.verdict {
        return verdict;
    }
    // Parseable JSON with no verdict key is ambiguous.
    if found.saw_object {
        return false;
    }

    // No JSON at all: keywords in the prose, negatives first. "correct" is no positive
    // keyword, since "incorrect" holds it.
    let lower = to_lower_case(&String::from_utf16_lossy(cleaned));
    if REJECTING.iter().any(|word| lower.contains(word)) {
        return false;
    }
    lower.contains("approved") || lower.contains("agree")
}
