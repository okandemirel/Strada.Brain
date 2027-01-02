//! The orchestrator as the gate tests of the original build it: mock tools, a channel that keeps
//! the confirmations it was asked, and `executeToolCalls` through the test hook.

#![allow(clippy::unwrap_used, dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_agent::agents::orchestrator::{
    Orchestrator, OrchestratorChannel, OrchestratorOptions, TaskExecutionContext,
};
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolCategory, ToolContext, ToolExecutionResult, ToolMetadata, ToolRiskLevel,
};
use sb_contracts::agents::tools::tool_interface::{ITool, null_input_error};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelInteractive, IChannelSender, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ToolExecutionMode, ToolExecutionOptions,
};

use crate::common::{Providers, Scripted, response};

/// A logger for the process, and a runtime for the body.
pub fn run<F: std::future::Future<Output = ()> + 'static>(body: F) {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/gates.log", logs.path())).unwrap();
    sb_rt::run(body).unwrap();
}

pub fn json(text: &str) -> Value {
    sb_js::json::parse(text).unwrap()
}

pub fn object(value: &Value) -> Object {
    value.as_object().cloned().unwrap_or_default()
}

/// An object of string members.
pub fn fields(members: &[(&str, &str)]) -> Value {
    let mut object = Object::new();
    for (key, value) in members {
        object.insert(*key, Value::from(*value));
    }
    Value::Object(object)
}

pub fn path_input(path: &str) -> Value {
    fields(&[("path", path)])
}

/// `{ operations: [{ tool, input }] }`.
pub fn batch(operations: &[(&str, Value)]) -> Value {
    let operations = operations
        .iter()
        .map(|(tool, input)| {
            let mut object = Object::new();
            object.insert("tool", Value::from(*tool));
            object.insert("input", input.clone());
            Value::Object(object)
        })
        .collect();
    let mut object = Object::new();
    object.insert("operations", Value::Array(operations));
    Value::Object(object)
}

pub fn call(id: &str, name: &str, input: Value) -> ToolCall {
    ToolCall {
        id: Value::from(id),
        name: name.to_owned().into(),
        input,
        provider_metadata: None,
    }
}

pub fn ok(content: &str) -> Result<ToolExecutionResult, AppError> {
    Ok(ToolExecutionResult {
        content: content.into(),
        is_error: None,
        metadata: None,
    })
}

pub fn failed(content: &str) -> Result<ToolExecutionResult, AppError> {
    Ok(ToolExecutionResult {
        content: content.into(),
        is_error: Some(true),
        metadata: None,
    })
}

pub type Body =
    Rc<dyn Fn(Object, ToolContext) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>>>;

/// `vi.fn()` as a tool: what it was given, and what it does.
pub struct Mock {
    pub name: String,
    /// `metadata.isReadOnly`, where the tool declares itself.
    pub declares: Option<bool>,
    pub schema: Object,
    pub ran: RefCell<Vec<Object>>,
    pub body: RefCell<Body>,
}

impl Mock {
    /// A tool that answers `content`.
    pub fn answering(name: &str, content: &'static str) -> Rc<Self> {
        Self::new(
            name,
            Rc::new(move |_, _| Box::pin(std::future::ready(ok(content)))),
        )
    }

    pub fn new(name: &str, body: Body) -> Rc<Self> {
        Rc::new(Self {
            name: name.to_owned(),
            declares: None,
            schema: object(&json(r#"{"type":"object","properties":{}}"#)),
            ran: RefCell::default(),
            body: RefCell::new(body),
        })
    }

    pub fn declared(name: &str, is_read_only: bool) -> Rc<Self> {
        let mut tool = Rc::into_inner(Self::answering(name, "ran")).unwrap();
        tool.declares = Some(is_read_only);
        Rc::new(tool)
    }

    /// From now on the tool answers this.
    pub fn answers(&self, result: Result<ToolExecutionResult, AppError>) {
        let result = result.map(|r| (r.content, r.is_error, r.metadata));
        *self.body.borrow_mut() = Rc::new(move |_, _| {
            let result = result
                .clone()
                .map(|(content, is_error, metadata)| ToolExecutionResult {
                    content,
                    is_error,
                    metadata,
                });
            Box::pin(std::future::ready(result))
        });
    }

    pub fn calls(&self) -> usize {
        self.ran.borrow().len()
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Mock {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn description(&self) -> String {
        self.name.clone()
    }
    fn input_schema(&self) -> Object {
        self.schema.clone()
    }
    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.ran.borrow_mut().push(input.clone());
        let body = self.body.borrow().clone();
        body(input, context).await
    }
}

impl ITool for Mock {
    /// The browser tool answers `null` itself: it counts the call before it reads `action`.
    fn execute_raw(
        &self,
        input: &Value,
        _context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        (self.name == "browser_automation" && *input == Value::Null)
            .then(|| Box::pin(async { Err(null_input_error("action")) }) as LocalFuture<'_, _>)
    }

    fn metadata(&self) -> Option<ToolMetadata> {
        self.declares.map(|is_read_only| ToolMetadata {
            name: self.name.clone(),
            description: self.name.clone(),
            category: ToolCategory::File,
            risk_level: ToolRiskLevel::Safe,
            is_read_only,
            requires_confirmation: false,
            examples: None,
            version: None,
            author: None,
            dependencies: None,
            tags: None,
        })
    }
}

pub fn held(tools: &[&Rc<Mock>]) -> Vec<Rc<dyn ITool>> {
    tools
        .iter()
        .map(|tool| Rc::clone(tool) as Rc<dyn ITool>)
        .collect()
}

/// `requestConfirmation: vi.fn().mockResolvedValue("Yes")`.
pub struct Confirmer {
    pub asked: RefCell<Vec<ConfirmationRequest>>,
    pub default: RefCell<String>,
    pub once: RefCell<VecDeque<String>>,
    pub count: Cell<usize>,
}

impl Default for Confirmer {
    fn default() -> Self {
        Self {
            asked: RefCell::default(),
            default: RefCell::new("Yes".to_owned()),
            once: RefCell::default(),
            count: Cell::default(),
        }
    }
}

impl Confirmer {
    pub fn answer(&self, answer: &str) {
        *self.default.borrow_mut() = answer.to_owned();
    }

    pub fn answer_once(&self, answer: &str) {
        self.once.borrow_mut().push_back(answer.to_owned());
    }

    pub fn times(&self) -> usize {
        self.asked.borrow().len()
    }

    pub fn clear(&self) {
        self.asked.borrow_mut().clear();
    }

    pub fn details(&self) -> String {
        self.asked.borrow()[0]
            .details
            .as_ref()
            .unwrap()
            .as_str()
            .unwrap()
            .to_string_lossy()
    }

    pub fn question(&self) -> String {
        self.asked.borrow()[0].question.to_string_lossy()
    }
}

struct Ui(Rc<Confirmer>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Ui {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Ui {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        self.0.asked.borrow_mut().push(req);
        let once = self.0.once.borrow_mut().pop_front();
        let answer = once.unwrap_or_else(|| self.0.default.borrow().clone());
        Ok(answer.as_str().into())
    }
}

impl Channel for Ui {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

/// The options of an orchestrator over these tools. `scratch` takes what failed tools archive.
pub fn options(
    tools: Vec<Rc<dyn ITool>>,
    confirmer: &Rc<Confirmer>,
    project_path: &str,
    scratch: &TempDir,
) -> OrchestratorOptions {
    let provider = Scripted::new("mock", false, || Ok(response("Hello!".into())));
    let channel: Rc<dyn OrchestratorChannel> = Rc::new(Ui(Rc::clone(confirmer)));
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let mut options = OrchestratorOptions::new(
        Rc::new(Providers(provider)),
        tools,
        channel,
        project_path.to_owned(),
        health,
    );
    let mut env = sb_log::runtime_paths::Env::new();
    env.insert(
        "STRADA_TOOL_FAILURE_DIR".to_owned(),
        format!("{}/tool-failures", scratch.path()),
    );
    options.env = Some(Rc::new(env));
    crate::common::with_write_host(&mut options);
    options
}

/// An orchestrator with the confirmations on or off, and what outlives it in the test.
pub struct Host {
    pub orch: Rc<Orchestrator>,
    pub confirmer: Rc<Confirmer>,
    pub scratch: TempDir,
}

pub fn host_with(
    tools: Vec<Rc<dyn ITool>>,
    project_path: &str,
    change: impl FnOnce(&mut OrchestratorOptions),
) -> Host {
    let scratch = TempDir::new().unwrap();
    let confirmer = Rc::new(Confirmer::default());
    let mut options = options(tools, &confirmer, project_path, &scratch);
    change(&mut options);
    Host {
        orch: Orchestrator::new(options).unwrap(),
        confirmer,
        scratch,
    }
}

pub fn host(tools: &[&Rc<Mock>]) -> Host {
    host_with(held(tools), "/tmp/test-project", |_| {})
}

pub fn mode(mode: ToolExecutionMode) -> ToolExecutionOptions {
    ToolExecutionOptions {
        mode: Some(mode),
        ..ToolExecutionOptions::default()
    }
}

pub fn background() -> ToolExecutionOptions {
    mode(ToolExecutionMode::Background)
}

pub fn interactive() -> ToolExecutionOptions {
    mode(ToolExecutionMode::Interactive)
}

pub async fn execute(
    orch: &Rc<Orchestrator>,
    chat_id: &str,
    calls: Vec<ToolCall>,
    options: ToolExecutionOptions,
) -> Vec<ToolResult> {
    orch.execute_tool_calls_for_tests(chat_id, calls, options)
        .await
        .unwrap()
}

/// One call, its one result.
pub async fn one(
    orch: &Rc<Orchestrator>,
    chat_id: &str,
    name: &str,
    input: Value,
    options: ToolExecutionOptions,
) -> ToolResult {
    let mut results = execute(orch, chat_id, vec![call("tc1", name, input)], options).await;
    assert_eq!(results.len(), 1);
    results.remove(0)
}

pub fn content(result: &ToolResult) -> String {
    result.content.to_string_lossy()
}

pub fn is_error(result: &ToolResult) -> bool {
    result.is_error == Some(true)
}

/// `orch.withTaskExecutionContext({ chatId, taskRunId, identityKey }, run)`.
pub async fn in_run<T, F>(
    orch: &Rc<Orchestrator>,
    chat_id: &str,
    task_run_id: &str,
    run: impl FnOnce() -> F + 'static,
) -> T
where
    T: Clone + 'static,
    F: std::future::Future<Output = T> + 'static,
{
    let context = TaskExecutionContext {
        chat_id: chat_id.to_owned(),
        task_run_id: Some(task_run_id.to_owned()),
        identity_key: Some("identity-1".to_owned()),
        ..TaskExecutionContext::default()
    };
    Rc::clone(orch)
        .with_task_execution_context(context, move || {
            let running = run();
            async move { Ok(running.await) }
        })
        .await
        .unwrap()
}

pub struct Lease(pub String);

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        String::new()
    }
    fn lease_root(&self) -> String {
        self.0.clone()
    }
    fn path(&self) -> String {
        self.0.clone()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        Err(AppError::new("no lease is committed"))
    }
    async fn release(&self) -> Result<(), AppError> {
        Ok(())
    }
}
