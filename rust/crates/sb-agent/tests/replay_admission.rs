//! `fixtures/sb-agent/W8-AG1/admission.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use common::*;
use sb_agent::agents::orchestrator::{
    ComplexityThreshold, Orchestrator, SupervisorAdmissionDecision, SupervisorAdmissionRequest,
};
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::PhaseOutcomeTelemetry;
use sb_contracts::agent_core::routing::routing_types::{RoutingPreset, TaskClassification};
use sb_contracts::agents::agent_state::{StepResult, create_initial_state};
use sb_contracts::agents::providers::billed_call::ServedUsage;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, ProviderServedBy,
    TokenUsage, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::supervisor::supervisor_types::WorkerUsageEvent;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::goals::types::{GoalNode, GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::{SupervisorContext, SupervisorResult};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_contracts::traits::NodeSupervisor;
use sb_contracts::types::index::ImageSource;
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_js::JsString;
use sb_js::json::Value;
use sb_kernel::agent_core::control::budget_scope::run_budget;
use sb_kernel::agent_core::routing::provider_router::{
    AvailableProvider as RouterProvider, ProviderManagerRef, ProviderRouter, ProviderRouterOptions,
};
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use sb_replay::Outcome;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::SynthesisParams;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::UsageHandler;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    RoutingProviders, SupervisorAssignment,
};

type Trace = Rc<RefCell<Vec<Value>>>;

fn array(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn js(value: &JsString) -> Value {
    Value::String(value.clone())
}

fn opt(value: Option<&str>) -> Value {
    value.map_or(Value::Null, s)
}

fn content_value(content: &MessageContent) -> Value {
    match content {
        MessageContent::Text { text } => obj(vec![("type", s("text")), ("text", js(text))]),
        MessageContent::Image { source } => {
            let source = match source {
                ImageSource::Base64 { media_type, data } => obj(vec![
                    ("type", s("base64")),
                    ("media_type", s(media_type)),
                    ("data", s(data)),
                ]),
                ImageSource::Url { url } => obj(vec![("type", s("url")), ("url", s(url))]),
            };
            obj(vec![("type", s("image")), ("source", source)])
        }
        MessageContent::ToolUse { id, name, input } => obj(vec![
            ("type", s("tool_use")),
            ("id", id.clone()),
            ("name", s(name)),
            ("input", input.clone()),
        ]),
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => {
            let mut entries = vec![
                ("type", s("tool_result")),
                ("tool_use_id", tool_use_id.clone()),
                ("content", js(content)),
            ];
            if let Some(is_error) = is_error {
                entries.push(("is_error", Value::from(*is_error)));
            }
            obj(entries)
        }
    }
}

fn user_content_value(content: &UserContent) -> Value {
    match content {
        UserContent::Text(text) => js(text),
        UserContent::Blocks(blocks) => array(blocks.iter().map(content_value).collect()),
    }
}

fn messages_value(messages: &[ConversationMessage]) -> Value {
    array(
        messages
            .iter()
            .map(|m| {
                let content = match m {
                    ConversationMessage::User(user) => user_content_value(&user.content),
                    ConversationMessage::Assistant(a) => js(&a.content),
                };
                obj(vec![("role", s(m.role())), ("content", content)])
            })
            .collect(),
    )
}

fn parse_content(v: &Value) -> MessageContent {
    let string = |key| {
        v.get(key)
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_default()
    };
    match text(v, "type").unwrap().as_str() {
        "text" => MessageContent::Text {
            text: string("text"),
        },
        "image" => {
            let source = v.get("source").unwrap();
            MessageContent::Image {
                source: ImageSource::Base64 {
                    media_type: text(source, "media_type").unwrap(),
                    data: text(source, "data").unwrap(),
                },
            }
        }
        "tool_use" => MessageContent::ToolUse {
            id: v.get("id").cloned().unwrap(),
            name: text(v, "name").unwrap(),
            input: v.get("input").cloned().unwrap_or(Value::Undefined),
        },
        "tool_result" => MessageContent::ToolResult {
            tool_use_id: v.get("tool_use_id").cloned().unwrap(),
            content: string("content"),
            is_error: None,
        },
        other => panic!("content {other}"),
    }
}

fn parse_attachment(v: &Value) -> Attachment {
    // The one payload the script uses: the PNG signature.
    let data = v.get("data").and_then(|d| text(d, "$bytes")).map(|b64| {
        assert_eq!(b64, "iVBORw0KGgo=");
        b"\x89PNG\r\n\x1a\n".to_vec()
    });
    Attachment {
        r#type: AttachmentType::parse(&text(v, "type").unwrap()).unwrap(),
        name: text(v, "name").unwrap().into(),
        url: text(v, "url"),
        data,
        mime_type: text(v, "mimeType"),
        size: v.get("size").and_then(Value::as_number),
    }
}

fn parse_tree(v: &Value) -> GoalTree {
    let nodes = list(v, "nodes")
        .iter()
        .map(|pair| {
            let pair = pair.as_array().unwrap();
            let id = pair[0].as_str().unwrap().to_string_lossy();
            let parent = pair[1].as_str().map(JsString::to_string_lossy);
            let node = GoalNode {
                id: id.clone(),
                depth: if parent.is_some() { 1.0 } else { 0.0 },
                parent_id: parent,
                task: JsString::from(format!("do {id}").as_str()),
                depends_on: Vec::new(),
                status: GoalStatus::Pending,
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
        root_id: text(v, "rootId").unwrap(),
        session_id: text(v, "sessionId").unwrap(),
        task_description: JsString::from(text(v, "taskDescription").unwrap().as_str()),
        nodes,
        created_at: 1.0,
        plan_summary: None,
    }
}

fn usage_of(v: &Value) -> TokenUsage {
    let number = |key| v.get(key).and_then(Value::as_number).unwrap();
    TokenUsage {
        input_tokens: number("inputTokens"),
        output_tokens: number("outputTokens"),
        total_tokens: 0.0,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
        cache_read_field: None,
    }
}

fn usage_value(usage: Option<&TokenUsage>) -> Value {
    usage.map_or(Value::Null, |u| {
        obj(vec![
            ("inputTokens", Value::from(u.input_tokens)),
            ("outputTokens", Value::from(u.output_tokens)),
        ])
    })
}

fn served_of(v: &Value) -> ProviderServedBy {
    ProviderServedBy {
        provider: text(v, "provider").unwrap(),
        model: text(v, "model"),
    }
}

/// A provider that records its calls in the shared trace.
struct Traced {
    name: String,
    vision: bool,
    spec: Value,
    trace: Trace,
    /// The admission script names the provider in the call; the synthesis script does not.
    named: bool,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Traced {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn capabilities(
        &self,
    ) -> sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities {
        capabilities(self.vision)
    }
    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let mut call = vec![s("chat")];
        if self.named {
            call.push(s(&self.name));
        }
        call.push(js(system_prompt));
        call.push(messages_value(&messages));
        self.trace.borrow_mut().push(array(call));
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
        out.usage = self.spec.get("usage").map(usage_of);
        out.served_by = self.spec.get("servedBy").map(served_of);
        Ok(out)
    }
}

struct Manager {
    main: Rc<Traced>,
    seer: Rc<Traced>,
    candidates: Vec<(String, bool)>,
}

impl PickedProviders for Manager {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("mock".to_owned()),
            model: Some("default".to_owned()),
            selection_mode: None,
        }))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(vec![AvailableProvider {
            name: "mock".to_owned(),
            default_model: Some("default".to_owned()),
        }])
    }
}

impl EngineProviderManager for Manager {}

impl RoutingProviders for Manager {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self.main.clone())
    }
    fn get_provider_by_name(
        &self,
        name: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        let provider = if name == "seer" {
            &self.seer
        } else {
            &self.main
        };
        Ok(Some(provider.clone()))
    }
    fn list_execution_candidates(&self, _: &str) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self
            .candidates
            .iter()
            .map(|(name, _)| AvailableProvider {
                name: name.clone(),
                default_model: Some(format!("{name}-1")),
            })
            .collect())
    }
    fn get_provider_capabilities(
        &self,
        name: &str,
        _: Option<&str>,
    ) -> Result<Option<ProviderCapabilities>, AppError> {
        Ok(self
            .candidates
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, vision)| capabilities(*vision)))
    }
}

impl ProviderManagerRef for Manager {
    fn list_available(&self) -> Result<Vec<RouterProvider>, AppError> {
        Ok(vec![RouterProvider {
            name: "mock".to_owned(),
            label: "mock".to_owned(),
            default_model: "default".to_owned(),
            ..RouterProvider::default()
        }])
    }
}

struct Brain {
    spec: Value,
    usage: bool,
    hands_on: bool,
    trace: Trace,
}

#[async_trait::async_trait(?Send)]
impl NodeSupervisor for Brain {
    fn should_execute(&self, task: String, goal_tree: Option<GoalTree>) -> Result<bool, AppError> {
        self.trace.borrow_mut().push(array(vec![
            s("shouldExecute"),
            s(&task),
            goal_tree.map_or(Value::Null, |t| Value::from(t.nodes.len() as f64)),
        ]));
        Ok(self
            .spec
            .get("should")
            .and_then(Value::as_bool)
            .unwrap_or(true))
    }

    async fn execute(
        &self,
        task: String,
        context: SupervisorContext,
    ) -> Result<Option<SupervisorResult>, AppError> {
        let e = &context.envelope;
        let count = |n: Option<usize>| n.map_or(Value::Null, |n| Value::from(n as f64));
        self.trace.borrow_mut().push(array(vec![
            s("execute"),
            s(&task),
            obj(vec![
                ("chatId", s(&e.chat_id)),
                ("channelType", opt(e.channel_type.as_deref())),
                ("userId", opt(e.user_id.as_deref())),
                ("conversationId", opt(e.conversation_id.as_deref())),
                ("taskRunId", opt(e.task_run_id.as_deref())),
                ("attachments", count(e.attachments.as_ref().map(Vec::len))),
                (
                    "userContent",
                    e.user_content
                        .as_ref()
                        .map_or(Value::Null, user_content_value),
                ),
                (
                    "planningPrompt",
                    context.planning_prompt.as_ref().map_or(Value::Null, js),
                ),
                (
                    "goalTree",
                    count(context.goal_tree.as_ref().map(|t| t.nodes.len())),
                ),
                (
                    "budget",
                    context.run_budget.as_ref().map_or(Value::Null, |held| {
                        let scoped = run_budget().is_some_and(|open| Rc::ptr_eq(&open, held));
                        s(if scoped { "scoped" } else { "unscoped" })
                    }),
                ),
            ]),
        ]));
        if self.hands_on {
            (e.on_usage.as_ref().unwrap())(WorkerUsageEvent {
                provider: "node-provider".to_owned(),
                model: None,
                input_tokens: 2.0,
                output_tokens: 1.0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
            })
            .unwrap();
        }
        if self.usage {
            let sink = context.on_planning_usage.as_ref().unwrap();
            sink(ServedUsage {
                provider: "planner-provider".to_owned(),
                model: Some("planner-model".to_owned()),
                usage: usage_of(&obj(vec![
                    ("inputTokens", Value::from(7.0)),
                    ("outputTokens", Value::from(3.0)),
                ])),
            })
            .unwrap();
        }
        if let Some(message) = text(&self.spec, "throws") {
            return Err(AppError::new(message));
        }
        let result = match self.spec.get("result") {
            Some(Value::Null) => return Ok(None),
            Some(result) => result.clone(),
            None => obj(vec![
                ("success", Value::from(true)),
                ("output", s("supervised")),
            ]),
        };
        Ok(Some(SupervisorResult {
            success: truthy(&result, "success"),
            output: result
                .get("output")
                .and_then(Value::as_str)
                .cloned()
                .unwrap(),
            total_nodes: 0.0,
            succeeded: 0.0,
            failed: 0.0,
            blocked: 0.0,
            skipped: 0.0,
            total_cost: 0.0,
            total_duration: 0.0,
            node_results: Vec::new(),
            partial: false,
            verification: None,
        }))
    }
}

fn decision_value(decision: &SupervisorAdmissionDecision) -> Value {
    let mut entries = vec![
        ("path", s(decision.path())),
        ("reason", s(decision.reason().as_str())),
    ];
    if let SupervisorAdmissionDecision::Supervisor(result) = decision {
        entries.push(("success", Value::from(result.success)));
        entries.push(("output", js(&result.output)));
    }
    obj(entries)
}

fn filtered_logs() -> Value {
    let all = logs();
    array(
        all.as_array()
            .unwrap()
            .iter()
            .filter(|line| {
                let line = line.as_str().unwrap().to_string_lossy();
                line.starts_with("warn") || line.starts_with("debug|Supervisor")
            })
            .cloned()
            .collect(),
    )
}

async fn admission(input: Value) -> Value {
    mark();
    let trace: Trace = Trace::default();
    let sent = Rc::<Sent>::default();
    let spec = input
        .get("provider")
        .cloned()
        .unwrap_or_else(|| obj(vec![("vision", Value::from(false)), ("reply", s(""))]));
    let main = Rc::new(Traced {
        name: "mock".to_owned(),
        vision: truthy(&spec, "vision"),
        spec,
        trace: trace.clone(),
        named: true,
    });
    let seer = Rc::new(Traced {
        name: "seer".to_owned(),
        vision: !truthy(&input, "seerBlind"),
        spec: obj(input
            .get("seer")
            .map(|v| vec![("reply", v.clone())])
            .unwrap_or_default()),
        trace: trace.clone(),
        named: true,
    });
    let manager = Rc::new(Manager {
        main,
        seer,
        candidates: list(&input, "candidates")
            .iter()
            .map(|c| (text(c, "name").unwrap(), truthy(c, "vision")))
            .collect(),
    });
    let channel = Rc::clone(&sent);
    let mut opts = options(manager.clone(), Vec::new(), channel, "/project");
    if truthy(&input, "channelFails") {
        opts.channel = Rc::new(Broken);
    }
    if input.get("brain") != Some(&Value::Null) {
        opts.supervisor_brain = Some(Rc::new(Brain {
            spec: input
                .get("brain")
                .cloned()
                .unwrap_or_else(|| obj(Vec::new())),
            usage: truthy(&input, "usage"),
            hands_on: truthy(&input, "onUsage"),
            trace: trace.clone(),
        }));
    }
    if text(&input, "threshold").as_deref() == Some("moderate") {
        opts.supervisor_complexity_threshold = Some(ComplexityThreshold::Moderate);
    }
    let heard = trace.clone();
    let on_usage: Option<UsageHandler> = truthy(&input, "onUsage").then(|| {
        Rc::new(move |e: TaskUsageEvent| {
            heard.borrow_mut().push(array(vec![
                s("onUsage"),
                s(&e.provider),
                Value::from(e.input_tokens),
                Value::from(e.output_tokens),
            ]));
            Ok(())
        }) as UsageHandler
    });
    let usage = trace.clone();
    let given = on_usage.clone();
    opts.test_hooks.record_provider_usage =
        Some(Rc::new(move |provider, spent, handler, model| {
            let passed = handler
                .zip(given.as_ref())
                .is_some_and(|(a, b)| Rc::ptr_eq(a, b));
            usage.borrow_mut().push(array(vec![
                s("usage"),
                s(provider),
                usage_value(spent),
                opt(model),
                Value::from(passed),
            ]));
        }));
    let o = Orchestrator::new(opts).unwrap();

    let params = input.get("params").unwrap();
    let mut request = SupervisorAdmissionRequest {
        prompt: params
            .get("prompt")
            .and_then(Value::as_str)
            .cloned()
            .unwrap(),
        chat_id: text(params, "chatId").unwrap(),
        channel_type: text(params, "channelType"),
        user_id: text(params, "userId"),
        conversation_id: text(params, "conversationId"),
        task_run_id: text(params, "taskRunId"),
        goal_tree: params.get("goalTree").map(parse_tree),
        user_content: params.get("userContent").map(|c| match c.as_array() {
            Some(blocks) => UserContent::Blocks(blocks.iter().map(parse_content).collect()),
            None => UserContent::Text(c.as_str().cloned().unwrap()),
        }),
        attachments: params
            .get("attachments")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(parse_attachment).collect()),
        on_usage,
        ..SupervisorAdmissionRequest::default()
    };
    if truthy(&input, "aborted") {
        let controller = sb_rt::AbortController::new();
        controller.abort(sb_rt::AbortReason::Aborted);
        request.signal = Some(controller.signal().clone());
    }
    if let Some(report) = input.get("report") {
        let fails = report.as_str().is_some();
        let trace = trace.clone();
        request.report_update = Some(Rc::new(move |note| {
            trace.borrow_mut().push(array(vec![s("report"), js(&note)]));
            Some(Box::pin(std::future::ready(if fails {
                Err(AppError::new("no monitor"))
            } else {
                Ok(())
            })))
        }));
    }
    if let Some(activation) = text(&input, "activation") {
        let trace = trace.clone();
        request.on_activated = Some(Rc::new(move |narrative| {
            trace.borrow_mut().push(array(vec![
                s("activated"),
                obj(vec![
                    ("language", s(narrative.language.as_str())),
                    ("narrative", js(&narrative.narrative)),
                    ("markdown", js(&narrative.markdown)),
                ]),
            ]));
            Box::pin(std::future::ready(if activation == "throw" {
                Err(AppError::new("ui"))
            } else {
                Ok(())
            }))
        }));
    }
    if truthy(&input, "busy") {
        o.hold_supervisor_scope_for_tests(
            &request.chat_id,
            request.channel_type.as_deref(),
            request.conversation_id.as_deref(),
        )
        .unwrap();
    }
    let decision = o
        .clone()
        .evaluate_supervisor_admission(request)
        .await
        .unwrap();
    let calls = trace.borrow().clone();
    let sent = sent.0.borrow().clone();
    let o_scopes = o.supervisor_scope_names_for_tests();
    obj(vec![
        ("decision", decision_value(&decision)),
        ("calls", array(calls)),
        ("sent", array(sent)),
        ("scopes", strings(o_scopes)),
        ("logs", filtered_logs()),
    ])
}

/// A channel that is gone.
struct Broken;

#[async_trait::async_trait(?Send)]
impl IChannelSender for Broken {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Err(AppError::new("channel gone"))
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Err(AppError::new("channel gone"))
    }
}

impl Channel for Broken {}

fn assignment_value(a: &SupervisorAssignment) -> Value {
    array(vec![
        s(a.role.as_str()),
        s(&a.provider_name),
        opt(a.model_id.as_deref()),
        a.served_by.as_ref().map_or(Value::Null, |served| {
            let mut entries = vec![("provider", s(&served.provider))];
            if let Some(model) = &served.model {
                entries.push(("model", s(model)));
            }
            obj(entries)
        }),
    ])
}

fn task_value(task: TaskClassification) -> Value {
    obj(vec![
        ("type", s(task.r#type.as_str())),
        ("complexity", s(task.complexity.as_str())),
        ("criticality", s(task.criticality.as_str())),
    ])
}

async fn synthesis(input: Value) -> Value {
    let trace: Trace = Trace::default();
    let provider = Rc::new(Traced {
        name: "mock".to_owned(),
        vision: false,
        spec: input.clone(),
        trace: trace.clone(),
        named: false,
    });
    let manager = Rc::new(Manager {
        main: provider.clone(),
        seer: provider.clone(),
        candidates: Vec::new(),
    });
    let mut opts = options(manager.clone(), Vec::new(), Rc::default(), "/project");
    opts.streaming_enabled = Some(false);
    if !truthy(&input, "noRouter") {
        opts.provider_router = Some(Rc::new(ProviderRouter::new(
            manager,
            RoutingPreset::Balanced,
            ProviderRouterOptions::default(),
        )));
    }
    let calls = trace.clone();
    opts.test_hooks.record_execution_trace = Some(Rc::new(move |p| {
        let mut entries = vec![
            ("chatId", opt(p.chat_id.as_deref())),
            ("identityKey", s(&p.identity_key)),
            ("assignment", assignment_value(&p.assignment)),
            ("phase", s(p.phase.as_str())),
        ];
        if let Some(source) = p.source {
            entries.push(("source", s(source.as_str())));
        }
        entries.push(("task", task_value(p.task)));
        // Absent in every case so far: what appears here must fail the replay.
        if let Some(reason) = &p.reason {
            entries.push(("reason", s(reason)));
        }
        if let Some(id) = &p.task_run_id {
            entries.push(("taskRunId", s(id)));
        }
        calls
            .borrow_mut()
            .push(array(vec![s("trace"), obj(entries)]));
    }));
    let calls = trace.clone();
    opts.test_hooks.record_phase_outcome = Some(Rc::new(move |p| {
        let mut entries = vec![
            ("chatId", opt(p.chat_id.as_deref())),
            ("identityKey", s(&p.identity_key)),
            ("assignment", assignment_value(&p.assignment)),
            ("phase", s(p.phase.as_str())),
        ];
        if let Some(source) = p.source {
            entries.push(("source", s(source.as_str())));
        }
        entries.push(("status", s(p.status.as_str())));
        entries.push(("task", task_value(p.task)));
        if let Some(reason) = &p.reason {
            entries.push(("reason", js(reason)));
        }
        entries.push((
            "telemetry",
            p.telemetry.as_ref().map_or_else(undefined, telemetry_value),
        ));
        if let Some(id) = &p.task_run_id {
            entries.push(("taskRunId", s(id)));
        }
        if let Some(awaits) = p.awaits_owner {
            entries.push(("awaitsOwner", Value::from(awaits)));
        }
        calls
            .borrow_mut()
            .push(array(vec![s("outcome"), obj(entries)]));
    }));
    let calls = trace.clone();
    opts.test_hooks.record_provider_usage = Some(Rc::new(move |provider, spent, _, model| {
        calls.borrow_mut().push(array(vec![
            s("usage"),
            s(provider),
            usage_value(spent),
            opt(model),
        ]));
    }));
    let o = Orchestrator::new(opts).unwrap();
    let prompt = input
        .get("prompt")
        .and_then(Value::as_str)
        .cloned()
        .unwrap();
    let mut strategy = o
        .fixed_strategy_for_tests(
            &prompt.to_string_lossy(),
            "identity-1",
            "mock",
            Some("default"),
            provider,
        )
        .unwrap();
    let role_prompts = [
        &strategy.planner,
        &strategy.executor,
        &strategy.reviewer,
        &strategy.synthesizer,
    ]
    .map(|a| js(&o.role_prompt_for_tests(&strategy, a).unwrap()));
    strategy.uses_multiple_providers = !truthy(&input, "single");
    let task = task_value(strategy.task);
    let catalog = array(vec![
        strategy
            .planner
            .assignment_version
            .map_or(Value::Null, Value::from),
        opt(strategy.planner.catalog_version.as_deref()),
    ]);
    let steps = input.get("steps").and_then(Value::as_number).unwrap_or(0.0) as usize;
    let mut state = create_initial_state(JsString::new());
    state.plan = input.get("plan").and_then(Value::as_str).cloned();
    state.step_results = (0..steps)
        .map(|i| StepResult {
            tool_name: format!("tool_{i}"),
            success: i % 3 != 0,
            summary: JsString::from(format!("step {i} said 😀").as_str()),
            timestamp: 0.0,
            error_category: None,
            input_signature: None,
            target_path: None,
            command: None,
        })
        .collect();
    let visible = o
        .synthesize_for_tests(SynthesisParams {
            chat_id: "chat-1".to_owned(),
            identity_key: "identity-1".to_owned(),
            prompt,
            draft: input.get("draft").and_then(Value::as_str).cloned().unwrap(),
            agent_state: state,
            strategy,
            system_prompt: JsString::from("SYSTEM"),
            usage_handler: None,
        })
        .await
        .unwrap();
    let calls = trace.borrow().clone();
    obj(vec![
        ("visible", js(&visible)),
        ("task", task),
        ("rolePrompts", array(role_prompts.to_vec())),
        ("catalog", catalog),
        ("calls", array(calls)),
    ])
}

#[test]
fn the_recorded_admissions_and_syntheses_replay_equal() {
    let logs = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/admission.log", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W8-AG1/admission.json");
    let cases = sb_replay::load(&fixture).unwrap();
    let report = sb_replay::replay(&cases, |case| {
        let (op, input) = (case.op.clone(), case.input.clone());
        Outcome::Ok(
            sb_rt::run(async move {
                match op.as_str() {
                    "admission" => admission(input).await,
                    "synthesis" => synthesis(input).await,
                    other => panic!("unknown op {other}"),
                }
            })
            .unwrap(),
        )
    });
    assert!(report.failed == 0, "{report}");
}

/// A property the original's literal has and leaves `undefined`.
fn undefined() -> Value {
    obj(vec![("$js", s("undefined"))])
}

/// The literal of `buildPhaseOutcomeTelemetry`: every property is there.
fn telemetry_value(t: &PhaseOutcomeTelemetry) -> Value {
    let text = |v: &Option<String>| v.as_deref().map_or_else(undefined, s);
    let number = |v: Option<f64>| v.map_or_else(undefined, Value::Number);
    obj(vec![
        (
            "verifierDecision",
            t.verifier_decision
                .map_or_else(undefined, |d| s(d.as_str())),
        ),
        ("retryCount", number(t.retry_count)),
        ("rollbackDepth", number(t.rollback_depth)),
        ("failureFingerprint", text(&t.failure_fingerprint)),
        (
            "projectWorldFingerprint",
            text(&t.project_world_fingerprint),
        ),
        ("inputTokens", number(t.input_tokens)),
        ("outputTokens", number(t.output_tokens)),
    ])
}
