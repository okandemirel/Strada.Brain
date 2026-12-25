//! W4-RET4: the pure parts and the Obsidian client against what the original recorded.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod w4;

use std::rc::Rc;

use sb_config::config::strada_deps::{
    StradaDepInstallSource, StradaDepsStatus, StradaFrameworkCheckout,
};
use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_net::net::Fetch;
use sb_replay::{Case, Outcome};
use sb_retrieval::vault::dev_knowledge_writer::{
    CompletionNoteInput, CompletionTrajectoryStep, compose_completion_note, derive_files_touched,
    slugify,
};
use sb_retrieval::vault::framework_vault_targets::{
    framework_vault_scope, framework_vault_targets,
};
use sb_retrieval::vault::obsidian_client::{NetTransport, ObsidianApiClient, ObsidianApiConfig};
use w4::*;

/// The clock the recording was pinned to.
const PINNED_NOW: &str = "2023-11-14T22:13:20.000Z";

fn checkout(value: Option<&Value>) -> Option<StradaFrameworkCheckout> {
    let path = str_of(value?, "path")?;
    Some(StradaFrameworkCheckout {
        path,
        source: StradaDepInstallSource::SiblingCheckout,
        version: Value::Null,
        commit: None,
    })
}

fn deps(value: &Value) -> Option<StradaDepsStatus> {
    if !matches!(value, Value::Object(_)) {
        return None;
    }
    Some(StradaDepsStatus {
        core_installed: flag(value, "coreInstalled"),
        core_path: js_of(value, "corePath"),
        core_checkout: checkout(value.get("coreCheckout")),
        modules_installed: flag(value, "modulesInstalled"),
        modules_path: js_of(value, "modulesPath"),
        modules_checkout: checkout(value.get("modulesCheckout")),
        mcp_installed: flag(value, "mcpInstalled"),
        mcp_path: str_of(value, "mcpPath"),
        ..StradaDepsStatus::default()
    })
}

fn strings(values: Vec<Value>) -> Vec<JsString> {
    values.iter().filter_map(|v| v.as_str().cloned()).collect()
}

async fn client_case(input: Value) -> Value {
    let config = input.get("config").cloned().unwrap_or(Value::Null);
    let fetch = Rc::new(ScriptedFetch::default());
    fetch
        .answers
        .borrow_mut()
        .push_back(input.get("answer").cloned().unwrap_or(Value::Null));
    let client = ObsidianApiClient::new(
        ObsidianApiConfig {
            api_url: str_of(&config, "apiUrl").unwrap_or_default(),
            api_key: str_of(&config, "apiKey").unwrap_or_default(),
            ..ObsidianApiConfig::default()
        },
        &NetTransport(fetch.clone() as Rc<dyn Fetch>),
    );
    let args = strings(items(input.get("args")));
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    let path = arg(0).to_string_lossy();
    let answered: Result<Value, AppError> = match str_of(&input, "op").unwrap().as_str() {
        "putNote" => client.put_note(path, arg(1)).await.map(|()| Value::Null),
        "appendNote" => client.append_note(path, arg(1)).await.map(|()| Value::Null),
        "appendToHeading" => client
            .append_to_heading(path, arg(1), arg(2))
            .await
            .map(|()| Value::Null),
        "search" => client.search(arg(0)).await.map(|v| match v {
            Value::Undefined => Value::Null,
            v => v,
        }),
        "healthCheck" => Ok(Value::Bool(client.health_check().await)),
        other => panic!("unknown op {other}"),
    };
    let outcome = match answered {
        Ok(value) => object([("ok", value)]),
        Err(error) => object([(
            "err",
            object([
                ("name", text(&error.name)),
                ("message", text(&error.message)),
            ]),
        )]),
    };
    let seen = Value::Array(fetch.seen.borrow().clone());
    object([("outcome", outcome), ("seen", seen)])
}

fn note_case(input: &Value) -> Outcome {
    let note = compose_completion_note(&CompletionNoteInput {
        goal: js_of(input, "goal").unwrap_or_default(),
        success: flag(input, "success"),
        reason: js_of(input, "reason"),
        task_run_id: js_of(input, "taskRunId"),
        files_touched: strings(items(input.get("filesTouched"))),
        iterations_used: num_of(input, "iterationsUsed").unwrap(),
        mutations_since_verify: num_of(input, "mutationsSinceVerify").unwrap(),
        error_count: num_of(input, "errorCount").unwrap(),
        error_history: strings(items(input.get("errorHistory"))),
        iso_date: js_of(input, "isoDate").or_else(|| Some(JsString::from(PINNED_NOW))),
    });
    match note {
        Ok(note) => Outcome::ok(object([
            ("relPath", text(&note.rel_path)),
            ("content", Value::String(note.content)),
        ])),
        Err(error) => Outcome::error("RangeError", error.message),
    }
}

fn run(case: &Case) -> Outcome {
    let input = case.input.clone();
    match case.op.as_str() {
        "scope" => {
            let extra = strings(items(input.get("extra")));
            let extra: Vec<String> = extra.iter().map(JsString::to_string_lossy).collect();
            let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
            let scope = framework_vault_scope(&extra);
            Outcome::ok(Value::Bool(scope(&str_of(&input, "path").unwrap())))
        }
        "targets" => {
            let status = deps(input.get("deps").unwrap_or(&Value::Null));
            let brain = str_of(&input, "brain");
            let targets = framework_vault_targets(status.as_ref(), brain.as_deref());
            Outcome::ok(Value::Array(
                targets
                    .into_iter()
                    .map(|t| {
                        let scoped = t.include_path.map_or(Value::Null, |include| {
                            Value::Array(
                                ["src/a.ts", "Runtime/a.cs", "docs/x.md"]
                                    .iter()
                                    .map(|p| Value::Bool(include(p)))
                                    .collect(),
                            )
                        });
                        object([
                            ("name", text(&t.name)),
                            ("rootPath", text(&t.root_path)),
                            ("state", t.state.map_or(Value::Null, |s| text(s.as_str()))),
                            ("scoped", scoped),
                        ])
                    })
                    .collect(),
            ))
        }
        "note" => note_case(&input),
        "slug" => Outcome::ok(text(&slugify(&js_of(&input, "text").unwrap()))),
        "files" => {
            let steps: Vec<CompletionTrajectoryStep> = items(input.get("steps"))
                .iter()
                .map(|s| CompletionTrajectoryStep {
                    tool_name: str_of(s, "toolName").unwrap(),
                    input: s.get("input").cloned(),
                })
                .collect();
            Outcome::ok(Value::Array(
                derive_files_touched(&steps)
                    .into_iter()
                    .map(Value::String)
                    .collect(),
            ))
        }
        "client" => Outcome::ok(sb_rt::run(client_case(input)).unwrap()),
        other => panic!("unknown op {other}"),
    }
}

#[test]
fn recorded_pure_cases_replay() {
    let path = std::env::var("SB_W4_RET4_PURE").unwrap_or_else(|_| {
        format!(
            "{}/../../fixtures/sb-retrieval/W4-RET4/pure.json",
            env!("CARGO_MANIFEST_DIR")
        )
    });
    let cases = sb_replay::load(path.as_ref()).unwrap();
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for case in &cases {
        let got = run(case);
        if got != case.expect {
            let show = |o: &Outcome| match o {
                Outcome::Ok(v) => stringify(v).unwrap(),
                other => format!("{other:?}"),
            };
            failures.push(format!(
                "{}\n  want {}\n  got  {}",
                case.name,
                show(&case.expect),
                show(&got)
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} differ:\n{}",
        failures.len(),
        cases.len(),
        failures
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// Without an `iso_date` the note takes the clock's: the replay above gives every case one.
#[test]
fn a_note_without_a_date_takes_the_clock() {
    sb_rt::run(async {
        sb_rt::use_virtual_time();
        let input = CompletionNoteInput {
            goal: JsString::from("goal"),
            success: true,
            reason: None,
            task_run_id: None,
            files_touched: Vec::new(),
            iterations_used: 1.0,
            mutations_since_verify: 0.0,
            error_count: 0.0,
            error_history: Vec::new(),
            iso_date: None,
        };
        let now = sb_js::date::to_iso_string(sb_rt::date_now()).unwrap();
        let note = compose_completion_note(&input).unwrap();
        assert!(
            note.content
                .to_string_lossy()
                .contains(&format!("\ndate: {now}\n"))
        );
        assert!(
            note.rel_path
                .starts_with(&format!("knowledge/{}/", now.split('T').next().unwrap()))
        );
    })
    .unwrap();
}
