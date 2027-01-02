//! The decomposer against what the original recorded over the same scripted provider.

#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::agents::providers::billed_call::{ServedUsage, ServedUsageSink};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ProviderServedBy, StopReason,
    StreamCallback, TokenUsage, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::goals::types::GoalTree;
use sb_contracts::{AppError, CarriedUsage, ErrorClass};
use sb_goals::goals::decompose::decomposer::{
    DecomposeError, DecomposeOptions, DecomposerSettings, GoalDecomposer,
};
use sb_goals::goals::decompose::prompt::{DecompositionContext, FallibleSection, Section};
use sb_goals::goals::decompose::reply::extract_reasoning;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::{Case, Outcome, TempDir, assert_replay, load_here};
use sb_rt::{AbortController, AbortReason};
use support::*;

/// What one case has done so far, in order.
struct Trace {
    events: RefCell<Vec<Value>>,
    marker: String,
    logged: Cell<usize>,
    table: Rc<HashMap<String, usize>>,
}

impl Trace {
    /// Moves the lines logged since the last look into the events.
    fn drain(&self) {
        let ring = get_log_ring_buffer();
        let from = ring
            .iter()
            .rposition(|e| e.message.to_string_lossy() == self.marker)
            .map_or(0, |at| at + 1);
        for entry in ring.iter().skip(from + self.logged.get()) {
            let meta = entry.meta.clone().map_or(Value::Null, |meta| {
                json::parse_js(&json::stringify(&Value::Object(meta)).unwrap().into()).unwrap()
            });
            self.logged.set(self.logged.get() + 1);
            self.events.borrow_mut().push(record(vec![(
                "log",
                Value::Array(vec![
                    entry.level.name().into(),
                    string(entry.message.clone()),
                    masked(meta),
                ]),
            )]));
        }
    }

    fn push(&self, key: &str, value: Value) {
        self.drain();
        self.events.borrow_mut().push(record(vec![(key, value)]));
    }

    fn interned(&self, text: &JsString) -> String {
        text.to_string_lossy()
            .split('\n')
            .map(|line| {
                self.table
                    .get(line)
                    .map_or_else(|| format!("?{line}"), usize::to_string)
            })
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// The archive's path is this machine's and this moment's.
fn masked(meta: Value) -> Value {
    match meta {
        Value::Object(ref object) if object.get("archived").is_some() => {
            let mut object = object.clone();
            object.insert("archived", "<archived>");
            Value::Object(object)
        }
        other => other,
    }
}

struct Scripted {
    trace: Rc<Trace>,
    script: Vec<Value>,
    at: Cell<usize>,
    capabilities: (f64, bool),
    controller: AbortController,
    live_signal: bool,
    health: ProviderHealthRegistry,
}

fn usage(value: Option<&Value>) -> Option<TokenUsage> {
    value.map(|u| TokenUsage {
        input_tokens: num(u, "inputTokens"),
        output_tokens: num(u, "outputTokens"),
        total_tokens: num(u, "totalTokens"),
        ..TokenUsage::default()
    })
}

impl Scripted {
    fn serve(
        &self,
        kind: &str,
        system: &JsString,
        messages: &[ConversationMessage],
        tools: usize,
        options: Option<&ProviderCallOptions>,
        on_chunk: Option<&StreamCallback>,
    ) -> Result<ProviderResponse, AppError> {
        let messages = array(messages.iter(), |m| match m {
            ConversationMessage::User(user) => {
                let content = match &user.content {
                    UserContent::Text(text) => string(text.clone()),
                    _ => panic!("blocks"),
                };
                record(vec![("role", "user".into()), ("content", content)])
            }
            _ => panic!("not a user message"),
        });
        self.trace.push(
            "call",
            record(vec![
                ("kind", kind.into()),
                ("system", self.trace.interned(system).as_str().into()),
                ("messages", messages),
                ("tools", number(tools as f64)),
                (
                    "maxTokens",
                    or_null(options.and_then(|o| o.max_tokens), number),
                ),
                (
                    "signal",
                    or_null(options, |o| Value::Bool(o.signal.is_some())),
                ),
            ]),
        );
        let at = self.at.replace(self.at.get() + 1);
        let next = self.script.get(at);
        if next.is_some_and(|n| flag(n, "abort")) && self.live_signal {
            self.controller.abort(AbortReason::Aborted);
        }
        if next.is_some_and(|n| flag(n, "cool")) {
            self.health.record_quota_exhausted("p1", "quota");
        }
        let Some(next) = next else {
            return Err(AppError::new("script ended"));
        };
        if let Some(error) = get(next, "error") {
            let mut thrown = AppError::new(text(error, "message"));
            if flag(error, "quota") {
                thrown.name = "QuotaExhaustedError".to_owned();
                thrown.class = Some(ErrorClass::QuotaExhausted {
                    retry_after_ms: 1000.0,
                });
            }
            thrown.spend = usage(get(error, "usage")).map(|usage| {
                Box::new(CarriedUsage {
                    usage: Some(usage),
                    usage_by: Vec::new(),
                })
            });
            return Err(thrown);
        }
        if let (Some(on_chunk), Some(chunks)) = (on_chunk, get(next, "chunks")) {
            for chunk in chunks.as_array().unwrap() {
                on_chunk(chunk.as_str().unwrap().clone());
            }
        }
        Ok(ProviderResponse {
            text: js(next, "text"),
            tool_calls: Vec::new(),
            stop_reason: StopReason::parse(&text(next, "stop")).unwrap(),
            usage: usage(get(next, "usage")),
            served_by: get(next, "servedBy").map(|by| ProviderServedBy {
                provider: text(by, "provider"),
                model: opt_text(by, "model"),
            }),
            meta: None,
            auxiliary_usage: usage(get(next, "auxiliary")),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        "p1".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: self.capabilities.0,
            streaming: self.capabilities.1,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.serve(
            "chat",
            system,
            &messages,
            tools.len(),
            options.as_ref(),
            None,
        )
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Scripted {
    async fn chat_stream(
        &self,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.serve(
            "stream",
            system,
            &messages,
            tools.len(),
            options.as_ref(),
            Some(&on_chunk),
        )
    }
}

fn context(value: &Value) -> DecompositionContext {
    let section = |key: &str| -> Option<Section> {
        opt_js(value, key).map(|s| Rc::new(move || Some(s.clone())) as Section)
    };
    let mut context = DecompositionContext::new(num(value, "providerCount"));
    context.max_total_nodes = opt_num(value, "maxTotalNodes");
    context.provider_strengths = opt_js(value, "strengths");
    context.framework_knowledge =
        section("framework").map(|s| Rc::new(move || Ok(s())) as FallibleSection);
    context.project_inventory = section("inventory");
    context.live_provider_count =
        opt_num(value, "live").map(|n| Rc::new(move || n) as Rc<dyn Fn() -> f64>);
    context
}

fn shown(tree: &GoalTree) -> Value {
    let ids: Vec<&str> = tree.nodes.iter().map(|(id, _)| id.as_str()).collect();
    let name = |id: &str| {
        if id.starts_with("goal_") {
            let at = ids.iter().position(|i| *i == id);
            string(format!("#{}", at.map_or(-1, |at| at as i64)).as_str())
        } else {
            string(id)
        }
    };
    record(vec![
        ("rootId", name(&tree.root_id)),
        ("sessionId", string(tree.session_id.as_str())),
        ("task", string(tree.task_description.clone())),
        (
            "planSummary",
            or_null(tree.plan_summary.clone(), Value::String),
        ),
        (
            "nodes",
            array(tree.nodes.iter(), |(key, n)| {
                record(vec![
                    ("key", name(key)),
                    ("id", name(&n.id)),
                    ("parentId", or_null(n.parent_id.as_deref(), name)),
                    ("task", string(n.task.clone())),
                    ("dependsOn", array(n.depends_on.iter(), |d| name(d))),
                    ("depth", number(n.depth)),
                    ("status", n.status.as_str().into()),
                ])
            }),
        ),
    ])
}

fn failed(error: DecomposeError) -> Value {
    record(vec![(
        "error",
        record(vec![
            ("name", "GoalDecompositionProviderError".into()),
            ("message", error.to_string().as_str().into()),
        ]),
    )])
}

async fn run(input: Value, trace: Rc<Trace>, archive: String) -> Value {
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), HashMap::new());
    let controller = AbortController::new();
    let signal_kind = text(&input, "signal");
    if signal_kind == "aborted" {
        controller.abort(AbortReason::Aborted);
    }
    let signal = (signal_kind != "none").then(|| controller.signal().clone());
    if flag(&input, "cooling") {
        health.record_quota_exhausted("p1", "quota");
    }
    let provider = flag(&input, "provider").then(|| {
        Rc::new(Scripted {
            trace: trace.clone(),
            script: list(&input, "script").to_vec(),
            at: Cell::new(0),
            capabilities: (num(&input, "maxTokens"), flag(&input, "capable")),
            controller: controller.clone(),
            live_signal: signal_kind == "live",
            health: health.clone(),
        }) as Rc<dyn IAIProvider>
    });
    let env: Env = [(
        "STRADA_DECOMPOSITION_FAILURE_DIR".to_owned(),
        archive.clone(),
    )]
    .into_iter()
    .collect();
    let decomposer = GoalDecomposer::new(
        provider,
        health,
        Rc::new(env),
        DecomposerSettings {
            max_depth: num(&input, "maxDepth"),
            outage_backoff_ms: list(&input, "backoff")
                .iter()
                .map(sb_replay::to_number)
                .collect(),
            streaming_enabled: get(&input, "streaming").map(|v| matches!(v, Value::Bool(true))),
        },
    );
    if let Some(value) = get(&input, "context") {
        decomposer.set_decomposition_context(context(value));
    }
    let on_usage = flag(&input, "sink").then(|| {
        let trace = trace.clone();
        // The ledger that refuses: the sink fails at the reports the case names.
        let refuse = get(&input, "refuse").map(|refuse| {
            let at: Vec<f64> = list(refuse, "at")
                .iter()
                .map(sb_replay::to_number)
                .collect();
            (at, text(refuse, "message"))
        });
        let reported = Cell::new(0.0);
        Rc::new(move |served: ServedUsage| {
            trace.push(
                "usage",
                record(vec![
                    ("provider", served.provider.as_str().into()),
                    ("model", or_null(served.model, |m| m.as_str().into())),
                    ("input", number(served.usage.input_tokens)),
                    ("output", number(served.usage.output_tokens)),
                ]),
            );
            let nth = reported.replace(reported.get() + 1.0);
            match &refuse {
                Some((at, message)) if at.contains(&nth) => Err(AppError::new(message.clone())),
                _ => Ok(()),
            }
        }) as ServedUsageSink
    });
    let result = if text(&input, "kind") == "proactive" {
        match decomposer
            .decompose_proactive(
                text(&input, "session"),
                js(&input, "task"),
                DecomposeOptions { signal, on_usage },
            )
            .await
        {
            Ok(tree) => record(vec![("tree", shown(&tree))]),
            Err(error) => failed(error),
        }
    } else {
        let given = tree(get(&input, "tree").unwrap(), sb_rt::date_now());
        match decomposer
            .decompose_reactive(
                given,
                text(&input, "failing"),
                js(&input, "reflection"),
                on_usage,
            )
            .await
        {
            Ok(Some(tree)) => record(vec![("tree", shown(&tree))]),
            Ok(None) => record(vec![("none", Value::Bool(true))]),
            Err(error) => failed(error),
        }
    };
    trace.drain();
    let archived = std::fs::read_dir(&archive).map_or(0, Iterator::count);
    let events = trace.events.borrow().clone();
    record(vec![
        ("events", Value::Array(events)),
        ("result", result),
        ("archived", number(archived as f64)),
    ])
}

#[test]
fn decomposer_replays() {
    let temp = TempDir::new().unwrap();
    let logger = create_logger("debug", &format!("{}/log.log", temp.path())).unwrap();
    let cases = Cell::new(0);
    for file in ["decomposer.json", "decomposer-heldout.json"] {
        let path = fixture(file);
        let table: HashMap<String, usize> = load_here(&path)
            .unwrap()
            .into_iter()
            .find_map(|case| match &case.expect {
                Outcome::Ok(Value::Array(lines)) if case.op == "table" => Some(lines.clone()),
                _ => None,
            })
            .unwrap()
            .iter()
            .enumerate()
            .map(|(at, line)| (line.as_str().unwrap().to_string_lossy(), at))
            .collect();
        let lines: Vec<Value> = {
            let mut ordered = vec![String::new(); table.len()];
            for (line, at) in &table {
                ordered[*at].clone_from(line);
            }
            ordered.iter().map(|l| l.as_str().into()).collect()
        };
        let table = Rc::new(table);
        assert_replay(&path, |case: &Case| match case.op.as_str() {
            "table" => Outcome::ok(Value::Array(lines.clone())),
            "reasoning" => Outcome::ok(or_null(
                extract_reasoning(&js(&case.input, "text")),
                Value::String,
            )),
            _ => {
                cases.set(cases.get() + 1);
                let marker = format!("case {}", cases.get());
                logger
                    .log(sb_log::Level::Info, marker.as_str(), None)
                    .unwrap();
                let trace = Rc::new(Trace {
                    events: RefCell::default(),
                    marker,
                    logged: Cell::new(0),
                    table: table.clone(),
                });
                let archive = format!("{}/case-{}", temp.path(), cases.get());
                Outcome::ok(sb_rt::run(run(case.input.clone(), trace, archive)).unwrap())
            }
        });
    }
}
