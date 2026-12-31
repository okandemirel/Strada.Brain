//! The world of a case: the fakes, the modules over them and the calls of the case.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    ProviderCallBilling, ProviderUsageLedger, ServedUsage, install_provider_usage_ledger,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage,
    ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::core::tool_registry_types::{ToolCategory, ToolMetadata};
use sb_contracts::learning::chains::chain_types::{
    ChainMetadata, ChainMetadataV2, CompositeMetadata,
};
use sb_contracts::learning::types::Instinct;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::chains::chain_manager::{
    AddToolMetadata, ChainManager, ChainManagerDeps, ChainToolHost,
};
use sb_learning::learning::chains::chain_validator::{
    ChainValidator, ChainValidatorDeps, ValidatePostSynthesis,
};
use sb_learning::learning::chains::tool::AnyChainMetadata;
use sb_learning::learning::chains::{
    ChainDetector, ChainStorage, ChainSynthesizer, CompositeTool, CompositeToolMetadata,
    ToolRegistry,
};
use sb_learning::learning::scoring::confidence_scorer::{ConfidenceScorer, ConfidenceScorerConfig};
use sb_learning::learning::storage::learning_storage::{InstinctFilter, TrajectoryQuery};
use sb_learning::test_hooks;
use sb_rt::{Emit, start, yield_now};
use sb_verify::agents::autonomy::batch_write_gate::ChainDispatchTool;

use super::convert::*;
use super::{list, obj, s};

const T0: f64 = 2_000_000_000_000.0;
const MARK: &str = "##seen";

#[derive(Default)]
struct Trace {
    entries: RefCell<Vec<Value>>,
    now: Cell<f64>,
}

impl Trace {
    /// The lines logged since the last look, then `entry`.
    fn drain_logs(&self) {
        let ring = sb_log::logger::get_log_ring_buffer();
        let from = ring
            .iter()
            .rposition(|e| e.message == MARK)
            .map_or(0, |i| i + 1);
        let new = &ring[from..];
        if new.is_empty() {
            return;
        }
        for line in new {
            let level = format!("{:?}", line.level).to_lowercase();
            self.entries.borrow_mut().push(list([
                s("log"),
                s(level.as_str()),
                s(line.message.clone()),
                line.meta.clone().map_or(Value::Null, Value::Object),
            ]));
        }
        sb_log::logger::get_logger()
            .unwrap()
            .debug(MARK, None)
            .unwrap();
    }

    fn note<const N: usize>(&self, entry: [Value; N]) {
        self.drain_logs();
        self.entries.borrow_mut().push(list(entry));
    }

    fn advance(&self, ms: f64) {
        self.now.set(self.now.get() + ms);
        test_hooks::set_now(Some(self.now.get()));
    }
}

/// `await ticks(n)`: the recorder's helper is an async function of its own.
async fn ticks(count: f64) {
    start(async move {
        for _ in 0..count as usize {
            yield_now().await;
        }
    })
    .await;
}

#[derive(Clone)]
struct FakeTool {
    name: String,
    runs: Rc<Vec<Value>>,
    calls: Rc<Cell<usize>>,
    trace: Rc<Trace>,
}

impl FakeTool {
    /// The call is made now; the future is the body of the promise it returns, for the caller to
    /// start.
    fn run(&self, input: Object) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        self.trace
            .note([s("call"), s(self.name.as_str()), Value::Object(input)]);
        let at = self.calls.get().min(self.runs.len() - 1);
        self.calls.set(self.calls.get() + 1);
        let behaviour = self.runs[at].clone();
        let ms = num(&behaviour, "ms");
        self.trace.advance(if ms.is_nan() { 0.0 } else { ms });
        if flag(&behaviour, "hang") {
            return Box::pin(std::future::pending());
        }
        let (trace, name) = (self.trace.clone(), self.name.clone());
        Box::pin(async move {
            ticks(num(&behaviour, "ticks")).await;
            trace.note([s("done"), s(name.as_str())]);
            if let Some(message) = behaviour.get("throws") {
                return Err(AppError::new(message.as_str().unwrap().to_string_lossy()));
            }
            Ok(ToolExecutionResult {
                content: js(&behaviour, "content"),
                is_error: behaviour.get("isError").and_then(Value::as_bool),
                metadata: None,
            })
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for FakeTool {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        String::new()
    }

    fn input_schema(&self) -> Object {
        Object::new()
    }

    async fn execute(
        &self,
        input: Object,
        _: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.run(input).await
    }
}

impl ITool for FakeTool {}

#[derive(Clone)]
enum Held {
    Fake(FakeTool),
    Composite(CompositeTool),
    Other(Rc<dyn ITool>),
}

impl Held {
    fn tool(&self) -> Rc<dyn ITool> {
        match self {
            Held::Fake(t) => Rc::new(t.clone()),
            Held::Composite(t) => Rc::new(t.clone()),
            Held::Other(t) => t.clone(),
        }
    }
}

struct World {
    trace: Rc<Trace>,
    tools: RefCell<HashMap<JsString, Held>>,
    metas: RefCell<HashMap<JsString, ToolMetadata>>,
    fails: Vec<String>,
    instincts: RefCell<Vec<Instinct>>,
    input: Value,
    asked: Cell<usize>,
    interval_started: Cell<bool>,
    manager: RefCell<Option<ChainManager>>,
}

impl World {
    fn failing(&self, what: &str) -> Result<(), AppError> {
        if self.fails.iter().any(|f| f == what) {
            return Err(AppError::new(format!("{what} failed")));
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Shared(Rc<World>);

fn flags(m: &CompositeMetadata) -> Value {
    obj([
        ("category", s(m.category.as_str())),
        ("dangerous", m.dangerous.into()),
        ("requiresConfirmation", m.requires_confirmation.into()),
        ("readOnly", m.read_only.into()),
        ("controlPlaneOnly", m.control_plane_only.into()),
        ("requiresBridge", m.requires_bridge.into()),
    ])
}

impl ToolRegistry for Shared {
    fn has(&self, name: &JsString) -> bool {
        self.0.trace.note([s("has"), s(name.clone())]);
        self.0.tools.borrow().contains_key(name)
    }

    fn get(&self, name: &JsString) -> Option<Rc<dyn ITool>> {
        self.0.trace.note([s("get"), s(name.clone())]);
        self.0.tools.borrow().get(name).map(Held::tool)
    }

    fn get_metadata(&self, name: &JsString) -> Option<ToolMetadata> {
        self.0.trace.note([s("getMetadata"), s(name.clone())]);
        self.0.metas.borrow().get(name).cloned()
    }

    fn register_or_update(
        &self,
        tool: Rc<dyn ITool>,
        metadata: CompositeMetadata,
    ) -> Result<(), AppError> {
        let name = JsString::from(tool.name());
        self.0.trace.note([
            s("register"),
            s(name.clone()),
            s(tool.description()),
            Value::Object(tool.input_schema()),
            flags(&metadata),
        ]);
        self.0.failing("register")?;
        self.0.metas.borrow_mut().insert(
            name.clone(),
            ToolMetadata {
                name: tool.name(),
                description: String::new(),
                category: metadata.category,
                dangerous: metadata.dangerous,
                requires_confirmation: metadata.requires_confirmation,
                read_only: metadata.read_only,
                read_only_inferred: None,
                dependencies: None,
                control_plane_only: Some(metadata.control_plane_only),
                requires_bridge: Some(metadata.requires_bridge),
                installed: None,
                available: None,
                availability_reason: None,
            },
        );
        self.0.tools.borrow_mut().insert(name, Held::Other(tool));
        Ok(())
    }

    fn unregister(&self, name: &JsString) -> bool {
        self.0.trace.note([s("unregister"), s(name.clone())]);
        self.0.metas.borrow_mut().remove(name);
        self.0.tools.borrow_mut().remove(name).is_some()
    }

    fn execute(
        &self,
        name: &JsString,
        input: Object,
        context: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        self.0
            .trace
            .note([s("execute"), s(name.clone()), Value::Object(input.clone())]);
        let held = self.0.tools.borrow().get(name).cloned();
        match held {
            Some(Held::Fake(tool)) => tool.run(input),
            Some(other) => {
                let tool = other.tool();
                Box::pin(async move { tool.execute(input, context).await })
            }
            None => {
                let mut content = JsString::from("no tool ");
                content.push(name);
                Box::pin(async move {
                    Ok(ToolExecutionResult {
                        content,
                        is_error: Some(true),
                        metadata: None,
                    })
                })
            }
        }
    }
}

fn filter_value(filter: &InstinctFilter) -> Value {
    let mut out = Object::new();
    if let Some(t) = &filter.r#type {
        out.insert("type", s(t.as_str()));
    }
    if let Some(status) = &filter.status {
        out.insert("status", s(status.as_str()));
    }
    Value::Object(out)
}

impl ChainStorage for Shared {
    fn get_instincts(&self, filter: &InstinctFilter) -> Result<Vec<Instinct>, AppError> {
        self.0.trace.note([s("getInstincts"), filter_value(filter)]);
        self.0.failing("getInstincts")?;
        Ok(self
            .0
            .instincts
            .borrow()
            .iter()
            .filter(|i| {
                filter
                    .status
                    .as_ref()
                    .is_none_or(|status| *status == i.status)
            })
            .cloned()
            .collect())
    }

    fn get_instinct(&self, id: &str) -> Result<Option<Instinct>, AppError> {
        self.0.trace.note([s("getInstinct"), s(id)]);
        Ok(self
            .0
            .instincts
            .borrow()
            .iter()
            .find(|i| i.id == id)
            .cloned())
    }

    fn create_instinct(&self, instinct: &Instinct) -> Result<(), AppError> {
        self.0
            .trace
            .note([s("createInstinct"), instinct_value(instinct)]);
        self.0.failing("createInstinct")?;
        self.0.instincts.borrow_mut().push(instinct.clone());
        Ok(())
    }

    fn update_instinct(&self, i: &Instinct) -> Result<(), AppError> {
        self.0.trace.note([
            s("updateInstinct"),
            s(i.id.as_str()),
            s(i.status.as_str()),
            i.confidence.into(),
            stats_value(&i.stats),
            i.updated_at.into(),
            i.bayesian_alpha.map_or(Value::Null, Value::Number),
            i.bayesian_beta.map_or(Value::Null, Value::Number),
        ]);
        self.0.failing("updateInstinct")?;
        if let Some(held) = self
            .0
            .instincts
            .borrow_mut()
            .iter_mut()
            .find(|held| held.id == i.id)
        {
            *held = i.clone();
        }
        Ok(())
    }

    fn get_trajectories(
        &self,
        query: &TrajectoryQuery,
    ) -> Result<Vec<sb_contracts::learning::types::Trajectory>, AppError> {
        self.0.trace.note([
            s("getTrajectories"),
            obj([
                ("since", query.since.unwrap().into()),
                ("limit", query.limit.unwrap().into()),
            ]),
        ]);
        self.0.failing("getTrajectories")?;
        Ok(items(&self.0.input, "trajectories")
            .iter()
            .enumerate()
            .map(|(i, t)| trajectory(i, t))
            .collect())
    }
}

impl Emit<LearningEvent> for Shared {
    fn emit(&self, e: &LearningEvent) {
        let (name, payload) = event(e);
        self.0.trace.note([s("event"), s(name), payload]);
    }
}

impl ChainToolHost for Shared {
    fn add_tool(
        &self,
        tool: Rc<dyn ITool>,
        metadata: Option<AddToolMetadata>,
    ) -> Result<(), AppError> {
        let metadata = metadata.map_or(Value::Null, |m| {
            let mut out = Object::new();
            out.insert("readOnly", m.read_only);
            if let Some(v) = m.control_plane_only {
                out.insert("controlPlaneOnly", v);
            }
            if let Some(v) = m.requires_bridge {
                out.insert("requiresBridge", v);
            }
            Value::Object(out)
        });
        self.0.trace.note([s("addTool"), s(tool.name()), metadata]);
        self.0.failing("addTool")
    }

    fn remove_tool(&self, name: &JsString) -> Result<(), AppError> {
        self.0.trace.note([s("removeTool"), s(name.clone())]);
        self.0.failing("removeTool")
    }
}

impl ProviderUsageLedger for Shared {
    fn record(&self, served: ServedUsage, billing: &ProviderCallBilling) -> Result<(), AppError> {
        let ProviderCallBilling::Ownerless(billing) = billing else {
            panic!("chain synthesis is nobody's run");
        };
        let usage = &served.usage;
        self.0.trace.note([
            s("billed"),
            obj([
                ("provider", s(served.provider.as_str())),
                (
                    "usage",
                    obj([
                        ("inputTokens", usage.input_tokens.into()),
                        ("outputTokens", usage.output_tokens.into()),
                        ("totalTokens", usage.total_tokens.into()),
                    ]),
                ),
            ]),
            s(billing.purpose.as_str()),
            s(billing.ownerless.as_str()),
        ]);
        Ok(())
    }
}

struct FakeProvider(Rc<World>);

#[async_trait::async_trait(?Send)]
impl IAIProvider for FakeProvider {
    fn name(&self) -> String {
        "fake".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        panic!("not asked for")
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        assert!(tools.is_empty());
        let messages = list(messages.iter().map(|m| {
            let ConversationMessage::User(user) = m else {
                panic!("one user message");
            };
            let UserContent::Text(content) = &user.content else {
                panic!("text");
            };
            obj([("role", s("user")), ("content", s(content.clone()))])
        }));
        self.0.trace.note([
            s("chat"),
            (system_prompt.len() as f64).into(),
            s(system_prompt.slice(0, Some(40))),
            messages,
            list([]),
        ]);
        let replies = items(&self.0.input, "replies");
        let at = self.0.asked.get().min(replies.len().saturating_sub(1));
        self.0.asked.set(self.0.asked.get() + 1);
        let reply = replies.get(at).cloned();
        let count = reply
            .as_ref()
            .and_then(|r| r.get("ticks"))
            .and_then(Value::as_number)
            .unwrap_or(1.0);
        ticks(count).await;
        let Some(reply) = reply else {
            return Err(AppError::new("no reply"));
        };
        if let Some(message) = reply.get("throws") {
            return Err(AppError::new(message.as_str().unwrap().to_string_lossy()));
        }
        Ok(ProviderResponse {
            text: js(&reply, "text"),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 1.0,
                output_tokens: 1.0,
                total_tokens: 2.0,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

fn tool_metadata(name: &str, m: &Value) -> ToolMetadata {
    ToolMetadata {
        name: name.to_owned(),
        description: String::new(),
        category: ToolCategory::parse(&text(m, "category")).unwrap(),
        dangerous: flag(m, "dangerous"),
        requires_confirmation: flag(m, "requiresConfirmation"),
        read_only: flag(m, "readOnly"),
        read_only_inferred: None,
        dependencies: None,
        control_plane_only: m.get("controlPlaneOnly").and_then(Value::as_bool),
        requires_bridge: m.get("requiresBridge").and_then(Value::as_bool),
        installed: None,
        available: None,
        availability_reason: None,
    }
}

fn composite_metadata(meta: &Value) -> CompositeToolMetadata {
    let chain = meta.get("chainMetadata").unwrap();
    CompositeToolMetadata {
        name: js(meta, "name"),
        description: js(meta, "description"),
        input_schema: object(meta.get("inputSchema")),
        chain_metadata: if chain.get("version").is_some() {
            AnyChainMetadata::V2(Rc::new(ChainMetadataV2::from_parsed(chain).unwrap()))
        } else {
            AnyChainMetadata::V1(Rc::new(ChainMetadata::from_parsed(chain).unwrap()))
        },
        resilience_config: meta.get("resilienceConfig").map(resilience),
    }
}

struct Modules {
    world: Shared,
    detector: Rc<ChainDetector>,
    synthesizer: ChainSynthesizer,
    validator: Rc<ChainValidator>,
    manager: ChainManager,
}

fn modules(input: &Value, trace: Rc<Trace>) -> Modules {
    let world = Rc::new(World {
        trace: trace.clone(),
        tools: RefCell::default(),
        metas: RefCell::default(),
        fails: items(input, "fail")
            .iter()
            .map(|f| f.as_str().unwrap().to_string_lossy())
            .collect(),
        instincts: RefCell::new(items(input, "instincts").iter().map(instinct).collect()),
        input: input.clone(),
        asked: Cell::new(0),
        interval_started: Cell::new(false),
        manager: RefCell::default(),
    });
    for spec in items(input, "tools") {
        let name = text(spec, "name");
        let tool = FakeTool {
            name: name.clone(),
            runs: Rc::new(items(spec, "runs").to_vec()),
            calls: Rc::default(),
            trace: trace.clone(),
        };
        world
            .tools
            .borrow_mut()
            .insert(name.as_str().into(), Held::Fake(tool));
        if let Some(meta) = spec.get("meta") {
            world
                .metas
                .borrow_mut()
                .insert(name.as_str().into(), tool_metadata(&name, meta));
        }
    }

    let shared = Rc::new(Shared(world.clone()));
    let config = config(input.get("config").unwrap());
    let detector = Rc::new(ChainDetector::new(shared.clone(), config.clone()));
    let synthesizer = ChainSynthesizer::new(
        shared.clone(),
        shared.clone(),
        shared.clone(),
        config.clone(),
    );
    if !flag(input, "noProvider") {
        synthesizer.set_provider(Rc::new(FakeProvider(world.clone())));
    }
    let deprecate_below = input
        .get("deprecateBelow")
        .and_then(Value::as_number)
        .unwrap_or(-1.0);
    let held = world.clone();
    let manager_of = world.clone();
    let validator = Rc::new(ChainValidator::new(ChainValidatorDeps {
        storage: shared.clone(),
        confidence_scorer: Rc::new(ConfidenceScorer::new(ConfidenceScorerConfig::default())),
        event_bus: shared.clone(),
        update_instinct_status: Rc::new(move |i: &Instinct| {
            held.trace
                .note([s("updateStatus"), s(i.id.as_str()), i.confidence.into()]);
            if i.confidence < deprecate_below
                && let Some(found) = held
                    .instincts
                    .borrow_mut()
                    .iter_mut()
                    .find(|found| found.id == i.id)
            {
                found.status = sb_contracts::learning::types::InstinctStatus::Deprecated;
            }
            Ok(())
        }),
        on_chain_deprecated: Rc::new(move |name: &JsString| {
            manager_of.trace.note([s("deprecated"), s(name.clone())]);
            let manager = manager_of.manager.borrow().clone().unwrap();
            manager.handle_chain_deprecated(name)
        }),
        max_age_days: config.max_age_days,
    }));
    let manager = ChainManager::new(ChainManagerDeps {
        detector: detector.clone(),
        synthesizer: Rc::new(synthesizer.clone()),
        tool_registry: shared.clone(),
        learning_storage: shared.clone(),
        orchestrator: shared.clone(),
        event_bus: shared.clone(),
        config,
        chain_validator: (!flag(input, "noValidator"))
            .then(|| validator.clone() as Rc<dyn ValidatePostSynthesis>),
    });
    *world.manager.borrow_mut() = Some(manager.clone());
    Modules {
        world: Shared(world),
        detector,
        synthesizer,
        validator,
        manager,
    }
}

fn result_value(r: &ToolExecutionResult) -> Value {
    let mut out = Object::new();
    out.insert("content", s(r.content.clone()));
    if let Some(e) = r.is_error {
        out.insert("isError", e);
    }
    Value::Object(out)
}

async fn ticker(count: usize, trace: Rc<Trace>) {
    for i in 0..count {
        yield_now().await;
        trace.note([s("tick"), (i as f64).into()]);
    }
}

fn beside(step: &Value, trace: &Rc<Trace>) -> Option<sb_rt::Task<()>> {
    let count = step.get("ticker").and_then(Value::as_number)?;
    Some(start(ticker(count as usize, trace.clone())))
}

async fn step(m: &Modules, step: &Value) -> (Result<Value, AppError>, Option<sb_rt::Task<()>>) {
    let trace = m.world.0.trace.clone();
    let name = js(step, "name");
    let held = || m.world.0.tools.borrow().get(&name).cloned();
    let missing = |property: &str| {
        let mut error = AppError::new(format!(
            "Cannot read properties of undefined (reading '{property}')"
        ));
        error.name = "TypeError".to_owned();
        error
    };
    let mut ticking = None;
    let out = match text(step, "op").as_str() {
        "composite" => {
            let tool = CompositeTool::new(
                composite_metadata(step.get("meta").unwrap()),
                Rc::new(m.world.clone()),
                Rc::new(m.world.clone()),
            );
            let name = JsString::from(tool.name());
            m.world
                .0
                .tools
                .borrow_mut()
                .insert(name, Held::Composite(tool));
            Ok(Value::Null)
        }
        "execute" => match held() {
            None => Err(missing("execute")),
            Some(found) => {
                let tool = found.tool();
                let input = object(step.get("input"));
                let context = ToolContext {
                    project_path: "/p".to_owned(),
                    working_directory: "/p".to_owned(),
                    ..ToolContext::default()
                };
                let running = match found {
                    Held::Fake(fake) => fake.run(input),
                    _ => Box::pin(async move { tool.execute(input, context).await }),
                };
                let running = start(running);
                ticking = beside(step, &trace);
                running.await.map(|r| result_value(&r))
            }
        },
        "plan" => match held() {
            None => Err(missing("plannedOperations")),
            Some(found) => {
                let tool = found.tool();
                let composite = tool
                    .as_chain()
                    .and_then(|c| c.as_any().downcast_ref::<CompositeTool>())
                    .expect("a composite to plan");
                let given = Value::Object(object(step.get("input")));
                let operations = composite.planned_operations(&given).expect("planned");
                Ok(list(operations.iter().map(|op| {
                    obj([
                        ("tool", s(op.tool.as_str())),
                        ("input", Value::Object(op.input.clone())),
                        (
                            "unresolved",
                            list(op.unresolved.iter().map(|u| s(u.as_str()))),
                        ),
                    ])
                })))
            }
        },
        "detect" => m.detector.detect().map(|found| {
            list(found.iter().map(|c| {
                obj([
                    (
                        "toolNames",
                        list(c.tool_names.iter().map(|n| s(n.as_str()))),
                    ),
                    ("occurrences", c.occurrences.into()),
                    ("successCount", c.success_count.into()),
                    ("key", s(c.key.as_str())),
                    (
                        "samples",
                        list(c.sample_steps.iter().map(|sample| {
                            list(sample.iter().map(|x| {
                                list([s(x.tool_name.as_str()), Value::Object(x.input.clone())])
                            }))
                        })),
                    ),
                ])
            }))
        }),
        "synthesize" => {
            let candidates = items(step, "candidates").iter().map(candidate).collect();
            let synthesizer = m.synthesizer.clone();
            let running = start(async move { synthesizer.synthesize(candidates).await });
            ticking = beside(step, &trace);
            running.await.map(|tools| {
                list(tools.iter().map(|t| {
                    list([
                        s(t.name()),
                        s(t.description()),
                        Value::Object(t.input_schema()),
                        list(t.tool_sequence().iter().map(|n| s(n.clone()))),
                    ])
                }))
            })
        }
        "start" => {
            let started = m.manager.start();
            // The original's `start` is async: its promise settles one tick after the call.
            let running = sb_rt::Task::pending();
            running.settle(started);
            ticking = beside(step, &trace);
            running.await.map(|()| Value::Null)
        }
        "stop" => {
            m.manager.stop();
            Ok(Value::Null)
        }
        "advance" => {
            sb_rt::sleep(num(step, "ms")).await;
            Ok(Value::Null)
        }
        "cycle" => {
            let running = start(m.manager.run_detection_cycle());
            ticking = beside(step, &trace);
            running.await.map(|()| Value::Null)
        }
        "removed" => m
            .manager
            .handle_tool_removed(&js(step, "tool"))
            .map(|()| Value::Null),
        "deprecated" => m
            .manager
            .handle_chain_deprecated(&js(step, "chain"))
            .map(|()| Value::Null),
        "validate" => m
            .validator
            .validate_post_synthesis(
                &name,
                &strings(step.get("sequence").unwrap()),
                &text(step, "id"),
            )
            .map(|()| Value::Null),
        "executed" => m
            .validator
            .handle_chain_executed(&executed(step.get("event").unwrap()))
            .map(|()| Value::Null),
        other => panic!("unknown op {other}"),
    };
    (out, ticking)
}

/// `JSON.parse(JSON.stringify(value))`, which the recorder puts every entry through.
fn plain(value: &Value) -> Value {
    sb_js::json::parse(&sb_js::json::stringify(value).unwrap()).unwrap()
}

/// Instinct ids renamed by first sight.
fn renamed(value: &Value) -> Value {
    let text = sb_js::json::stringify(value).unwrap();
    let mut seen: Vec<String> = Vec::new();
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("instinct_") {
        let (head, tail) = rest.split_at(at);
        out.push_str(head);
        let id = tail.get(..45).filter(|id| {
            id.bytes()
                .skip(9)
                .all(|b| b.is_ascii_hexdigit() || b == b'-')
        });
        let Some(id) = id else {
            out.push_str("instinct_");
            rest = tail.get(9..).unwrap_or_default();
            continue;
        };
        let n = seen.iter().position(|s| s == id).unwrap_or_else(|| {
            seen.push(id.to_owned());
            seen.len() - 1
        });
        out.push_str(&format!("instinct_#{n}"));
        rest = tail.get(45..).unwrap_or_default();
    }
    out.push_str(rest);
    sb_js::json::parse(&out).unwrap()
}

pub fn run(input: &Value) -> Value {
    let input = input.clone();
    let trace = Rc::new(Trace::default());
    let traced = trace.clone();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        traced.now.set(T0);
        test_hooks::set_now(Some(T0));
        test_hooks::count_random_from(Some(1));
        let shared = modules(input.get("world").unwrap(), traced.clone());
        install_provider_usage_ledger(Some(Rc::new(shared.world.clone())));
        // Lines of earlier cases are behind the mark.
        sb_log::logger::get_logger()
            .unwrap()
            .debug(MARK, None)
            .unwrap();
        for one in items(&input, "ops") {
            traced.note([s("op"), one.get("op").unwrap().clone()]);
            traced.advance(7.0);
            let (out, ticking) = step(&shared, one).await;
            match out {
                Ok(value) => {
                    if let Some(ticking) = ticking {
                        ticking.await;
                    }
                    traced.note([s("ok"), value]);
                }
                Err(error) => {
                    traced.note([s("err"), s(error.name), s(error.message)]);
                }
            }
            sb_rt::set_immediate().await;
        }
        shared.manager.stop();
        install_provider_usage_ledger(None);
    })
    .unwrap();
    traced_value(&trace)
}

fn traced_value(trace: &Trace) -> Value {
    trace.drain_logs();
    renamed(&plain(&Value::Array(trace.entries.borrow().clone())))
}
