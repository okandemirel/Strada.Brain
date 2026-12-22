//! The regex oracle: every literal of the app's TypeScript, run by Node and by the vendored
//! engine on the same inputs (`fixtures/sb-js/record-regex.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use sb_js::json::Value;
use sb_js::{JsString, Regex, jsre};
use sb_replay::{Case, Outcome, load, replay};

/// A run of twelve characters a token could be made of, or the header of a key.
static TOKEN_RUN: LazyLock<Vec<u16>> =
    LazyLock::new(|| "[A-Za-z0-9_+/=.-]{12}|-----BEGIN".encode_utf16().collect());

/// The recording script's `kept`: long token-like text is stored in pieces of four units.
fn kept(units: &[u16]) -> Value {
    let mut run = jsre::RegExp::new(&TOKEN_RUN, "").unwrap();
    if !run.test(units) {
        return Value::String(JsString::from_units(units.to_vec()));
    }
    Value::Array(
        units
            .chunks(4)
            .map(|c| Value::String(JsString::from_units(c.to_vec())))
            .collect(),
    )
}

fn joined(value: &Value) -> Vec<u16> {
    match value {
        Value::Array(parts) => parts.iter().flat_map(joined).collect(),
        other => other.as_str().unwrap().units().to_vec(),
    }
}

fn maybe(units: Option<&[u16]>) -> Value {
    units.map_or(Value::Null, kept)
}

fn number(n: usize) -> Value {
    Value::Number(n as f64)
}

fn observe(compiled: &jsre::RegExp, input: &[u16]) -> Result<Value, sb_js::JsError> {
    let fresh = || compiled.clone();
    let mut re = fresh();
    let found = re.try_exec(input)?;
    let mut out = vec![("last", number(re.last_index))];
    let Some(m) = found else {
        return Ok(Value::Object(out.into_iter().collect()));
    };
    out.push(("at", number(m.index)));
    let groups = (0..=re.capture_count())
        .map(|i| maybe(m.group(input, i)))
        .collect();
    out.push(("groups", Value::Array(groups)));
    if !re.group_names().is_empty() {
        let named = re
            .group_names()
            .iter()
            .map(|(name, _)| {
                let name_value = Value::String(JsString::from_units(name.clone()));
                Value::Array(vec![name_value, maybe(m.named_group(input, name))])
            })
            .collect();
        out.push(("named", Value::Array(named)));
    }
    if re.global() {
        let all = jsre::match_all(input, &fresh())?
            .iter()
            .map(|m| Value::Array(vec![number(m.index), kept(m.as_slice(input))]))
            .collect();
        out.push(("all", Value::Array(all)));
    }
    let template: Vec<u16> = "<$&|$1|$2|$$>".encode_utf16().collect();
    let replaced = jsre::try_replace(input, &mut fresh(), &template)?;
    out.push(("replaced", kept(&replaced)));
    let split = jsre::try_split(input, &fresh(), None)?
        .iter()
        .map(|part| maybe(part.as_deref()))
        .collect();
    out.push(("split", Value::Array(split)));
    Ok(Value::Object(out.into_iter().collect()))
}

#[test]
fn every_regex_literal_of_the_app_behaves_as_in_node() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/regex.json");
    let cases = load(&fixture).unwrap();
    assert!(cases.len() > 3000, "only {} literals recorded", cases.len());
    let mut engine = Duration::ZERO;
    let mut runs = 0;
    let report = replay(&cases, |case: &Case| {
        let text = |key: &str| case.input.get(key).unwrap().as_str().unwrap().clone();
        let inputs: Vec<Vec<u16>> = case
            .input
            .get("inputs")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(joined)
            .collect();
        runs += inputs.len();
        let start = Instant::now();
        let results: Result<Vec<Value>, _> =
            jsre::RegExp::new(text("source").units(), &text("flags").to_string_lossy())
                .and_then(|re| inputs.iter().map(|i| observe(&re, i)).collect());
        engine += start.elapsed();
        match results {
            Ok(results) => Outcome::Ok(Value::Array(results)),
            Err(e) => e.into(),
        }
    });
    println!("{report}");
    println!(
        "regex oracle: {} literals, {runs} inputs, {engine:?} in the engine",
        cases.len()
    );
    assert!(report.failed == 0, "{report}");
}

/// The wrapper ports use agrees with the engine it wraps, on the same literals.
#[test]
fn the_wrapper_finds_what_the_engine_finds() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/regex.json");
    for case in load(&fixture).unwrap() {
        let text = |key: &str| {
            case.input
                .get(key)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string_lossy()
        };
        let mut wrapper = Regex::new(&text("source"), &text("flags")).unwrap();
        let inputs = case.input.get("inputs").and_then(Value::as_array).unwrap();
        let Outcome::Ok(Value::Array(expected)) = &case.expect else {
            panic!("{}: no results", case.name);
        };
        for (input, want) in inputs.iter().zip(expected) {
            // A lone surrogate cannot be given to a `&str`.
            let Ok(input) = String::from_utf16(&joined(input)) else {
                continue;
            };
            wrapper.set_last_index(0);
            let found = wrapper.exec(&input).unwrap();
            let at = found.map(|c| c.index as f64);
            assert_eq!(
                at,
                want.get("at").and_then(Value::as_number),
                "{}",
                case.name
            );
        }
    }
}
