//! `gates` of `fixtures/sb-agent/W8-AG2/held.ts`: the calls of one or more model turns, driven
//! straight through `execute_tool_calls`.

pub mod awaits;
mod chains;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_agent::agents::orchestrator::{
    Orchestrator, OrchestratorChannel, OrchestratorOptions, TaskExecutionContext,
    WorkerToolMetadata,
};
use sb_contracts::AppError;
use sb_contracts::agents::agent_state::{AgentPhase, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, TokenUsage, ToolCall,
    ToolDefinition, ToolResult,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolCategory, ToolContext, ToolExecutionResult, ToolMetadata, ToolRiskLevel,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelInteractive, IChannelSender, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::tasks::types::GoalContext;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;
use sb_rt::{AbortController, AbortReason, BusListener, Event, Handled};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ToolExecutionMode, ToolExecutionOptions,
};

use crate::common::{
    Providers, capabilities, list, logs, mark, obj, response, s, text, truthy, with_write_host,
};
use crate::turns::{mask, replace_all, ticker};

fn js(text: &JsString) -> Value {
    Value::String(text.clone())
}

/// Where the scripted parts write, and what they cancel.
#[derive(Clone)]
struct Seen {
    trace: Rc<RefCell<Vec<Value>>>,
    ticks: Rc<RefCell<Box<dyn Fn() -> Value>>>,
    counted: bool,
    abort: Rc<AbortController>,
    cancel_on: Option<String>,
}

impl Seen {
    fn push(&self, line: Vec<Value>) {
        self.trace.borrow_mut().push(Value::Array(line));
    }
    fn at(&self) -> Value {
        if self.counted {
            (self.ticks.borrow())()
        } else {
            Value::Null
        }
    }
    fn point(&self, name: &str) {
        if self.cancel_on.as_deref() == Some(name) {
            self.push(vec![s("cancel")]);
            self.abort.abort(AbortReason::Aborted);
        }
    }
}

struct Reviewer {
    seen: Seen,
    replies: Vec<Value>,
    next: Cell<usize>,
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
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.seen.push(vec![s("chat"), self.seen.at()]);
        self.seen.point("chat");
        let reply = self.replies.get(self.next.replace(self.next.get() + 1));
        if let Some(message) = reply.and_then(|r| text(r, "throws")) {
            return Err(AppError::new(message));
        }
        let said = reply.and_then(|r| text(r, "text")).unwrap_or_default();
        let mut response = response(said.as_str().into());
        response.usage = Some(TokenUsage {
            input_tokens: 1.0,
            output_tokens: 1.0,
            total_tokens: 2.0,
            ..TokenUsage::default()
        });
        Ok(response)
    }
}

struct Person {
    seen: Seen,
    answers: Option<Vec<String>>,
    next: Cell<usize>,
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Person {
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
impl IChannelInteractive for Person {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        self.seen.push(vec![
            s("confirm"),
            js(&req.question),
            Value::Array(req.options.iter().map(js).collect()),
            req.details.as_ref().map_or(Value::Null, js),
            req.user_id.as_deref().map_or(Value::Null, s),
            self.seen.at(),
        ]);
        self.seen.point("confirm");
        let answers = self.answers.as_deref().unwrap_or_default();
        let answer = answers.get(self.next.replace(self.next.get() + 1));
        let answer = answer.map_or("No", String::as_str);
        match answer.strip_prefix('!') {
            Some(message) => Err(AppError::new(message)),
            None => Ok(answer.into()),
        }
    }
}

impl Channel for Person {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        self.answers.is_some().then_some(self)
    }
}

struct Scripted {
    seen: Seen,
    name: String,
    given: Value,
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Scripted {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn description(&self) -> String {
        format!("the {} tool", self.name)
    }
    fn input_schema(&self) -> Object {
        let mut schema = Object::new();
        schema.insert("type", s("object"));
        schema.insert("properties", Value::Object(Object::new()));
        schema
    }
    async fn execute(
        &self,
        input: Object,
        _: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let seen = &self.seen;
        seen.push(vec![
            s("tool"),
            s(&self.name),
            Value::Object(input),
            seen.at(),
        ]);
        seen.point(&self.name);
        let waits = self.given.get("waits").and_then(Value::as_number);
        for _ in 0..waits.unwrap_or(0.0) as usize {
            sb_rt::yield_now().await;
        }
        seen.push(vec![s("ran"), s(&self.name), seen.at()]);
        if let Some(message) = text(&self.given, "throws") {
            return Err(AppError::new(message));
        }
        let content = self.given.get("content").and_then(Value::as_str).cloned();
        Ok(ToolExecutionResult {
            content: content.unwrap_or_else(|| format!("{} done", self.name).as_str().into()),
            is_error: Some(truthy(&self.given, "isError")),
            metadata: None,
        })
    }
}

impl ITool for Scripted {
    fn metadata(&self) -> Option<ToolMetadata> {
        truthy(&self.given, "readOnly").then(|| ToolMetadata {
            name: self.name.clone(),
            description: self.name.clone(),
            category: ToolCategory::File,
            risk_level: ToolRiskLevel::Safe,
            is_read_only: true,
            requires_confirmation: false,
            examples: None,
            version: None,
            author: None,
            dependencies: None,
            tags: None,
        })
    }
}

/// The metadata record the options carry, as its script writes it.
fn metadata(input: &Value) -> Vec<(String, WorkerToolMetadata)> {
    let Some(record) = input.get("metadata").and_then(Value::as_object) else {
        return Vec::new();
    };
    let flag = |v: &Value, key: &str| v.get(key).and_then(Value::as_bool);
    let entries = record.iter().map(|(name, v)| {
        let metadata = WorkerToolMetadata {
            read_only: flag(v, "readOnly"),
            control_plane_only: flag(v, "controlPlaneOnly"),
            requires_bridge: flag(v, "requiresBridge"),
            available: flag(v, "available"),
            availability_reason: text(v, "availabilityReason"),
        };
        (name.to_string_lossy(), metadata)
    });
    entries.collect()
}

fn listen(bus: &WorkspaceBus, seen: &Seen) {
    let trace = seen.clone();
    let listener: BusListener<WorkspaceEvent> = Rc::new(move |event: &WorkspaceEvent| {
        let WorkspaceEvent::MonitorSubstep(p) = event else {
            return Handled::Done(Ok(()));
        };
        let substep = obj(vec![
            ("id", s(&p.substep.id)),
            ("label", js(&p.substep.label)),
            ("status", s(p.substep.status.as_str())),
            ("order", Value::from(p.substep.order)),
        ]);
        trace.push(vec![
            s("ws"),
            s(event.name()),
            obj(vec![
                ("rootId", s(&p.root_id)),
                ("nodeId", s(&p.node_id)),
                ("substep", substep),
            ]),
        ]);
        Handled::Done(Ok(()))
    });
    bus.on("monitor:substep", &listener);
}

fn result(result: &ToolResult) -> Value {
    let mut entries = vec![
        ("toolCallId", result.tool_call_id.clone()),
        ("content", js(&result.content)),
    ];
    if let Some(is_error) = result.is_error {
        entries.push(("isError", Value::Bool(is_error)));
    }
    if let Some(metadata) = &result.metadata {
        entries.push(("metadata", Value::Object(metadata.clone())));
    }
    obj(entries)
}

fn execution(round: &Value, seen: &Seen) -> ToolExecutionOptions {
    let prompt = round.get("prompt").and_then(Value::as_str).cloned();
    ToolExecutionOptions {
        mode: Some(match text(round, "mode").as_deref() {
            Some("interactive") => ToolExecutionMode::Interactive,
            Some("background") => ToolExecutionMode::Background,
            _ => ToolExecutionMode::Delegated,
        }),
        user_id: text(round, "user"),
        identity_key: text(round, "identity"),
        agent_state: text(round, "phase").map(|phase| {
            let mut state = create_initial_state(prompt.clone().unwrap_or_else(|| "work".into()));
            state.phase = AgentPhase::parse(&phase).unwrap();
            state
        }),
        task_prompt: prompt,
        signal: Some(seen.abort.signal().clone()),
        goal_context: round.get("goal").map(|goal| GoalContext {
            root_id: text(goal, "rootId").unwrap(),
            node_id: text(goal, "nodeId").unwrap(),
        }),
        ..ToolExecutionOptions::default()
    }
}

fn calls(round: &Value) -> Vec<ToolCall> {
    let calls = list(round, "calls").iter().map(|call| ToolCall {
        id: call.get("id").cloned().unwrap(),
        name: text(call, "name").unwrap(),
        input: call.get("input").cloned().unwrap(),
        provider_metadata: None,
    });
    calls.collect()
}

pub async fn gates(input: Value) -> Value {
    let project = TempDir::new().unwrap();
    for file in list(&input, "files") {
        let path = format!(
            "{}/{}",
            project.path(),
            file.as_str().unwrap().to_string_lossy()
        );
        std::fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
        std::fs::write(path, "class A {}\n").unwrap();
    }
    mark();
    let seen = Seen {
        trace: Rc::default(),
        ticks: Rc::new(RefCell::new(Box::new(|| Value::Null))),
        counted: truthy(&input, "ticks"),
        abort: Rc::new(AbortController::new()),
        cancel_on: text(&input, "cancelOn"),
    };
    let tools = list(&input, "tools").iter().map(|tool| {
        Rc::new(Scripted {
            seen: seen.clone(),
            name: text(tool, "name").unwrap(),
            given: tool.clone(),
        }) as Rc<dyn ITool>
    });
    let person: Rc<dyn OrchestratorChannel> = Rc::new(Person {
        seen: seen.clone(),
        answers: input.get("confirm").map(|_| {
            let answers = list(&input, "confirm").iter();
            answers
                .map(|a| a.as_str().unwrap().to_string_lossy())
                .collect()
        }),
        next: Cell::default(),
    });
    let reviewer = Reviewer {
        seen: seen.clone(),
        replies: list(&input, "replies").to_vec(),
        next: Cell::default(),
    };
    let mut options = OrchestratorOptions::new(
        Rc::new(Providers(Rc::new(reviewer))),
        tools.collect(),
        person,
        project.path().to_owned(),
        ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
    );
    options.read_only = truthy(&input, "readOnly");
    options.require_confirmation = truthy(&input, "requireConfirmation");
    options.tool_metadata_record = metadata(&input);
    let mut env = sb_log::runtime_paths::Env::new();
    env.insert(
        "STRADA_TOOL_FAILURE_DIR".to_owned(),
        format!("{}/failures", project.path()),
    );
    options.env = Some(Rc::new(env));
    with_write_host(&mut options);
    let orchestrator = Orchestrator::new(options).unwrap();
    let bus = WorkspaceBus::new(|_| {}, sb_rt::date_now);
    listen(&bus, &seen);
    orchestrator.set_workspace_bus(bus);
    chains::hold(&orchestrator, &input);

    let mut results = Vec::new();
    for (i, round) in list(&input, "rounds").iter().enumerate() {
        let chat = text(&input, "chat").unwrap();
        let (host, given, options) = (orchestrator.clone(), calls(round), execution(round, &seen));
        let (at, on) = (seen.clone(), chat.clone());
        let run = move || async move {
            *at.ticks.borrow_mut() = Box::new(ticker());
            let answered = host.execute_tool_calls_for_tests(&on, given, options);
            let answered = sb_rt::start(answered).await.unwrap();
            at.push(vec![s("round"), Value::from(i as f64), at.at()]);
            Value::Array(answered.iter().map(result).collect())
        };
        results.push(match text(round, "run") {
            Some(task_run_id) => {
                let context = TaskExecutionContext {
                    chat_id: chat,
                    task_run_id: Some(task_run_id),
                    identity_key: Some("identity-1".to_owned()),
                    ..TaskExecutionContext::default()
                };
                orchestrator
                    .clone()
                    .with_task_execution_context(context, move || {
                        let running = run();
                        async move { Ok(running.await) }
                    })
                    .await
                    .unwrap()
            }
            None => run().await,
        });
    }
    let out = obj(vec![
        ("trace", Value::Array(seen.trace.borrow().clone())),
        ("results", Value::Array(results)),
        ("logs", logs()),
    ]);
    orchestrator.dispose().await;
    // A kept failure is named after the machine's clock.
    let out = sb_js::json::stringify(&mask(out, &project.path())).unwrap();
    let out = replace_all(
        &out.as_str().into(),
        r#"(?<=<project>\/failures\/)[^"\\]*"#,
        "<file>",
    );
    // Windows' separators, escaped.
    let out = replace_all(
        &out,
        r#"(?<=<project>\\+failures\\+)(?!\\)[^"]*?(?=\\*")"#,
        "<file>",
    );
    sb_js::json::parse(&out.to_string_lossy()).unwrap()
}
