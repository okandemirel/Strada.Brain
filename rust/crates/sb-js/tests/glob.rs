//! `sb_js::glob` against `braceExpand`, `Minimatch` and `picomatch`
//! (`fixtures/sb-js/record-glob.ts`).

use std::path::Path;

use sb_js::ErrorKind;
use sb_js::glob::{Minimatch, Options, Part, Picomatch, Platform, brace_expand};
use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay, object};

fn text(value: &Value) -> String {
    value
        .as_str()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn texts(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap_or_default()
        .iter()
        .map(text)
        .collect()
}

fn flag(set: &Value, key: &str) -> bool {
    set.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn options(set: &Value) -> Options {
    Options {
        nobrace: flag(set, "nobrace"),
        nocase: flag(set, "nocase"),
        dot: flag(set, "dot"),
        nocase_magic_only: flag(set, "nocaseMagicOnly"),
        optimization_level: if set.get("optimizationLevel").and_then(Value::as_number) == Some(2.0)
        {
            2
        } else {
            0
        },
        platform: match set.get("platform").map(text).as_deref() {
            Some("darwin") => Platform::Darwin,
            Some("win32") => Platform::Win32,
            _ => Platform::Linux,
        },
    }
}

fn compiled(part: &Part) -> Value {
    match part {
        Part::GlobStar => Value::Null,
        Part::Literal(s) => s.as_str().into(),
        Part::Magic(magic) => object([
            ("re", magic.source().into()),
            ("flags", magic.flags().into()),
        ]),
    }
}

fn named(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::SyntaxError => "SyntaxError",
        ErrorKind::TypeError => "TypeError",
        ErrorKind::RangeError => "RangeError",
    }
}

fn booleans(list: impl Iterator<Item = bool>) -> Value {
    Value::Array(list.map(Value::from).collect())
}

fn run(case: &Case) -> Outcome {
    let args = case.input.as_array().unwrap_or_default();
    match (case.op.as_str(), args) {
        ("brace", [pattern, max]) => {
            let max = max.as_number().map(|m| m as usize);
            let out = brace_expand(&text(pattern), max);
            Outcome::Ok(Value::Array(out.into_iter().map(Value::from).collect()))
        }
        ("match", [pattern, set, paths]) => match Minimatch::new(&text(pattern), options(set)) {
            Ok(matcher) => {
                let set = matcher
                    .set()
                    .iter()
                    .map(|parts| Value::Array(parts.iter().map(compiled).collect()))
                    .collect();
                let matches = booleans(texts(paths).iter().map(|p| matcher.matches(p)));
                Outcome::Ok(object([("set", Value::Array(set)), ("matches", matches)]))
            }
            Err(error) => Outcome::error(named(error.kind), error.message),
        },
        ("pico", [pattern, kind, paths]) => {
            let (dot, windows) = match text(kind).as_str() {
                "plain" => (false, false),
                "dot" => (true, false),
                _ => (true, true),
            };
            match Picomatch::new(&text(pattern), dot, windows) {
                Ok(matcher) => {
                    let matches = texts(paths)
                        .iter()
                        .map(|p| matcher.matches(p))
                        .collect::<Result<Vec<bool>, _>>();
                    match matches {
                        Ok(matches) => Outcome::Ok(object([
                            ("source", matcher.source().into()),
                            ("matches", booleans(matches.into_iter())),
                        ])),
                        Err(error) => Outcome::error(named(error.kind), error.message),
                    }
                }
                Err(error) => Outcome::error(named(error.kind), error.message),
            }
        }
        // The original never returns; the port refuses.
        ("pico-hang", [pattern, kind]) => {
            let kind = text(kind);
            let made = Picomatch::new(&text(pattern), kind != "plain", kind == "windows");
            Outcome::Ok(made.is_err().into())
        }
        (op, _) => Outcome::error("unknown", op),
    }
}

#[test]
fn matches_what_the_libraries_match() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/glob.json");
    let shown = std::cell::Cell::new(0);
    if std::env::var_os("SB_SHOW").is_some() {
        for case in sb_replay::load(&fixture).unwrap_or_else(|e| panic!("{e}")) {
            let got = run(&case);
            if got != case.expect && shown.replace(shown.get() + 1) < 6 {
                eprintln!(
                    "{} {}\n  in {}\n  want {:?}\n  got {:?}",
                    case.name,
                    case.op,
                    sb_js::json::stringify(&case.input).unwrap_or_default(),
                    case.expect,
                    got
                );
            }
        }
    }
    let report = assert_replay(&fixture, run);
    assert!(report.total > 6000, "{}", report.total);
}
