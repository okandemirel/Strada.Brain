//! The cases recorded from `shell-exec.ts`, `shell-sensitive-paths.ts` and `dotnet-tools.ts`
//! replayed on the port.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod w6t2_shell_support;

use std::path::Path;

use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay};
use sb_tools::agents::tools::dotnet_tools::{
    BuildError, parse_build_output, parse_trx_report,
};
use sb_tools::agents::tools::shell_exec::{
    SensitiveScanOptions, predicate_exit_codes, sensitive_command_paths,
};
use w6t2_shell_support::{TestHost, get, get_str, object, text, tool};

fn errors(list: &[BuildError]) -> Value {
    Value::Array(
        list.iter()
            .map(|e| {
                object(vec![
                    ("file", text(&e.file)),
                    ("line", sb_replay::number(e.line)),
                    ("column", sb_replay::number(e.column)),
                    ("code", text(&e.code)),
                    ("message", text(&e.message)),
                    ("severity", text(&e.severity)),
                ])
            })
            .collect(),
    )
}

fn thrown(error: sb_js::JsError) -> Outcome {
    Outcome::from(error)
}

fn run(case: &Case) -> Outcome {
    let string = |name: &str| match get(&case.input, name) {
        Some(Value::String(s)) => s.to_string_lossy(),
        _ => String::new(),
    };
    match case.op.as_str() {
        "meta" => {
            let tool = tool(&string("tool"), TestHost::new(Vec::new()));
            Outcome::ok(object(vec![
                ("name", text(tool.name())),
                ("description", text(tool.description())),
                ("inputSchema", Value::Object(tool.input_schema())),
            ]))
        }
        "predicate" => match predicate_exit_codes(&string("command")) {
            Ok(codes) => Outcome::ok(Value::Array(
                codes
                    .into_iter()
                    .map(|c| Value::Number(f64::from(c)))
                    .collect(),
            )),
            Err(error) => thrown(error),
        },
        "scan" => {
            let env = match get(&case.input, "env") {
                Some(Value::Object(env)) => env
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.as_str().unwrap().to_string_lossy()))
                    .collect(),
                _ => Vec::new(),
            };
            let options = SensitiveScanOptions {
                env,
                home: get_str(&case.input, "home"),
                cmd: Some(matches!(get(&case.input, "cmd"), Some(Value::Bool(true)))),
                glob_entry_budget: None,
            };
            match sensitive_command_paths(&string("command"), &string("cwd"), &options) {
                Ok(hits) => Outcome::ok(Value::Array(hits.into_iter().map(text).collect())),
                Err(error) => thrown(error),
            }
        }
        "build_output" => match parse_build_output(&string("output")) {
            Ok(parsed) => Outcome::ok(object(vec![
                ("errors", errors(&parsed.errors)),
                ("warnings", errors(&parsed.warnings)),
            ])),
            Err(error) => thrown(error),
        },
        "trx" => match parse_trx_report(&string("xml")) {
            Ok(None) => Outcome::ok(Value::Null),
            Ok(Some(report)) => {
                let s = report.summary;
                let failures = report
                    .failures
                    .into_iter()
                    .map(|f| {
                        object(vec![
                            ("name", Value::String(f.name)),
                            (
                                "errorMessage",
                                f.error_message.map_or(Value::Undefined, Value::String),
                            ),
                        ])
                    })
                    .collect();
                Outcome::ok(object(vec![
                    (
                        "summary",
                        object(vec![
                            ("total", sb_replay::number(s.total)),
                            ("passed", sb_replay::number(s.passed)),
                            ("failed", sb_replay::number(s.failed)),
                            ("skipped", sb_replay::number(s.skipped)),
                        ]),
                    ),
                    ("failures", Value::Array(failures)),
                ]))
            }
            Err(error) => thrown(error),
        },
        "run" => {
            let scenario = case.input.clone();
            Outcome::ok(sb_rt::run(w6t2_shell_support::run(scenario)).unwrap())
        }
        other => panic!("no op {other}"),
    }
}

fn replay(file: &str) {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-tools/W6-TOOL2/shell-dotnet"
    );
    let report = assert_replay(&Path::new(dir).join(file), run);
    assert!(report.total > 0, "no cases in {file}");
}

#[test]
fn recorded_cases_replay() {
    replay("scenarios.json");
}

/// Words of the system's own shell and tools.
#[cfg(target_os = "linux")]
#[test]
fn recorded_linux_cases_replay() {
    replay("scenarios.linux.json");
}
