//! The functions of the scripts against what the original's returned.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use common::{cases, each, pairs, recorded, same, strings, text};
use sb_devtools::scripts::ci::release_acceptance::{
    ACCEPTANCE_SCENARIOS, ScenarioResult, State, Step, StepState, compare_versions,
    exit_code_for_acceptance, format_acceptance_report, parse_acceptance_args, previous_version,
    summarize_acceptance,
};
use sb_devtools::scripts::release::cli_release_smoke as smoke;
use sb_devtools::scripts::release::mock_kimi_hook::{
    Answer, FetchCall, PAOR_VERIFY_COMMAND, TURN_CONTEXT_HEADER, mock_fetch,
};
use sb_js::json::Value;

fn optional(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

fn number(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_number).unwrap()
}

#[test]
fn the_flags_parse_as_the_originals() {
    let recorded = recorded();
    let cwd = common::repository().to_string_lossy().into_owned();
    let parent = sb_js::path::dirname(&cwd);
    // On Windows a resolved path is on the drive the tests run on.
    let drive = cwd.get(..2).filter(|_| cfg!(windows)).map(str::to_owned);
    let masked = |p: String| {
        let p = p.replace(&cwd, "<CWD>").replace(&parent, "<PARENT>");
        let off = drive.as_deref().and_then(|d| p.strip_prefix(d));
        slashed(off.map(str::to_owned).unwrap_or(p))
    };
    each(&cases(&recorded, "args"), |case| {
        let mut out = Vec::new();
        match parse_acceptance_args(&strings(case.get("argv").unwrap()), &cwd) {
            Ok(flags) => {
                let want = case.get("flags").unwrap();
                let number = sb_js::number::number_to_string;
                same(
                    &mut out,
                    "only",
                    flags.only,
                    want.get("only")
                        .and_then(Value::as_array)
                        .map(|_| strings(want.get("only").unwrap())),
                );
                same(
                    &mut out,
                    "json",
                    flags.json.map(masked),
                    optional(want, "json"),
                );
                same(
                    &mut out,
                    "keep",
                    Some(flags.keep),
                    want.get("keep").and_then(Value::as_bool),
                );
                same(
                    &mut out,
                    "bootTimeoutS",
                    number(flags.boot_timeout_s),
                    text(want, "bootTimeoutS"),
                );
                same(&mut out, "port", number(flags.port), text(want, "port"));
                same(
                    &mut out,
                    "previousRelease",
                    flags.previous_release.map(masked),
                    optional(want, "previousRelease"),
                );
            }
            Err(error) => same(&mut out, "error", Some(error), optional(case, "error")),
        }
        out
    });
}

#[test]
fn versions_compare_as_the_originals() {
    let recorded = recorded();
    each(&cases(&recorded, "previous-version"), |case| {
        let mut out = Vec::new();
        match previous_version(&text(case, "version")) {
            Ok(value) => same(&mut out, "value", Some(value), optional(case, "value")),
            Err(error) => same(&mut out, "error", Some(error), optional(case, "error")),
        }
        out
    });
    each(&cases(&recorded, "compare"), |case| {
        let mut out = Vec::new();
        let got = compare_versions(&text(case, "a"), &text(case, "b"));
        same(&mut out, "value", f64::from(got), number(case, "value"));
        out
    });
}

fn result(value: &Value) -> ScenarioResult {
    let state = match text(value, "state").as_str() {
        "proven" => State::Proven,
        "failed" => State::Failed,
        _ => State::NotRun,
    };
    let steps = value.get("steps").and_then(Value::as_array).unwrap_or(&[]);
    ScenarioResult {
        id: text(value, "id"),
        title: text(value, "title"),
        runnable_here: value.get("runnableHere").and_then(Value::as_bool).unwrap(),
        state,
        scope: optional(value, "scope"),
        why_not: optional(value, "whyNot"),
        reason: optional(value, "reason").map(Into::into),
        steps: steps
            .iter()
            .map(|step| Step {
                name: text(step, "name"),
                state: match text(step, "state").as_str() {
                    "ok" => StepState::Ok,
                    "failed" => StepState::Failed,
                    _ => StepState::NotMeasured,
                },
                detail: optional(step, "detail").map(Into::into),
            })
            .collect(),
        duration_ms: None,
    }
}

#[test]
fn a_report_reads_as_the_originals() {
    let recorded = recorded();
    each(&cases(&recorded, "report"), |case| {
        let results: Vec<ScenarioResult> = case
            .get("results")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(result)
            .collect();
        let mut out = Vec::new();
        let summary = summarize_acceptance(&results);
        let want = case.get("summary").unwrap();
        for (key, got) in [
            ("proven", summary.proven),
            ("failed", summary.failed),
            ("notRun", summary.not_run),
            ("notProvableHere", summary.not_provable_here),
        ] {
            same(&mut out, key, got, strings(want.get(key).unwrap()));
        }
        same(&mut out, "verdict", summary.verdict, text(want, "verdict"));
        same(
            &mut out,
            "code",
            f64::from(exit_code_for_acceptance(&results)),
            number(case, "code"),
        );
        same(
            &mut out,
            "text",
            format_acceptance_report(&results),
            text(case, "text"),
        );
        out
    });
}

#[test]
fn the_scenario_table_is_the_originals() {
    let recorded = recorded();
    let case = cases(&recorded, "scenarios")[0];
    let want = case.get("value").and_then(Value::as_array).unwrap();
    assert_eq!(want.len(), ACCEPTANCE_SCENARIOS.len());
    for (scenario, want) in ACCEPTANCE_SCENARIOS.iter().zip(want) {
        assert_eq!(scenario.id, text(want, "id"));
        assert_eq!(scenario.title, text(want, "title"));
        assert_eq!(
            Some(scenario.runnable_here),
            want.get("runnableHere").and_then(Value::as_bool)
        );
        assert_eq!(scenario.scope.map(str::to_owned), optional(want, "scope"));
        assert_eq!(
            scenario.why_not.map(str::to_owned),
            optional(want, "whyNot")
        );
    }
}

/// Windows' `path.join` writes `\\`; the cases, recorded on Unix, have `/`.
fn slashed(path: String) -> String {
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path
    }
}

#[test]
fn the_child_environment_is_the_originals() {
    let recorded = recorded();
    let case = cases(&recorded, "smoke-env")[0];
    let want_sandbox = case.get("sandbox").unwrap();
    let sandbox = smoke::create_smoke_sandbox("/t/root");
    assert_eq!(slashed(sandbox.home.clone()), text(want_sandbox, "home"));
    assert_eq!(
        slashed(sandbox.strada_home.clone()),
        text(want_sandbox, "stradaHome")
    );
    assert_eq!(
        slashed(sandbox.install_root.clone()),
        text(want_sandbox, "installRoot")
    );
    assert_eq!(
        slashed(sandbox.git_config.clone()),
        text(want_sandbox, "gitConfig")
    );
    let given = pairs(case.get("given")).into_iter().collect();
    let env = smoke::build_base_env(&given, "/t/root/memory", "/t/root/project", &sandbox);
    let mut got: Vec<(String, String)> = env.into_iter().map(|(k, v)| (k, slashed(v))).collect();
    let mut want = pairs(case.get("env"));
    got.sort();
    want.sort();
    assert_eq!(got, want);
    assert_eq!(smoke::OFFLINE_GIT_CONFIG, text(case, "gitConfig"));
    assert_eq!(smoke::PROVIDER_FALLBACK_ANSWER, text(case, "answer"));
    assert_eq!(smoke::PROVIDER_FALLBACK_PROMPT, text(case, "prompt"));
    let constants = cases(&recorded, "mock-constants")[0];
    assert_eq!(PAOR_VERIFY_COMMAND, text(constants, "verify"));
    assert_eq!(TURN_CONTEXT_HEADER, text(constants, "header"));
}

#[test]
fn the_mock_answers_as_the_original() {
    let recorded = recorded();
    each(&cases(&recorded, "mock"), |case| {
        let body = optional(case, "body");
        let url = text(case, "url");
        let call = FetchCall {
            url: &url,
            body: body.as_deref(),
        };
        let mut log = String::new();
        let answer = mock_fetch(&call, 1_700_000_000_123.0, &mut |line| log.push_str(line));
        let mut out = Vec::new();
        match answer {
            Answer::Respond {
                status,
                headers,
                body,
            } => {
                let want = case.get("response").unwrap();
                let header = |name: &str| {
                    headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(name))
                        .map(|(_, v)| (*v).to_owned())
                };
                same(
                    &mut out,
                    "status",
                    Some(f64::from(status)),
                    want.get("status").and_then(Value::as_number),
                );
                same(
                    &mut out,
                    "type",
                    header("content-type"),
                    optional(want, "type"),
                );
                same(
                    &mut out,
                    "cache",
                    header("cache-control"),
                    optional(want, "cache"),
                );
                same(&mut out, "body", Some(body), optional(want, "body"));
            }
            Answer::PassThrough => {
                let pass = case.get("error").and_then(|e| e.get("pass"));
                same(&mut out, "passed on", true, pass.is_some());
            }
            Answer::Reject { message, cause } => {
                let want = case.get("error").unwrap();
                same(
                    &mut out,
                    "message",
                    Some(message),
                    optional(want, "message"),
                );
                same(&mut out, "cause", cause, optional(want, "cause"));
            }
        }
        same(&mut out, "log", log, text(case, "log"));
        out
    });
}
