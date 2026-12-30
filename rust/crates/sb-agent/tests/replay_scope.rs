//! `fixtures/sb-agent/W8-AG1/scope.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::path::Path;
use std::pin::Pin;
use std::rc::Rc;

use common::*;
use sb_agent::agents::orchestrator::{AskUserClarification, Orchestrator, TaskExecutionContext};
use sb_agent::error::AgentError;
use sb_contracts::AppError;
use sb_contracts::agents::agent_state::create_initial_state;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, TokenUsage, ToolCall,
    ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_memory::memory::unified::user_profile_store::AutonomousDefaultOptions;
use sb_replay::{Outcome, TempDir};
use sb_turn::agents::orchestrator_interaction_policy::normalize_interactive_text;
use sb_turn::agents::orchestrator_write_gate::ChatWriteHost;

type Trace = Rc<RefCell<Vec<Value>>>;

fn array(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn or_null(value: Option<String>) -> Value {
    value.map_or(Value::Null, |v| s(&v))
}

/// The orchestrator with the write host `withTaskExecutionContext` asks the second half for.
fn scoped() -> Rc<Orchestrator> {
    let db = sb_sqlite::Db::spawn().unwrap();
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        Vec::new(),
        Rc::default(),
        "/project",
    );
    let channel = opts.channel.clone();
    opts.test_hooks.chat_write_host = Some(Rc::new(move |_| {
        let db = db.clone();
        ChatWriteHost {
            channel: channel.clone(),
            can_request_confirmation: None,
            dm_policy: Rc::new(sb_security::security::dm_policy::DMPolicy::new()),
            profiles: None,
            autonomous_default: AutonomousDefaultOptions {
                enabled: false,
                hours: 24.0,
                now: None,
            },
            require_confirmation: false,
            source_project_path: "/project".to_owned(),
            chat_work: Rc::new(move || {
                sb_records::tasks::chat_work_store::chat_work_store(&db)
                    .map_err(|e| AppError::new(e.to_string()))
            }),
            random_uuid: Rc::new(|| "uuid".to_owned()),
        }
    }));
    Orchestrator::new(opts).unwrap()
}

fn context_of(v: &Value) -> TaskExecutionContext {
    let flag = |key| v.get(key).map(|_| truthy(v, key));
    TaskExecutionContext {
        chat_id: text(v, "chatId").unwrap(),
        conversation_id: text(v, "conversationId"),
        user_id: text(v, "userId"),
        identity_key: text(v, "identityKey"),
        task_run_id: v
            .get("taskRunId")
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy),
        answering: flag("answering"),
        delegated: flag("delegated"),
    }
}

fn probe(o: &Orchestrator) -> Value {
    let held = o.get_task_execution_context().map_or(Value::Null, |held| {
        array(vec![s(&held.chat_id), or_null(held.task_run_id.clone())])
    });
    let resolve =
        |chat: Option<&str>, explicit: Option<&str>| or_null(o.resolve_task_run_id(chat, explicit));
    let (key, label) = o.resolve_scope_for_tests("chat-1");
    array(vec![
        s("probe"),
        held,
        array(vec![
            resolve(Some("chat-1"), None),
            resolve(Some("chat-2"), None),
            resolve(None, None),
            resolve(Some(""), None),
            resolve(Some("chat-1"), Some("given")),
            resolve(Some("chat-1"), Some("")),
        ]),
        obj(vec![("key", s(&key)), ("label", s(label.as_str()))]),
        strings(o.breaker_scope_names_for_tests()),
    ])
}

fn walk(
    o: Rc<Orchestrator>,
    seen: Trace,
    body: Vec<Value>,
) -> Pin<Box<dyn Future<Output = Result<(), AgentError>>>> {
    Box::pin(async move {
        for step in body {
            if step.get("probe").is_some() {
                let value = probe(&o);
                seen.borrow_mut().push(value);
            } else if let Some(tool) = text(&step, "fail") {
                let (key, _) = o.resolve_scope_for_tests("chat-1");
                o.track_tool_error(&key, &tool, true, None);
            } else if let Some(message) = text(&step, "throws") {
                return Err(AgentError::other(message));
            } else {
                let context = context_of(step.get("enter").unwrap());
                let inner = list(&step, "body").to_vec();
                let (this, log) = (o.clone(), seen.clone());
                let ran = o
                    .clone()
                    .with_task_execution_context(context, move || walk(this, log, inner))
                    .await;
                if let Err(error) = ran {
                    seen.borrow_mut()
                        .push(array(vec![s("threw"), s(&error.message())]));
                }
            }
        }
        Ok(())
    })
}

async fn scope(input: Value) -> Value {
    let o = scoped();
    let seen = Trace::default();
    walk(o, seen.clone(), list(&input, "steps").to_vec())
        .await
        .unwrap();
    let seen = seen.borrow().clone();
    array(seen)
}

struct Reviewer {
    spec: Value,
    trace: Trace,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Reviewer {
    fn name(&self) -> String {
        "mock".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        capabilities(false)
    }
    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let messages = messages
            .iter()
            .map(|m| {
                let content = match m {
                    ConversationMessage::User(u) => match &u.content {
                        UserContent::Text(t) => Value::String(t.clone()),
                        UserContent::Blocks(_) => panic!("blocks"),
                    },
                    ConversationMessage::Assistant(a) => Value::String(a.content.clone()),
                };
                obj(vec![("role", s(m.role())), ("content", content)])
            })
            .collect();
        let units = system_prompt.units();
        let tail = JsString::from_units(units[units.len().saturating_sub(400)..].to_vec());
        self.trace
            .borrow_mut()
            .push(array(vec![s("chat"), Value::String(tail), array(messages)]));
        if let Some(message) = text(&self.spec, "throws") {
            return Err(AppError::new(message));
        }
        let reply = match self.spec.get("reply").unwrap() {
            Value::String(text) => text.clone(),
            other => JsString::from(sb_js::json::stringify(other).unwrap().as_str()),
        };
        let mut out = response(reply);
        out.usage = Some(TokenUsage {
            input_tokens: 5.0,
            output_tokens: 3.0,
            total_tokens: 8.0,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: None,
            cache_read_field: None,
        });
        Ok(out)
    }
}

async fn clarify(spec: Value) -> Value {
    let trace = Trace::default();
    let provider = Rc::new(Reviewer {
        spec: spec.clone(),
        trace: trace.clone(),
    });
    let mut opts = options(
        Rc::new(Providers(provider)),
        Vec::new(),
        Rc::default(),
        "/project",
    );
    opts.test_hooks.normalize_interactive_text = Some(Rc::new(|value| {
        normalize_interactive_text(Some(value)).unwrap()
    }));
    let calls = trace.clone();
    opts.test_hooks.record_execution_trace = Some(Rc::new(move |p| {
        calls.borrow_mut().push(array(vec![
            s("trace"),
            or_null(p.chat_id.clone()),
            s(&p.identity_key),
            s(&p.assignment.provider_name),
            s(p.assignment.role.as_str()),
            s(p.phase.as_str()),
            or_null(p.source.map(|x| x.as_str().to_owned())),
        ]));
    }));
    let calls = trace.clone();
    opts.test_hooks.record_auxiliary_usage = Some(Rc::new(move |provider, spent, _, model| {
        calls.borrow_mut().push(array(vec![
            s("usage"),
            s(provider),
            spent.map_or(Value::Null, |u| {
                array(vec![
                    Value::from(u.input_tokens),
                    Value::from(u.output_tokens),
                ])
            }),
            or_null(model.map(str::to_owned)),
        ]));
    }));
    let calls = trace.clone();
    opts.test_hooks.record_phase_outcome = Some(Rc::new(move |p| {
        calls.borrow_mut().push(array(vec![
            s("outcome"),
            s(&p.assignment.provider_name),
            s(p.phase.as_str()),
            or_null(p.source.map(|x| x.as_str().to_owned())),
            s(p.status.as_str()),
            p.reason.clone().map_or(Value::Null, Value::String),
            Value::from(p.telemetry.is_some()),
        ]));
    }));
    let o = Orchestrator::new(opts).unwrap();
    mark();
    let ran = o
        .clarify_for_tests(AskUserClarification {
            chat_id: "chat-1".to_owned(),
            identity_key: "identity-1".to_owned(),
            tool_call: ToolCall {
                id: Value::from("c1"),
                name: "ask_user".to_owned(),
                input: spec.get("input").unwrap().clone(),
                provider_metadata: None,
            },
            prompt: JsString::from("Move the tower"),
            state: create_initial_state(JsString::from("Move the tower")),
            strategy: None,
            touched_files: spec.get("touchedFiles").map(|_| {
                list(&spec, "touchedFiles")
                    .iter()
                    .map(|f| f.as_str().unwrap().to_string_lossy())
                    .collect()
            }),
            usage_handler: None,
        })
        .await;
    let (result, thrown) = match ran {
        Ok(found) => {
            let mut out = Object::new();
            out.insert("kind", found.kind.as_str());
            if let Some(gate) = found.gate {
                out.insert("gate", Value::String(gate));
            }
            if let Some(message) = found.message {
                out.insert("message", Value::String(message));
            }
            if let Some(input) = found.input {
                out.insert("input", Value::Object(input));
            }
            (Value::Object(out), Value::Null)
        }
        Err(error) => (Value::Null, s(&error.message())),
    };
    let lines = logs();
    let lines = lines
        .as_array()
        .unwrap()
        .iter()
        .filter(|line| {
            let line = line.as_str().unwrap().to_string_lossy();
            line.starts_with("warn") || line.starts_with("error")
        })
        .cloned()
        .collect();
    let calls = trace.borrow().clone();
    obj(vec![
        ("result", result),
        ("thrown", thrown),
        ("calls", array(calls)),
        ("logs", array(lines)),
    ])
}

#[test]
fn the_recorded_scopes_and_clarifications_replay_equal() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/scope.log", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W8-AG1/scope.json");
    let cases = sb_replay::load(&fixture).unwrap();
    let report = sb_replay::replay(&cases, |case| {
        let (op, input) = (case.op.clone(), case.input.clone());
        Outcome::Ok(
            sb_rt::run(async move {
                sb_rt::use_virtual_time();
                match op.as_str() {
                    "scope" => scope(input).await,
                    "clarify" => clarify(input).await,
                    other => panic!("unknown op {other}"),
                }
            })
            .unwrap(),
        )
    });
    assert!(report.failed == 0, "{report}");
}
