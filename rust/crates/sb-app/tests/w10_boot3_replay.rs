//! Delivery evidence and update notices against cases recorded from the original
//! (`fixtures/sb-app/W10-BOOT3/record.ts`), and against the checker's drawn ones, which add the
//! guardian's rungs, the device installer and the heartbeat file (`heldout.ts`).

#![allow(clippy::unwrap_used)]

#[path = "w10_boot3_support/heldout.rs"]
mod heldout;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use sb_acceptance::campaign::scope_types::SuiteFilter;
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_app::core::bootstrap_stages::producer_receipt_text::extract_receipt;
use sb_app::core::bootstrap_stages::stage_runtime::campaign_wiring::*;
use sb_app::core::bootstrap_stages::stage_runtime::evidence::player_artifact::looks_like_player;
use sb_app::core::bootstrap_stages::stage_runtime::evidence::verdicts::*;
use sb_app::core::bootstrap_stages::stage_runtime::task_runtime::select_update_notice_chats;
use sb_app::core::bootstrap_stages::stage_runtime::tools::StageTools;
use sb_app::core::channel_activity_registry::ChannelActivityRegistry;
use sb_campaign::campaign::campaign_manager::manager::PlayerDispatch;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::core::bootstrap_stages::stage_runtime::PlayerRunSpec;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, TempDir};

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_number)
}

fn flag(value: &Value, key: &str) -> Option<bool> {
    value.get(key).and_then(Value::as_bool)
}

fn object(members: Vec<(&str, Option<Value>)>) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        if let Some(value) = value {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

fn said(value: &Option<JsString>) -> Option<Value> {
    value.clone().map(Value::String)
}

fn bytes(hex: &str) -> Vec<u8> {
    let digit = |c: &u8| char::from(*c).to_digit(16).unwrap() as u8;
    hex.as_bytes()
        .chunks(2)
        .map(|pair| digit(&pair[0]) * 16 + digit(&pair[1]))
        .collect()
}

/// The invented files of a case, under `root`.
fn materialize(root: &str, files: &Value) {
    for file in files.as_array().unwrap() {
        let abs = format!("{root}/{}", text(file, "p").unwrap());
        let path = Path::new(&abs);
        if flag(file, "dir") == Some(true) {
            std::fs::create_dir_all(path).unwrap();
            continue;
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if let Some(link) = text(file, "link") {
            sb_log::node_fs::symlink(&link, &abs).unwrap();
            continue;
        }
        let body = match text(file, "text") {
            Some(text) => text.into_bytes(),
            None => {
                let size = number(file, "size").unwrap_or(0.0) as usize;
                let mut body = vec![number(file, "fill").unwrap_or(0.0) as u8; size];
                for patch in file
                    .get("at")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let patch = patch.as_array().unwrap();
                    let at = patch[0].as_number().unwrap() as usize;
                    let over = bytes(&patch[1].as_str().unwrap().to_string_lossy());
                    let end = size.min(at + over.len());
                    if at < end {
                        body[at..end].copy_from_slice(&over[..end - at]);
                    }
                }
                body
            }
        };
        std::fs::write(path, body).unwrap();
        let mode = number(file, "mode").unwrap_or(f64::from(0o644_u32)) as u32;
        sb_log::node_fs::set_mode(path, mode).unwrap();
    }
}

fn evidence(e: &PlayerBuildEvidence) -> Value {
    let strings =
        |items: &Vec<JsString>| Value::Array(items.iter().cloned().map(Value::String).collect());
    let n = |v: Option<f64>| v.map(Value::Number);
    object(vec![
        ("ran", Some(Value::Bool(e.ran))),
        // A verdict that did not run is `{ ran, detail }`; what a flagged result adds follows.
        ("detail", said(&e.detail).filter(|_| !e.ran)),
        ("ok", e.ok.map(Value::Bool)),
        ("reasons", e.reasons.as_ref().map(strings)),
        ("target", said(&e.target)),
        ("iosSdk", said(&e.ios_sdk)),
        ("builderExitCode", n(e.builder_exit_code)),
        ("durationMs", n(e.duration_ms)),
        ("scenes", n(e.scenes)),
        ("artifactPath", said(&e.artifact_path)),
        ("sizeBytes", n(e.size_bytes)),
        ("detail", said(&e.detail).filter(|_| e.ran)),
        ("measuredAt", said(&e.measured_at)),
        ("receipt", said(&e.receipt)),
    ])
}

/// The registry of one tool that answers as the case says, and keeps what it was asked.
struct Tools {
    tool: &'static str,
    registered: bool,
    reply: Value,
    calls: Rc<RefCell<Vec<Value>>>,
}

impl StageTools for Tools {
    fn available_tool_names(&self) -> Vec<String> {
        if self.registered {
            vec![self.tool.to_owned()]
        } else {
            Vec::new()
        }
    }

    fn run(
        &self,
        name: &str,
        input: Object,
        context: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        let context = object(vec![
            ("projectPath", Some(context.project_path.as_str().into())),
            (
                "workingDirectory",
                Some(context.working_directory.as_str().into()),
            ),
            ("readOnly", Some(Value::Bool(context.read_only))),
        ]);
        self.calls.borrow_mut().push(object(vec![
            ("name", Some(name.into())),
            ("input", Some(Value::Object(input))),
            ("context", Some(context)),
        ]));
        let result = ToolExecutionResult {
            content: self
                .reply
                .get("content")
                .and_then(Value::as_str)
                .cloned()
                .unwrap_or_default(),
            is_error: flag(&self.reply, "isError"),
            metadata: None,
        };
        Box::pin(std::future::ready(Ok(result)))
    }

    fn input_schema_of(&self, _name: &str) -> Option<Object> {
        None
    }
}

fn tools(case: &Case, tool: &'static str) -> (Rc<dyn StageTools>, Rc<RefCell<Vec<Value>>>) {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let tools = Tools {
        tool,
        registered: flag(&case.input, "registered") == Some(true),
        reply: case.input.get("reply").cloned().unwrap(),
        calls: calls.clone(),
    };
    (Rc::new(tools), calls)
}

fn taken(calls: &Rc<RefCell<Vec<Value>>>) -> Value {
    Value::Array(calls.take())
}

fn verify_compile(case: &Case) -> Outcome {
    let (tools, calls) = tools(case, "unity_verify_change");
    let run_id = text(&case.input, "runId");
    let verdict = sb_rt::run(async move {
        make_verify_compile(tools)("/invented/project".to_owned(), run_id).await
    })
    .unwrap()
    .unwrap();
    let answer = object(vec![
        ("ok", Some(Value::Bool(verdict.ok))),
        ("ran", Some(Value::Bool(verdict.ran))),
        ("errors", verdict.errors.map(Value::Number)),
        ("detail", said(&verdict.detail)),
        ("receipt", said(&verdict.receipt)),
    ]);
    Outcome::ok(object(vec![
        ("answer", Some(answer)),
        ("calls", Some(taken(&calls))),
    ]))
}

fn playmode_suite(case: &Case) -> Outcome {
    let (tools, calls) = tools(case, "unity_playmode_verify");
    let filter = case.input.get("filter").cloned().unwrap_or(Value::Null);
    let filter = SuiteFilter {
        test_filter: text(&filter, "testFilter"),
        categories: text(&filter, "categories"),
    };
    let answered = sb_rt::run(async move {
        make_run_playmode_suite(tools)("/invented/project".to_owned(), "run-2".to_owned(), filter)
            .await
    })
    .unwrap();
    match answered {
        Ok(answer) => Outcome::ok(object(vec![
            (
                "answer",
                Some(object(vec![
                    ("receipt", said(&answer.receipt)),
                    ("detail", said(&answer.detail)),
                    ("content", said(&answer.content)),
                ])),
            ),
            ("calls", Some(taken(&calls))),
        ])),
        Err(error) => Outcome::error(error.name, error.message),
    }
}

fn player_run(case: &Case) -> Outcome {
    let (tools, calls) = tools(case, "unity_run_player");
    let spec = case.input.get("spec").and_then(Value::as_object).map(|_| {
        let spec = case.input.get("spec").unwrap();
        PlayerRunSpec {
            sessions: text(spec, "sessions"),
            unfit: None,
            trimmed: None,
            max_actions: number(spec, "maxActions"),
            deadline_seconds: number(spec, "deadlineSeconds"),
            boot_deadline_seconds: number(spec, "bootDeadlineSeconds"),
            outcome_required: flag(spec, "outcomeRequired"),
        }
    });
    let dispatch = case
        .input
        .get("dispatch")
        .and_then(Value::as_object)
        .map(|_| {
            let dispatch = case.input.get("dispatch").unwrap();
            PlayerDispatch {
                run_id: text(dispatch, "runId").unwrap(),
                target: text(dispatch, "target"),
            }
        });
    let ran = sb_rt::run(async move {
        make_run_player(tools)(
            "/invented/project".to_owned(),
            "/invented/game.apk".into(),
            spec,
            dispatch,
        )
        .await
    })
    .unwrap();
    let calls = Some(taken(&calls));
    Outcome::ok(match ran {
        Ok(answer) => object(vec![
            (
                "answer",
                Some(object(vec![(
                    "receipt",
                    answer.and_then(|a| a.receipt).map(Value::String),
                )])),
            ),
            ("calls", calls),
        ]),
        Err(failure) => object(vec![
            ("thrown", Some(failure.error.message.as_str().into())),
            ("name", Some(failure.error.name.as_str().into())),
            (
                "receipt",
                Some(failure.receipt.map_or(Value::Null, Value::String)),
            ),
            ("calls", calls),
        ]),
    })
}

fn notices(case: &Case) -> Outcome {
    let registry = ChannelActivityRegistry::new(None, None, None);
    let chats: Vec<String> = case
        .input
        .get("chats")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_string_lossy())
        .collect();
    for chat in chats {
        registry.record_activity("invented", &chat);
        std::thread::sleep(Duration::from_millis(5));
    }
    // An unbounded window is `{"$js": "Infinity"}`.
    let window = sb_replay::to_number(case.input.get("idleWindowMs").unwrap());
    Outcome::ok(Value::Array(
        select_update_notice_chats(&registry, window)
            .iter()
            .map(|c| c.chat_id.as_str().into())
            .collect(),
    ))
}

#[test]
fn evidence_verdicts_and_update_notices_match_the_original() {
    replays("verdicts.json");
}

#[test]
fn drawn_answers_artifacts_devices_and_heartbeat_files_match_the_original() {
    replays("heldout.json");
}

fn replays(fixture: &str) {
    let dir = TempDir::new().unwrap();
    let base = sb_log::node_fs::canonicalize(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut folders = 0;
    let mut folder = |files: &Value| {
        folders += 1;
        let root = sb_js::path::join(&[&base, &folders.to_string()]);
        std::fs::create_dir_all(&root).unwrap();
        materialize(&root, files);
        root
    };
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-app/W10-BOOT3")
        .join(fixture);
    sb_replay::assert_replay(&fixture, |case| match case.op.as_str() {
        "looksLikePlayer" => {
            let root = folder(case.input.get("files").unwrap());
            let target = format!("{root}/{}", text(&case.input, "root").unwrap());
            let platform = text(&case.input, "platform").unwrap();
            Outcome::ok(Value::Bool(looks_like_player(&target, &platform)))
        }
        "parsePlayerBuildOutput" | "buildEvidenceFromToolResult" => {
            // `$ROOT` stands for the folder the files are in.
            let root = folder(case.input.get("files").unwrap());
            // The content is JSON in a fence, which holds a folder as JSON writes it.
            let in_json = root.replace('\\', r"\\");
            let content = text(&case.input, "content")
                .unwrap()
                .replace("$ROOT", &in_json);
            let measured = if case.op == "parsePlayerBuildOutput" {
                parse_player_build_output(&content.as_str().into())
            } else {
                build_evidence_from_tool_result(&ToolExecutionResult {
                    content: content.as_str().into(),
                    is_error: flag(&case.input, "isError"),
                    metadata: None,
                })
            };
            match measured {
                Ok(measured) => {
                    let json = sb_js::json::stringify(&evidence(&measured)).unwrap();
                    // A receipt is JSON text held in JSON text, which escapes the folder once more.
                    let twice = in_json.replace('\\', r"\\");
                    let masked = json.replace(&twice, "$ROOT").replace(&in_json, "$ROOT");
                    Outcome::ok(sb_js::json::parse(&masked).unwrap())
                }
                Err(error) => Outcome::error(error.name, error.message),
            }
        }
        "extractReceipt" => {
            let content = JsString::from(text(&case.input, "content").unwrap().as_str());
            Outcome::ok(extract_receipt(&content).map_or(Value::Undefined, Value::String))
        }
        "verifyCompile" => verify_compile(case),
        "runPlaymodeSuite" => playmode_suite(case),
        "runPlayer" => player_run(case),
        "selectUpdateNoticeChats" => notices(case),
        _ => heldout::run(case, &folder(&Value::Array(Vec::new()))),
    });
}
