//! The redaction modules against cases recorded from them
//! (`fixtures/sb-log/record-redaction.ts`).

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::sync::Arc;

use common::{args, check, list, packed_cases, string, utf8};
use sb_js::json::Value;
use sb_js::jsre::RegExp;
use sb_js::{JsError, JsString};
use sb_log::api_key_redaction::{
    redact_secrets_in_file_text, redact_secrets_in_file_text_js, redact_sensitive_text,
    redact_sensitive_text_js,
};
use sb_log::secret_patterns::{self as patterns, Redaction, SecretPattern};
use sb_log::secret_sanitizer::{self as sanitizer, SanitizeOptions, SecretSanitizer};
use sb_replay::{Case, Outcome, to_number};

thread_local! {
    static EVENTS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// The value a call returns and the sanitization events it fired.
fn counted(call: impl FnOnce() -> Result<Value, JsError>) -> Result<Value, JsError> {
    EVENTS.with_borrow_mut(Vec::clear);
    let value = call()?;
    let events = EVENTS.with_borrow(|e| e.iter().map(|n| Value::from(*n as f64)).collect());
    Ok(list([value, Value::Array(events)]))
}

fn options(spec: &Value) -> SanitizeOptions {
    let names = |v: &Value| v.as_array().unwrap().iter().map(utf8).collect::<Vec<_>>();
    let additional = spec
        .get("additionalPatterns")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .map(|p| {
            let field = |name: &str| utf8(p.get(name).unwrap());
            SecretPattern {
                name: field("name"),
                pattern: RegExp::from_str(&field("source"), &field("flags")).unwrap(),
                // The recording's function: `m.toUpperCase() + "$&"`.
                redaction: if field("redaction") == "fn" {
                    Redaction::Function(Arc::new(shout))
                } else {
                    Redaction::template(&field("redaction"))
                },
            }
        })
        .collect();
    SanitizeOptions {
        additional_patterns: additional,
        exclude_patterns: spec.get("excludePatterns").map(names).unwrap_or_default(),
        max_length: spec.get("maxLength").map(to_number),
        debug: false,
    }
}

/// `m.toUpperCase() + "$&"`: half of a surrogate pair, which a pattern without `u` can match,
/// stays as it is.
fn shout(found: &[u16]) -> Vec<u16> {
    let mut out = Vec::new();
    for unit in char::decode_utf16(found.iter().copied()) {
        match unit {
            Ok(c) => {
                for upper in c.to_uppercase() {
                    out.extend_from_slice(upper.encode_utf16(&mut [0; 2]));
                }
            }
            Err(lone) => out.push(lone.unpaired_surrogate()),
        }
    }
    out.extend("$&".encode_utf16());
    out
}

fn apply(content: &JsString, max: f64) -> Result<Value, JsError> {
    patterns::apply_secret_patterns(content, patterns::default_secret_patterns(), max)
        .map(|r| r.to_value())
}

fn api_key(text: &JsString) -> Result<[Value; 2], JsError> {
    // Well-formed text goes through the `&str` entry points, as most callers' will.
    Ok(match text.to_utf8() {
        Some(t) => [
            redact_sensitive_text(&t)?.into(),
            redact_secrets_in_file_text(&t)?.into(),
        ],
        None => [
            redact_sensitive_text_js(text)?.into(),
            redact_secrets_in_file_text_js(text)?.into(),
        ],
    })
}

fn report(sanitizer: &SecretSanitizer, texts: &Value, context: &Value) -> Value {
    let results: Vec<_> = texts
        .as_array()
        .unwrap()
        .iter()
        .map(|t| sanitizer.sanitize(string(t)).unwrap())
        .collect();
    sanitizer::create_sanitization_report(&results, &utf8(context))
}

fn run(case: &Case) -> Result<Value, JsError> {
    let a = args(case);
    Ok(match case.op.as_str() {
        "table" => Value::Array(
            patterns::default_secret_patterns()
                .iter()
                .map(|p| {
                    let redaction = match &p.redaction {
                        Redaction::Template(t) => String::from_utf16(t).unwrap(),
                        Redaction::Function(_) => "(function)".to_owned(),
                    };
                    list([
                        p.name.as_str().into(),
                        JsString::from_units(p.pattern.source()).into(),
                        p.pattern.flags().into(),
                        redaction.into(),
                    ])
                })
                .collect(),
        ),
        "apply" => apply(&string(&a[0]), to_number(&a[1]))?,
        "entries" => {
            let text = string(&a[0]);
            let well_formed = text.to_utf8();
            let redact = || -> Result<Value, JsError> {
                Ok(match &well_formed {
                    Some(t) => patterns::redact_secrets(t)?.into(),
                    None => patterns::redact_secrets_js(&text)?.into(),
                })
            };
            list([
                counted(redact)?,
                counted(|| patterns::sanitize_secrets(text.clone()).map(Value::from))?,
                counted(|| patterns::sanitize_secrets_quiet(text.clone()).map(Value::from))?,
                counted(|| patterns::sanitize_secrets(text.clone()).map(Value::from))?,
                counted(|| sanitizer::sanitize_error(text.clone()).map(Value::from))?,
                sanitizer::has_secrets(text.clone())?.into(),
            ])
        }
        "apikey" => list(api_key(&string(&a[0]))?),
        "huge" => {
            let mut content = string(&a[0]);
            let fill = string(&a[1]);
            for _ in 0..to_number(&a[2]) as usize {
                content.push(&fill);
            }
            apply(&content, 100.0)?
        }
        "sanitizer" => {
            let s = SecretSanitizer::new(options(&a[0]));
            let text = string(&a[1]);
            list([
                s.sanitize(text.clone()).unwrap().to_value(),
                s.contains_secrets(text)?.into(),
                s.get_active_patterns()
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
                    .into(),
            ])
        }
        "with" => counted(|| {
            Ok(
                sanitizer::sanitize_secrets_with(string(&a[1]), options(&a[0]))
                    .unwrap()
                    .into(),
            )
        })?,
        "report" => report(&SecretSanitizer::default(), &a[0], &a[1]),
        "reportWith" => report(&SecretSanitizer::new(options(&a[0])), &a[1], &a[2]),
        "applyWith" => patterns::apply_secret_patterns(
            &string(&a[1]),
            &options(&a[0]).additional_patterns,
            to_number(&a[2]),
        )?
        .to_value(),
        "stringify" => stringified(&undefined_back(&a[0]))?,
        "depth" => {
            let array = a[0] == Value::from("array");
            let mut value = Value::from("x");
            for _ in 0..a[1].as_number().unwrap() as usize {
                value = if array {
                    Value::Array(vec![value])
                } else {
                    Value::Object([("next", value)].into_iter().collect())
                };
            }
            let said = |walked: Result<Value, JsError>| match walked {
                Ok(_) => Value::from("ok"),
                Err(e) => format!("{:?}: {}", e.kind, e.message).into(),
            };
            list([
                said(patterns::redact_secrets_deep(&value)),
                said(sanitizer::sanitize_secrets_deep(&value)),
            ])
        }
        "deep" => {
            let value = &a[0];
            // The fixture writes `undefined` as `$js`.
            let value = undefined_back(value);
            list([
                counted(|| patterns::redact_secrets_deep(&value))?,
                counted(|| stringified(&value))?,
                counted(|| sanitizer::sanitize_secrets_deep(&value))?,
            ])
        }
        "random" => {
            let text = string(&a[0]);
            let [sensitive, file] = api_key(&text)?;
            list([apply(&text, 120.0)?, sensitive, file])
        }
        other => panic!("unknown op {other}"),
    })
}

fn stringified(value: &Value) -> Result<Value, JsError> {
    Ok(patterns::stringify_redacted(value)?.map_or(Value::Undefined, Value::from))
}

fn undefined_back(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(undefined_back).collect()),
        Value::Object(o)
            if o.get("$js")
                .and_then(Value::as_str)
                .is_some_and(|s| *s == "undefined") =>
        {
            Value::Undefined
        }
        Value::Object(o)
            if o.get("$js")
                .and_then(Value::as_str)
                .is_some_and(|s| *s == "-0") =>
        {
            Value::Number(-0.0)
        }
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), undefined_back(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Where a greedy run passes about 5.6 million units, V8 runs out of backtracking stack and the
/// original throws; the engine here needs no stack for these loops and redacts. Every other case
/// is compared as recorded.
fn declared_differences(mut cases: Vec<Case>) -> Vec<Case> {
    let too_deep = Outcome::error("RangeError", "Maximum call stack size exceeded");
    let mut seen = 0;
    let discord = format!("N{}a\n... (truncated)", "a1".repeat(49));
    for case in &mut cases {
        let marker = match case.name.as_str() {
            "huge openai" => "[REDACTED_OPENAI_KEY]",
            // No dot follows, so there is nothing to find: the text is only cut.
            "huge discord" => &discord,
            _ => continue,
        };
        assert_eq!(
            case.expect, too_deep,
            "{}: the original no longer throws",
            case.name
        );
        let a = args(case);
        let mut content = string(&a[0]);
        let fill = string(&a[1]);
        for _ in 0..to_number(&a[2]) as usize {
            content.push(&fill);
        }
        let result = apply(&content, 100.0).unwrap();
        let text = result.get("content").cloned().map(|v| string(&v));
        assert!(
            text.as_ref().is_some_and(|t| *t == *marker),
            "{}: {text:?}",
            case.name
        );
        case.expect = Outcome::Ok(result);
        seen += 1;
    }
    assert_eq!(seen, 2);
    cases
}

#[test]
fn redacts_what_the_original_redacts() {
    patterns::set_sanitization_callback(Some(Arc::new(|n| {
        EVENTS.with_borrow_mut(|e| e.push(n));
    })));
    let cases = packed_cases("redaction.json");
    assert_eq!(cases.len(), 3362);
    let cases = declared_differences(cases);
    check(&cases, |case| match run(case) {
        Ok(value) => Outcome::Ok(value),
        Err(e) => e.into(),
    });
}
