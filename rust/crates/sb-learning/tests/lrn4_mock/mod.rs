//! The `vi.fn()` collaborators of the ported tool chain tests.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, dead_code)]

#[path = "../lrn4_support/convert.rs"]
pub mod convert;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use std::sync::Once;

use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage,
    ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::{ChainToolShape, ITool};
use sb_contracts::core::event_bus::{ChainExecutionEvent, LearningEvent};
use sb_contracts::core::tool_registry_types::{ToolCategory, ToolMetadata};
use sb_contracts::learning::chains::chain_types::{
    ChainMetadata, ChainMetadataV2, CompositeMetadata, ToolChainConfig,
};
use sb_contracts::learning::types::{Instinct, Trajectory};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::chains::tool::AnyChainMetadata;
use sb_learning::learning::chains::{
    ChainStorage, CompositeTool, CompositeToolMetadata, ToolRegistry,
};
use sb_learning::learning::storage::learning_storage::{InstinctFilter, TrajectoryQuery};
use sb_rt::Emit;

pub fn obj<const N: usize>(fields: [(&str, Value); N]) -> Value {
    sb_replay::object(fields)
}

pub fn s(text: impl Into<JsString>) -> Value {
    Value::String(text.into())
}

pub fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

pub fn parse(text: &str) -> Value {
    sb_js::json::parse(text).unwrap()
}

pub fn input(text: &str) -> Object {
    parse(text).as_object().unwrap().clone()
}

/// The chain modules log through the process's logger.
pub fn logger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = sb_replay::TempDir::new().unwrap();
        sb_log::logger::create_logger("error", &dir.join("test.log")).unwrap();
        std::mem::forget(dir);
    });
}

/// Runs a test body on the kernel, with the time standing still while anything can run.
pub fn run<T: Clone + 'static>(body: impl Future<Output = T> + 'static) -> T {
    logger();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        body.await
    })
    .unwrap()
}

pub fn context() -> ToolContext {
    ToolContext {
        project_path: "/test".to_owned(),
        working_directory: "/test".to_owned(),
        ..ToolContext::default()
    }
}

#[derive(Default)]
pub struct Bus {
    pub events: RefCell<Vec<LearningEvent>>,
}

impl Bus {
    pub fn executed(&self) -> ChainExecutionEvent {
        self.events
            .borrow()
            .iter()
            .find_map(|e| match e {
                LearningEvent::ChainExecuted(e) => Some(e.clone()),
                _ => None,
            })
            .expect("a chain:executed event")
    }
}

impl Emit<LearningEvent> for Bus {
    fn emit(&self, event: &LearningEvent) {
        self.events.borrow_mut().push(event.clone());
    }
}

// ── tools ──

/// What a mock tool does when it is called.
#[derive(Clone)]
pub struct Reply {
    pub delay_ms: f64,
    /// The content, or what is thrown.
    pub outcome: Result<(String, bool), String>,
}

pub fn ok(content: &str) -> Reply {
    Reply {
        delay_ms: 0.0,
        outcome: Ok((content.to_owned(), false)),
    }
}

pub fn failed(content: &str) -> Reply {
    Reply {
        delay_ms: 0.0,
        outcome: Ok((content.to_owned(), true)),
    }
}

pub fn thrown(message: &str) -> Reply {
    Reply {
        delay_ms: 0.0,
        outcome: Err(message.to_owned()),
    }
}

pub fn after(delay_ms: f64, reply: Reply) -> Reply {
    Reply { delay_ms, ..reply }
}

fn answer(reply: Reply) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
    Box::pin(async move {
        if reply.delay_ms > 0.0 {
            sb_rt::sleep(reply.delay_ms).await;
        }
        match reply.outcome {
            Ok((content, is_error)) => Ok(ToolExecutionResult {
                content: content.as_str().into(),
                is_error: Some(is_error),
                metadata: None,
            }),
            Err(message) => Err(AppError::new(message)),
        }
    })
}

pub type Behaviour = Rc<dyn Fn(&str, &Object) -> Reply>;

/// The tool `registry.get(name)` hands out.
struct Got {
    name: String,
    behaviour: Behaviour,
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Got {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        format!("Mock {}", self.name)
    }

    fn input_schema(&self) -> Object {
        Object::new()
    }

    async fn execute(
        &self,
        input: Object,
        _: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        answer((self.behaviour)(&self.name, &input)).await
    }
}

impl ITool for Got {}

/// A composite tool that is only its name and sequence.
pub struct Composite {
    pub name: String,
    pub sequence: Vec<JsString>,
}

pub fn composite(name: &str, sequence: &[&str]) -> Rc<dyn ITool> {
    Rc::new(Composite {
        name: name.to_owned(),
        sequence: sequence.iter().map(|&t| t.into()).collect(),
    })
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Composite {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        format!("Composite: {}", self.name)
    }

    fn input_schema(&self) -> Object {
        Object::new()
    }

    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        panic!("not run")
    }
}

impl ITool for Composite {
    fn as_chain(&self) -> Option<&dyn ChainToolShape> {
        Some(self)
    }
}

impl ChainToolShape for Composite {
    fn tool_sequence(&self) -> Vec<JsString> {
        self.sequence.clone()
    }

    fn contains_tool(&self, name: &JsString) -> bool {
        self.sequence.contains(name)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

pub struct Registry {
    /// `None` answers every name.
    pub names: RefCell<Option<Vec<String>>>,
    pub behaviour: Behaviour,
    pub metadata: HashMap<String, ToolMetadata>,
    pub executed: RefCell<Vec<(String, Object)>>,
    pub registered: RefCell<Vec<(Rc<dyn ITool>, CompositeMetadata)>>,
    pub unregistered: RefCell<Vec<String>>,
    pub tools: RefCell<HashMap<String, Rc<dyn ITool>>>,
}

impl Registry {
    pub fn with(behaviour: impl Fn(&str, &Object) -> Reply + 'static) -> Self {
        Self {
            names: RefCell::new(None),
            behaviour: Rc::new(behaviour),
            metadata: HashMap::new(),
            executed: RefCell::default(),
            registered: RefCell::default(),
            unregistered: RefCell::default(),
            tools: RefCell::default(),
        }
    }

    /// The tools of `replies`, each answering the same way every time.
    pub fn of<const N: usize>(replies: [(&str, Reply); N]) -> Self {
        let replies: HashMap<String, Reply> = replies
            .into_iter()
            .map(|(n, r)| (n.to_owned(), r))
            .collect();
        let names: Vec<String> = replies.keys().cloned().collect();
        let out = Self::with(move |name, _| {
            replies
                .get(name)
                .cloned()
                .unwrap_or_else(|| failed(&format!("Error: Tool '{name}' not found")))
        });
        *out.names.borrow_mut() = Some(names);
        out
    }

    pub fn only(self, names: &[&str]) -> Self {
        *self.names.borrow_mut() = Some(names.iter().map(|&n| n.to_owned()).collect());
        self
    }

    pub fn flags(
        mut self,
        name: &str,
        dangerous: bool,
        requires_confirmation: bool,
        read_only: bool,
    ) -> Self {
        self.metadata.insert(
            name.to_owned(),
            ToolMetadata {
                name: name.to_owned(),
                description: name.to_owned(),
                category: ToolCategory::parse("custom").unwrap(),
                dangerous,
                requires_confirmation,
                read_only,
                read_only_inferred: None,
                dependencies: None,
                control_plane_only: None,
                requires_bridge: None,
                installed: None,
                available: None,
                availability_reason: None,
            },
        );
        self
    }

    pub fn names_executed(&self) -> Vec<String> {
        self.executed
            .borrow()
            .iter()
            .map(|(n, _)| n.clone())
            .collect()
    }
}

impl ToolRegistry for Registry {
    fn has(&self, name: &JsString) -> bool {
        self.names
            .borrow()
            .as_ref()
            .is_none_or(|names| names.contains(&name.to_string_lossy()))
    }

    fn get(&self, name: &JsString) -> Option<Rc<dyn ITool>> {
        let name = name.to_string_lossy();
        if let Some(tool) = self.tools.borrow().get(&name) {
            return Some(tool.clone());
        }
        Some(Rc::new(Got {
            name,
            behaviour: self.behaviour.clone(),
        }))
    }

    fn get_metadata(&self, name: &JsString) -> Option<ToolMetadata> {
        self.metadata.get(&name.to_string_lossy()).cloned()
    }

    fn register_or_update(
        &self,
        tool: Rc<dyn ITool>,
        metadata: CompositeMetadata,
    ) -> Result<(), AppError> {
        self.tools.borrow_mut().insert(tool.name(), tool.clone());
        self.registered.borrow_mut().push((tool, metadata));
        Ok(())
    }

    fn unregister(&self, name: &JsString) -> bool {
        let name = name.to_string_lossy();
        self.unregistered.borrow_mut().push(name.clone());
        self.tools.borrow_mut().remove(&name).is_some()
    }

    fn execute(
        &self,
        name: &JsString,
        input: Object,
        _: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        let name = name.to_string_lossy();
        self.executed
            .borrow_mut()
            .push((name.clone(), input.clone()));
        answer((self.behaviour)(&name, &input))
    }
}

// ── composite tools ──

pub fn v1(metadata: &str) -> AnyChainMetadata {
    AnyChainMetadata::V1(Rc::new(
        ChainMetadata::from_parsed(&parse(metadata)).unwrap(),
    ))
}

pub fn v2_metadata(metadata: &str) -> ChainMetadataV2 {
    ChainMetadataV2::from_parsed(&parse(metadata)).unwrap()
}

/// A V2 chain of `steps`, `(id, tool, dependsOn)`, none of them reversible.
pub fn v2_steps(steps: &[(&str, &str, &[&str])], mappings: &str) -> ChainMetadataV2 {
    let step_values = list(steps.iter().map(|(id, tool, depends)| {
        obj([
            ("stepId", s(*id)),
            ("toolName", s(*tool)),
            ("dependsOn", list(depends.iter().map(|&d| s(d)))),
            ("reversible", false.into()),
        ])
    }));
    let value = obj([
        ("version", 2.0.into()),
        ("toolSequence", list(steps.iter().map(|(_, t, _)| s(*t)))),
        ("steps", step_values),
        ("parameterMappings", parse(mappings)),
        ("isFullyReversible", false.into()),
        ("successRate", 0.9.into()),
        ("occurrences", 5.0.into()),
    ]);
    ChainMetadataV2::from_parsed(&value).unwrap()
}

pub fn chain_tool(
    name: &str,
    metadata: AnyChainMetadata,
    resilience: Option<&str>,
    registry: &Rc<Registry>,
    bus: &Rc<Bus>,
) -> CompositeTool {
    CompositeTool::new(
        CompositeToolMetadata {
            name: name.into(),
            description: "A test chain".into(),
            input_schema: Object::new(),
            chain_metadata: metadata,
            resilience_config: resilience.map(|r| convert::resilience(&parse(r))),
        },
        registry.clone(),
        bus.clone(),
    )
}

// ── storage ──

#[derive(Default)]
pub struct Storage {
    pub instincts: RefCell<Vec<Instinct>>,
    pub trajectories: RefCell<Vec<Trajectory>>,
    /// What `getInstinct` answers.
    pub re_read: RefCell<Option<Instinct>>,
    pub instincts_asked: Cell<usize>,
    pub queries: RefCell<Vec<TrajectoryQuery>>,
    pub created: RefCell<Vec<Instinct>>,
    pub updated: RefCell<Vec<Instinct>>,
}

impl ChainStorage for Storage {
    fn get_instincts(&self, _: &InstinctFilter) -> Result<Vec<Instinct>, AppError> {
        self.instincts_asked.set(self.instincts_asked.get() + 1);
        Ok(self.instincts.borrow().clone())
    }

    fn get_instinct(&self, _: &str) -> Result<Option<Instinct>, AppError> {
        Ok(self.re_read.borrow().clone())
    }

    fn create_instinct(&self, instinct: &Instinct) -> Result<(), AppError> {
        self.created.borrow_mut().push(instinct.clone());
        Ok(())
    }

    fn update_instinct(&self, instinct: &Instinct) -> Result<(), AppError> {
        self.updated.borrow_mut().push(instinct.clone());
        Ok(())
    }

    fn get_trajectories(&self, query: &TrajectoryQuery) -> Result<Vec<Trajectory>, AppError> {
        self.queries.borrow_mut().push(query.clone());
        Ok(self.trajectories.borrow().clone())
    }
}

pub fn instinct(id: &str, name: &str, status: &str, confidence: f64, action: &str) -> Instinct {
    convert::instinct(&obj([
        ("id", s(id)),
        ("name", s(name)),
        ("status", s(status)),
        ("confidence", confidence.into()),
        ("triggerPattern", s("file_read,file_write")),
        ("action", s(action)),
        (
            "stats",
            parse(
                r#"{"timesSuggested":10,"timesApplied":8,"timesFailed":2,"successRate":0.8,"averageExecutionMs":500}"#,
            ),
        ),
        ("createdAt", 1.0.into()),
        ("updatedAt", 1.0.into()),
    ]))
}

/// A trajectory that runs `tools`, every step and the whole ending the same way.
pub fn trajectory(tools: &[&str], success: bool) -> Trajectory {
    convert::trajectory(
        0,
        &obj([
            ("success", success.into()),
            (
                "steps",
                list(
                    tools
                        .iter()
                        .map(|&t| obj([("tool", s(t)), ("ok", success.into())])),
                ),
            ),
        ]),
    )
}

pub fn config(overrides: impl FnOnce(&mut ToolChainConfig)) -> ToolChainConfig {
    let mut config = convert::config(&parse(
        r#"{"enabled":true,"minOccurrences":3,"successRateThreshold":0.8,"maxActive":10,
        "maxAgeDays":30,"llmBudgetPerCycle":5,"minChainLength":2,"maxChainLength":5,
        "detectionIntervalMs":60000,"resilience":{"rollbackEnabled":true,"parallelEnabled":true,
        "maxParallelBranches":4,"compensationTimeoutMs":30000}}"#,
    ));
    overrides(&mut config);
    config
}

// ── provider ──

/// Answers `replies` in order, the last one again after that.
pub struct Provider {
    pub name: String,
    pub replies: Vec<String>,
    pub usage: (f64, f64),
    pub asked: RefCell<Vec<JsString>>,
}

impl Provider {
    pub fn new(replies: &[&str]) -> Self {
        Self {
            name: "mock".to_owned(),
            replies: replies.iter().map(|&r| r.to_owned()).collect(),
            usage: (0.0, 0.0),
            asked: RefCell::default(),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        panic!("not asked for")
    }

    async fn chat(
        &self,
        _: &JsString,
        messages: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let at = self.asked.borrow().len().min(self.replies.len() - 1);
        for message in messages {
            if let ConversationMessage::User(user) = message
                && let UserContent::Text(content) = user.content
            {
                self.asked.borrow_mut().push(content);
            }
        }
        Ok(ProviderResponse {
            text: self.replies[at].as_str().into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: self.usage.0,
                output_tokens: self.usage.1,
                total_tokens: self.usage.0 + self.usage.1,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}
