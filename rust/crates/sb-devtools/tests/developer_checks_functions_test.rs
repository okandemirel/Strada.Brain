//! The exported functions of the two live checks against what the original modules returned for
//! the same inputs (`functions` of the W11-DEV1 recording).

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::PathBuf;

use sb_devtools::scripts::ci::live_verify_providers as providers;
use sb_devtools::scripts::ci::live_verify_weights as weights;
use sb_js::json::{Object, Value, parse, stringify};
use sb_log::runtime_paths::Env;

fn recorded() -> Value {
    let file = std::env::var_os("SB_DEVTOOLS_DEV1_FIXTURE").map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-devtools/W11-DEV1/cases.json")
        },
        PathBuf::from,
    );
    parse(&fs::read_to_string(file).unwrap())
        .unwrap()
        .get("functions")
        .unwrap()
        .clone()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap()
}

fn text(value: &Value, key: &str) -> Option<String> {
    Some(value.get(key)?.as_str()?.to_string_lossy())
}

fn texts(value: &Value, key: &str) -> Vec<String> {
    list(value, key)
        .iter()
        .map(|v| v.as_str().unwrap().to_string_lossy())
        .collect()
}

fn s(text: &str) -> Value {
    Value::from(text)
}

fn n(number: impl Into<f64>) -> Value {
    Value::Number(number.into())
}

fn array(items: &[String]) -> Value {
    Value::Array(items.iter().map(|i| s(i)).collect())
}

fn object(entries: Vec<(&str, Value)>) -> Value {
    let mut out = Object::new();
    for (key, value) in entries {
        out.insert(key, value);
    }
    Value::Object(out)
}

/// What `outcome` of the recorder made of a call.
fn outcome(result: Result<Value, String>) -> (&'static str, Value) {
    match result {
        Ok(value) => ("value", value),
        Err(message) => ("error", s(&message)),
    }
}

/// `got` against the recorded member, compared as data (key order aside).
#[track_caller]
fn check(got: &Value, want: &Value, what: &str) {
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(o) => {
                let mut keys: Vec<_> = o.iter().map(|(k, v)| (k.to_string_lossy(), v)).collect();
                keys.sort_by(|a, b| a.0.cmp(&b.0));
                object(keys.iter().map(|(k, v)| (k.as_str(), sorted(v))).collect())
            }
            Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    assert_eq!(
        stringify(&sorted(got)).unwrap(),
        stringify(&sorted(want)).unwrap(),
        "{what}"
    );
}

fn check_outcome(case: &Value, result: Result<Value, String>, what: &str) {
    let (key, got) = outcome(result);
    let want = case.get(key);
    assert!(want.is_some(), "{what}: got {key} {:?}", stringify(&got));
    check(&got, want.unwrap(), what);
}

fn env_of(case: &Value) -> Env {
    case.get("env")
        .and_then(Value::as_object)
        .unwrap()
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), v.as_str().unwrap().to_string_lossy()))
        .collect()
}

#[test]
fn redaction_is_the_originals() {
    let recorded = recorded();
    let secrets = texts(&recorded, "secrets");
    for case in list(&recorded, "redactions") {
        let input = text(case, "text").unwrap();
        let redacted = providers::redact_text(&input, &secrets);
        check(&s(&redacted), case.get("redacted").unwrap(), &input);
        let bare = providers::redact_text(&input, &[]);
        check(&s(&bare), case.get("bare").unwrap(), &input);
    }
}

fn entry(value: &Value) -> providers::CatalogEntry {
    let flag = |key| value.get(key) == Some(&Value::Bool(true));
    let price = |key| value.get(key).and_then(Value::as_number);
    providers::CatalogEntry {
        id: text(value, "id").unwrap(),
        provider: text(value, "provider").unwrap(),
        supports_tool_calling: flag("supportsToolCalling"),
        supports_streaming: flag("supportsStreaming"),
        input_price_per_million: price("inputPricePerMillion"),
        output_price_per_million: price("outputPricePerMillion"),
    }
}

#[test]
fn model_and_endpoint_are_chosen_as_the_original_does() {
    let recorded = recorded();
    for (i, case) in list(&recorded, "chosen").iter().enumerate() {
        let catalog: Vec<_> = list(case, "catalog").iter().map(entry).collect();
        let preset = case.get("preset").and_then(|p| text(p, "defaultModel"));
        let got = providers::choose_model(&env_of(case), &catalog, preset.as_deref())
            .map(|(model, source)| object(vec![("model", s(&model)), ("source", s(&source))]));
        check_outcome(case, got, &format!("chosen {i}"));
    }
    for (i, case) in list(&recorded, "resolved").iter().enumerate() {
        let preset = case.get("preset").and_then(|p| text(p, "baseUrl"));
        let got = providers::resolve_base_url(&env_of(case), preset.as_deref())
            .map(|(base, source)| object(vec![("baseUrl", s(&base)), ("source", s(&source))]));
        check_outcome(case, got, &format!("resolved {i}"));
    }
}

fn provider_check(value: &Value) -> providers::Check {
    providers::Check {
        id: text(value, "id").unwrap(),
        title: text(value, "title").unwrap(),
        state: text(value, "state").unwrap(),
        detail: text(value, "detail"),
    }
}

fn provider_run(value: &Value) -> providers::Run {
    providers::Run {
        configured: value.get("configured") == Some(&Value::Bool(true)),
        model: text(value, "model"),
        model_source: text(value, "modelSource"),
        base_url: text(value, "baseUrl"),
        max_tokens: value.get("maxTokens").and_then(Value::as_number),
        checks: list(value, "checks").iter().map(provider_check).collect(),
    }
}

#[test]
fn a_providers_run_reads_as_the_originals() {
    let recorded = recorded();
    let secrets = [texts(&recorded, "secrets")[0].clone()];
    for (i, case) in list(&recorded, "reports").iter().enumerate() {
        let what = format!("report {i}");
        let run = provider_run(case.get("run").unwrap());
        let (passed, failed, verdict) = providers::summarize_run(&run);
        let summary = object(vec![
            ("passed", array(&passed)),
            ("failed", array(&failed)),
            ("verdict", s(&verdict)),
        ]);
        check(&summary, case.get("summary").unwrap(), &what);
        let exit = n(providers::exit_code_for_run(&run));
        check(&exit, case.get("exit").unwrap(), &what);
        let annotations = array(&providers::annotations_for(&run));
        check(&annotations, case.get("annotations").unwrap(), &what);
        let report = s(&providers::format_report(&run, &secrets));
        check(&report, case.get("report").unwrap(), &what);
        let step = s(&providers::format_step_summary(&run, &secrets));
        check(&step, case.get("step").unwrap(), &what);
    }
    let none = providers::not_configured_run();
    let want = provider_run(recorded.get("notConfigured").unwrap());
    assert_eq!(none.configured, want.configured);
    assert_eq!(none.model, want.model);
    let lines = |run: &providers::Run| providers::format_report(run, &[]);
    assert_eq!(lines(&none), lines(&want));
    for (got, want) in none.checks.iter().zip(&want.checks) {
        assert_eq!((&got.id, &got.title), (&want.id, &want.title));
        assert_eq!((&got.state, &got.detail), (&want.state, &want.detail));
    }
    assert_eq!(none.checks.len(), want.checks.len());
}

#[test]
fn the_smallest_model_and_its_packages_are_the_originals() {
    let recorded = recorded();
    for case in list(&recorded, "smallestOf") {
        let sizes: Vec<(f64, f64)> = list(case, "sizes")
            .iter()
            .map(|pair| {
                let pair = pair.as_array().unwrap();
                (pair[0].as_number().unwrap(), pair[1].as_number().unwrap())
            })
            .collect();
        let index = weights::smallest_model(&sizes).map_or(Value::Null, |i| n(i as u32));
        check(&index, case.get("index").unwrap(), "smallest");
    }
    for case in list(&recorded, "packages") {
        let files = match case.get("weightFiles") {
            Some(Value::Array(_)) => Some(texts(case, "weightFiles")),
            _ => None,
        };
        let got: Vec<String> = weights::fetch_packages_for(files.as_deref())
            .iter()
            .map(|p| (*p).to_owned())
            .collect();
        check(&array(&got), case.get("packages").unwrap(), "packages");
    }
}

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn verdict(found: weights::Verdict) -> Value {
    let mut entries = vec![("ok", Value::Bool(found.ok)), ("detail", s(&found.detail))];
    if let Some(revision) = &found.revision {
        entries.push(("revision", s(revision)));
    }
    object(entries)
}

#[test]
fn pins_and_adoptions_are_judged_as_the_original_does() {
    let recorded = recorded();
    let parsed = |case: &Value, key| parse(&text(case, key).unwrap()).unwrap();
    for case in list(&recorded, "pins") {
        let got = weights::evaluate_download_pin(&parsed(case, "lock"), "m", "org/repo");
        check_outcome(case, got.map(verdict), &text(case, "lock").unwrap());
    }
    for (i, case) in list(&recorded, "adoptions").iter().enumerate() {
        let lock = match case.get("lock") {
            Some(Value::String(_)) => parsed(case, "lock"),
            _ => Value::Undefined,
        };
        let child = match case.get("child") {
            Some(Value::String(_)) => parsed(case, "child"),
            _ => Value::Undefined,
        };
        let got = weights::evaluate_adoption("m", "org/repo", SHA, &lock, &child);
        check_outcome(case, got.map(verdict), &format!("adoption {i}"));
    }
}

#[test]
fn a_weights_run_reads_as_the_originals() {
    let recorded = recorded();
    for (i, case) in list(&recorded, "tables").iter().enumerate() {
        let what = format!("table {i}");
        let checks: Vec<_> = list(case, "checks")
            .iter()
            .map(|c| weights::Check {
                id: text(c, "id").unwrap(),
                title: text(c, "title").unwrap(),
                state: text(c, "state").unwrap(),
                detail: text(c, "detail"),
            })
            .collect();
        let found = weights::summarize_checks(&checks);
        let summary = object(vec![
            ("passed", array(&found.passed)),
            ("failed", array(&found.failed)),
            ("notRun", array(&found.not_run)),
            ("verdict", s(&found.verdict)),
        ]);
        check(&summary, case.get("summary").unwrap(), &what);
        let exit = n(weights::exit_code_for_checks(&checks));
        check(&exit, case.get("exit").unwrap(), &what);
        let model = text(case, "model");
        let report = s(&weights::format_weights_report(&checks, model.as_deref()));
        check(&report, case.get("report").unwrap(), &what);
        let step = s(&weights::format_weights_step_summary(
            &checks,
            model.as_deref(),
        ));
        check(&step, case.get("step").unwrap(), &what);
    }
    for case in list(&recorded, "args") {
        let argv = texts(case, "argv");
        // The recorder ran three directories deep and wrote the root relative to there.
        let cwd = if cfg!(windows) {
            r"C:\one\two\three"
        } else {
            "/one/two/three"
        };
        let got = weights::parse_weights_args(&argv, cwd).map(|flags| {
            let text = |v: Option<String>| v.map_or(Value::Null, |v| s(&v));
            let root = flags
                .root
                .map(|root| sb_js::path::relative(cwd, &root, || cwd.to_owned()))
                // Recorded on Unix: Windows' separator is compared as `/`.
                .map(|root| root.replace(std::path::MAIN_SEPARATOR, "/"));
            object(vec![
                ("model", text(flags.model)),
                ("root", text(root)),
                ("keep", Value::Bool(flags.keep)),
                ("phase", text(flags.phase)),
            ])
        });
        check_outcome(case, got, &argv.join(" "));
    }
}
