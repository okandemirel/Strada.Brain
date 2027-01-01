//! `fixtures/sb-agent/W8-AG1/goals.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use common::*;
use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::Orchestrator;
use sb_agent::agents::orchestrator_goal_decomposition::{
    GoalDecompositionDeps, GoalTreeSink, ProactiveOptions, ReactiveOptions,
    run_proactive_goal_decomposition, run_reactive_goal_decomposition,
};
use sb_agent::error::AgentError;
use sb_contracts::AppError;
use sb_contracts::agents::agent_state::create_initial_state;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, TokenUsage, ToolDefinition,
    UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::goals::types::{GoalNode, GoalStatus, GoalTree};
use sb_contracts::traits::MonitorSink;
use sb_goals::goals::decompose::decomposer::DecomposerSettings;
use sb_goals::goals::goal_decomposer::GoalDecomposer;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::Outcome;
use sb_rt::{AbortController, AbortReason, Emit};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::UsageHandler;

type Trace = Rc<RefCell<Vec<Value>>>;

/// The log ring is the process's: one test reads it at a time.
static LOGS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn alone() -> std::sync::MutexGuard<'static, ()> {
    LOGS.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn array(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn undefined() -> Value {
    obj(vec![("$js", s("undefined"))])
}

struct Planner {
    controller: AbortController,
    spec: Value,
    trace: Trace,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Planner {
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
        self.trace.borrow_mut().push(array(vec![
            s("chat"),
            Value::from(system_prompt.len() as f64),
            array(messages),
        ]));
        if text(&self.spec, "signal").as_deref() == Some("during") {
            self.controller.abort(AbortReason::Aborted);
        }
        if let Some(message) = text(&self.spec, "throws") {
            return Err(AppError::new(message));
        }
        let mut out = response(
            self.spec
                .get("reply")
                .and_then(Value::as_str)
                .cloned()
                .unwrap_or_default(),
        );
        if truthy(&self.spec, "usage") {
            out.usage = Some(TokenUsage {
                input_tokens: 11.0,
                output_tokens: 7.0,
                total_tokens: 18.0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                cache_read_field: None,
            });
        }
        Ok(out)
    }
}

fn dag(tree: &GoalTree) -> Value {
    array(
        tree.nodes
            .iter()
            .map(|(_, n)| {
                array(vec![
                    s(&n.id),
                    Value::String(n.task.clone()),
                    s(n.status.as_str()),
                    Value::from(n.depth),
                    n.parent_id.as_deref().map_or(Value::Null, s),
                    strings(n.depends_on.clone()),
                ])
            })
            .collect(),
    )
}

/// The trace, and whether handing on a tree fails.
struct Monitor(Trace, bool);

impl MonitorSink for Monitor {
    fn request_start(&self, _: String, _: JsString, _: Option<String>) -> Result<(), AppError> {
        Err(AppError::new("unused"))
    }
    fn join_episode(&self, _: String, _: JsString, _: Option<String>) -> Result<(), AppError> {
        Err(AppError::new("unused"))
    }
    fn goal_decomposed(
        &self,
        scope: String,
        tree: GoalTree,
        _: Option<String>,
    ) -> Result<(), AppError> {
        self.0
            .borrow_mut()
            .push(array(vec![s("decomposed"), s(&scope), dag(&tree)]));
        if self.1 {
            return Err(AppError::new("some transient internal hiccup"));
        }
        Ok(())
    }
    fn goal_restructured(
        &self,
        scope: String,
        tree: GoalTree,
        _: Option<String>,
    ) -> Result<(), AppError> {
        self.0
            .borrow_mut()
            .push(array(vec![s("restructured"), s(&scope), dag(&tree)]));
        Ok(())
    }
    fn request_end(
        &self,
        scope: String,
        failed: Option<bool>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push(array(vec![
            s("end"),
            s(&scope),
            failed.map_or_else(undefined, Value::from),
        ]));
        Ok(())
    }
    fn join_episode_end(
        &self,
        _: String,
        _: Option<bool>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Err(AppError::new("unused"))
    }
    fn step_batch(
        &self,
        _: String,
        _: f64,
        _: String,
        _: Option<String>,
        _: Option<bool>,
    ) -> Result<(), AppError> {
        Err(AppError::new("unused"))
    }
}

/// The trace, and when the run's clock stopped.
struct Events(Trace, f64);

impl Emit<LearningEvent> for Events {
    fn emit(&self, event: &LearningEvent) {
        let LearningEvent::GoalStatusChanged(e) = event else {
            panic!("an event of another kind");
        };
        self.0.borrow_mut().push(array(vec![
            s("emit"),
            s("goal:status-changed"),
            obj(vec![
                ("rootId", s(&e.root_id)),
                ("nodeId", s(&e.node_id)),
                ("status", s(e.status.as_str())),
                ("depth", Value::from(e.depth)),
                // The script's clock stands still at its own moment.
                (
                    "timestamp",
                    Value::from(1_800_000_000_000.0 + (e.timestamp - self.1)),
                ),
            ]),
        ]));
    }
}

struct Storage {
    spec: Value,
    trace: Trace,
}

impl GoalTreeSink for Storage {
    fn upsert_tree(&self, tree: &GoalTree, status: &str) -> Result<(), AgentError> {
        self.trace.borrow_mut().push(array(vec![
            s("upsert"),
            s(status),
            Value::from(tree.nodes.len() as f64),
        ]));
        if truthy(&self.spec, "storageThrows") {
            return Err(AgentError::other("disk full".to_owned()));
        }
        Ok(())
    }
}

fn tree_of(nodes: &[Value]) -> GoalTree {
    let entries: Vec<(String, GoalNode)> = nodes
        .iter()
        .map(|n| {
            let n = n.as_array().unwrap();
            let id = n[0].as_str().unwrap().to_string_lossy();
            let node = GoalNode {
                id: id.clone(),
                status: GoalStatus::parse(&n[1].as_str().unwrap().to_string_lossy()).unwrap(),
                depth: n[2].as_number().unwrap(),
                parent_id: n[3].as_str().map(JsString::to_string_lossy),
                task: JsString::from(format!("do {id}").as_str()),
                depends_on: Vec::new(),
                result: None,
                error: None,
                created_at: 1.0,
                updated_at: 1.0,
                started_at: None,
                completed_at: None,
                retry_count: None,
                redecomposition_count: None,
                review_status: None,
                review_iterations: None,
            };
            (id, node)
        })
        .collect();
    GoalTree {
        root_id: entries.first().map_or("r".to_owned(), |(id, _)| id.clone()),
        session_id: "scope-1".to_owned(),
        task_description: JsString::from("the whole task"),
        nodes: entries.into_iter().collect(),
        created_at: 1.0,
        plan_summary: None,
    }
}

/// The path of an archived reply is the machine's.
fn without_archive(line: &str) -> String {
    let key = "\"archived\":\"";
    let Some((head, tail)) = line.split_once(key) else {
        return line.to_owned();
    };
    let (_, rest) = tail.split_once('"').unwrap();
    format!("{head}{key}<file>\"{rest}")
}

/// Node ids are random: each is named by the order it is first seen in.
fn named(value: Value) -> Value {
    let text = json::stringify(&value).unwrap();
    let mut ids: Vec<String> = Vec::new();
    let mut out = String::new();
    let mut parts = text.split("goal_");
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        // `goal_<digits>_<8 hex digits>`; anything else is text.
        let found = part.split_once('_').and_then(|(digits, tail)| {
            let (hex, rest) = tail.split_at_checked(8)?;
            (!digits.is_empty()
                && digits.bytes().all(|b| b.is_ascii_digit())
                && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| (format!("goal_{digits}_{hex}"), rest))
        });
        let Some((id, rest)) = found else {
            out.push_str("goal_");
            out.push_str(part);
            continue;
        };
        let index = ids.iter().position(|held| *held == id).unwrap_or_else(|| {
            ids.push(id);
            ids.len() - 1
        });
        out.push_str(&format!("goal#{index}"));
        out.push_str(rest);
    }
    json::parse(&out).unwrap()
}

async fn decomposition(op: String, input: Value, home: String) -> Value {
    let trace = Trace::default();
    let sent = Rc::<Sent>::default();
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        Vec::new(),
        sent.clone(),
        "/project",
    );
    if truthy(&input, "sendNoticeFails") {
        opts.channel = Rc::new(Gone);
    }
    let o = Orchestrator::new(opts).unwrap();
    let session_manager = o.session_manager_for_tests();
    let session = session_manager.get_or_create_session("chat-1").unwrap();
    let trees = Rc::new(RefCell::new(LinkedHashMap::new()));
    if let Some(nodes) = input.get("nodes").and_then(Value::as_array) {
        trees
            .borrow_mut()
            .insert("scope-1".to_owned(), tree_of(nodes));
    }
    let controller = AbortController::new();
    if text(&input, "signal").as_deref() == Some("before") {
        controller.abort(AbortReason::Aborted);
    }
    let signal = input.get("signal").map(|_| controller.signal().clone());
    let on_usage: Option<UsageHandler> =
        truthy(&input, "onUsage").then(|| Rc::new(|_| Ok(())) as UsageHandler);
    let given = on_usage.clone();
    let provider = Rc::new(Planner {
        controller,
        spec: input.clone(),
        trace: trace.clone(),
    });
    let decomposer = (!truthy(&input, "noDecomposer")).then(|| {
        GoalDecomposer::new(
            Some(provider),
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
            // Failed replies are archived under the home: never the real one.
            Rc::new(Env::from([("STRADA_HOME".to_owned(), home.clone())])),
            DecomposerSettings {
                max_depth: 3.0,
                outage_backoff_ms: if truthy(&input, "retries") {
                    vec![0.0, 1.0, 1.0]
                } else {
                    vec![0.0]
                },
                streaming_enabled: Some(false),
            },
        )
    });
    let usage = trace.clone();
    let deps = GoalDecompositionDeps {
        goal_decomposer: decomposer,
        active_goal_trees: trees.clone(),
        session_manager,
        monitor_lifecycle: (!truthy(&input, "noMonitor")).then(|| {
            Rc::new(Monitor(trace.clone(), truthy(&input, "monitorThrows"))) as Rc<dyn MonitorSink>
        }),
        event_emitter: Some(Rc::new(Events(trace.clone(), sb_rt::date_now()))),
        workspace_bus: None,
        goal_storage: Some(Rc::new(Storage {
            spec: input.clone(),
            trace: trace.clone(),
        })),
        record_provider_usage: Rc::new(move |provider, spent, handler, model| {
            let passed = handler
                .zip(given.as_ref())
                .is_some_and(|(a, b)| Rc::ptr_eq(&a, b));
            usage.borrow_mut().push(array(vec![
                s("usage"),
                s(provider),
                spent.map_or(Value::Null, |u| {
                    array(vec![
                        Value::from(u.input_tokens),
                        Value::from(u.output_tokens),
                    ])
                }),
                model.map_or(Value::Null, s),
                Value::from(passed),
            ]));
            Ok(())
        }),
    };
    mark();
    let mut returned = Value::Null;
    let mut thrown = Value::Null;
    if op == "proactive" {
        let mut state = create_initial_state(JsString::new());
        state.plan = input.get("plan").and_then(Value::as_str).cloned();
        let result = run_proactive_goal_decomposition(
            deps,
            ProactiveOptions {
                conversation_scope: "scope-1".to_owned(),
                user_message: input
                    .get("message")
                    .and_then(Value::as_str)
                    .cloned()
                    .unwrap(),
                chat_id: "chat-1".to_owned(),
                session,
                agent_state: state,
                language: text(&input, "language"),
                signal,
                on_usage,
            },
        )
        .await;
        match result {
            Ok(state) => returned = state.plan.map_or(Value::Null, Value::String),
            Err(error) => thrown = array(vec![s(&error.name()), s(&error.message())]),
        }
    } else {
        run_reactive_goal_decomposition(
            deps,
            ReactiveOptions {
                conversation_scope: "scope-1".to_owned(),
                chat_id: "chat-1".to_owned(),
                session,
                response_text: JsString::from("the test failed"),
                on_usage,
            },
        )
        .await
        .unwrap();
    }
    let lines = array(
        logs()
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|line| {
                let line = line.as_str().unwrap().to_string_lossy();
                (line.contains("ecompos") && (line.starts_with("warn") || line.starts_with("info")))
                    .then(|| s(&without_archive(&line)))
            })
            .collect(),
    );
    let calls = trace.borrow().clone();
    let sent = sent.0.borrow().clone();
    let trees = trees
        .borrow()
        .iter()
        .map(|(scope, t)| array(vec![s(scope), dag(t)]))
        .collect();
    named(obj(vec![
        ("returned", returned),
        ("thrown", thrown),
        ("calls", array(calls)),
        ("sent", array(sent)),
        ("trees", array(trees)),
        ("logs", lines),
    ]))
}

/// A channel that is gone.
struct Gone;

#[async_trait::async_trait(?Send)]
impl sb_contracts::channels::channel_core_interface::IChannelSender for Gone {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Err(AppError::new("channel gone"))
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<sb_contracts::channels::channel_core_interface::SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Err(AppError::new("channel gone"))
    }
}

impl sb_contracts::channels::channel_interface::Channel for Gone {}

#[test]
fn the_recorded_decompositions_replay_equal() {
    let _alone = alone();
    let logs = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/goals.log", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W8-AG1/goals.json");
    let cases = sb_replay::load(&fixture).unwrap();
    let report = sb_replay::replay(&cases, |case| {
        let (op, input) = (case.op.clone(), case.input.clone());
        let home = logs.path().to_string();
        Outcome::Ok(
            sb_rt::run(async move {
                sb_rt::use_virtual_time();
                decomposition(op, input, home).await
            })
            .unwrap(),
        )
    });
    assert!(report.failed == 0, "{report}");
}

// ── orchestrator-goal-decomposition.test.ts ─────────────────────────────────────────────────
// Each test's name is the case's title, over the real decomposer.

const LONG: &str = "Build a complex multi-step feature that requires decomposition into goals, with its tests and documentation";
const OUTAGE: &str = "All providers failed: fetch failed";

/// One run of `decomposition` over `spec`, a proactive one unless it says `reactive`.
fn outcome(mut spec: Vec<(&'static str, Value)>) -> Value {
    let _alone = alone();
    let dir = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/goals.log", dir.path())).unwrap();
    let op = if spec.iter().any(|(k, _)| *k == "nodes") {
        "reactive"
    } else {
        "proactive"
    };
    if op == "proactive" {
        spec.push(("message", s(LONG)));
    }
    let home = dir.path().to_string();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        decomposition(op.to_owned(), obj(spec), home).await
    })
    .unwrap()
}

/// The calls of one kind the run made.
fn calls(out: &Value, kind: &str) -> Vec<Value> {
    list(out, "calls")
        .iter()
        .filter(|c| c.as_array().unwrap()[0] == s(kind))
        .cloned()
        .collect()
}

fn shown(value: &Value) -> String {
    json::stringify(value).unwrap()
}

#[test]
fn surfaces_a_notice_settles_the_monitor_as_failed_and_re_throws_on_a_provider_outage() {
    let out = outcome(vec![("throws", s(OUTAGE))]);
    assert!(shown(out.get("thrown").unwrap()).contains("GoalDecompositionProviderError"));
    assert_eq!(list(&out, "sent").len(), 1);
    assert!(shown(&list(&out, "sent")[0]).contains("provider"));
    assert_eq!(
        calls(&out, "end"),
        vec![array(vec![s("end"), s("scope-1"), Value::from(true)])]
    );
}

#[test]
fn localizes_the_outage_notice_to_the_resolved_language() {
    let out = outcome(vec![("throws", s(OUTAGE)), ("language", s("tr"))]);
    assert!(shown(&list(&out, "sent")[0]).contains("sağlayıcı"));
}

#[test]
fn still_re_throws_even_if_surfacing_the_notice_itself_fails() {
    let out = outcome(vec![
        ("throws", s(OUTAGE)),
        ("sendNoticeFails", Value::from(true)),
    ]);
    assert!(shown(out.get("thrown").unwrap()).contains("GoalDecompositionProviderError"));
    assert_eq!(calls(&out, "end").len(), 1);
}

#[test]
fn does_not_surface_or_fail_on_a_transient_non_outage_decomposition_error() {
    // The real decomposer answers its own errors with a one-node tree: the error that reaches
    // the shell here is the monitor's.
    let out = outcome(vec![
        ("throws", s("some transient internal hiccup")),
        ("monitorThrows", Value::from(true)),
    ]);
    assert_eq!(out.get("thrown"), Some(&Value::Null));
    assert_eq!(out.get("returned"), Some(&Value::Null));
    assert!(list(&out, "sent").is_empty());
    assert!(calls(&out, "end").is_empty());
}

#[test]
fn hands_the_runs_cancel_signal_to_the_decomposer_so_cancel_stops_its_retry_ladder() {
    let out = outcome(vec![
        ("throws", s(OUTAGE)),
        ("retries", Value::from(true)),
        ("signal", s("during")),
    ]);
    assert_eq!(calls(&out, "chat").len(), 1);
}

#[test]
fn a_proactive_plans_reply_goes_to_record_provider_usage_with_the_runs_on_usage() {
    let out = outcome(vec![
        (
            "reply",
            s(r#"{"nodes":[{"id":"a","task":"Write the parser","dependsOn":[]}]}"#),
        ),
        ("usage", Value::from(true)),
        ("onUsage", Value::from(true)),
    ]);
    let billed = calls(&out, "usage");
    assert_eq!(billed.len(), 1);
    assert_eq!(shown(&billed[0]), r#"["usage","mock",[11,7],null,true]"#);
}

#[test]
fn a_reactive_re_plans_reply_goes_to_record_provider_usage_with_the_runs_on_usage() {
    let node = |id: &str, status: &str, depth: f64, parent: Value| {
        array(vec![s(id), s(status), Value::from(depth), parent])
    };
    let out = outcome(vec![
        (
            "reply",
            s(r#"{"nodes":[{"id":"c","task":"Fix the parser","dependsOn":[]}]}"#),
        ),
        ("usage", Value::from(true)),
        ("onUsage", Value::from(true)),
        (
            "nodes",
            array(vec![
                node("root", "pending", 0.0, Value::Null),
                node("n1", "executing", 1.0, s("root")),
            ]),
        ),
    ]);
    let billed = calls(&out, "usage");
    assert_eq!(billed.len(), 1);
    assert_eq!(shown(&billed[0]), r#"["usage","mock",[11,7],null,true]"#);
}
