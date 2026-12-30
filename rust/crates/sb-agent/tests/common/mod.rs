//! The orchestrator as the recordings build it.

#![allow(clippy::unwrap_used, dead_code)]

pub mod vault;

use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_memory::memory::unified::user_profile_store::AutonomousDefaultOptions;
use sb_turn::agents::orchestrator_write_gate::ChatWriteHost;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_agent::agents::orchestrator::ag2::TestHooks;
use sb_agent::agents::orchestrator::{
    Orchestrator, OrchestratorChannel, OrchestratorOptions, WorkerToolMetadata,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::get_log_ring_buffer;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;

pub fn s(text: &str) -> Value {
    Value::from(text)
}

pub fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

pub fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).unwrap_or_default()
}

pub fn truthy(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool) == Some(true)
}

pub fn strings<I: IntoIterator<Item = String>>(items: I) -> Value {
    Value::Array(items.into_iter().map(Value::from).collect())
}

pub fn obj(entries: Vec<(&str, Value)>) -> Value {
    let mut object = Object::new();
    for (key, value) in entries {
        object.insert(key, value);
    }
    Value::Object(object)
}

thread_local! {
    static MARKS: Cell<u32> = const { Cell::new(0) };
}

/// Starts a new window of log lines.
pub fn mark() {
    MARKS.set(MARKS.get() + 1);
    sb_log::get_logger()
        .unwrap()
        .debug(format!("test mark {}", MARKS.get()), None)
        .unwrap();
}

/// The log lines since the mark, as the scripts write them; the mark moves here.
pub fn logs() -> Value {
    let all = get_log_ring_buffer();
    let wanted = JsString::from(format!("test mark {}", MARKS.get()).as_str());
    let from = all.iter().rposition(|e| e.message == wanted).unwrap();
    let lines = all[from + 1..].iter().map(|e| {
        format!(
            "{}|{}|{}",
            e.level.name(),
            e.message.to_string_lossy(),
            json::stringify(&Value::Object(e.meta.clone().unwrap_or_default())).unwrap()
        )
    });
    let out = strings(lines);
    mark();
    out
}

pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Object,
}

impl Tool {
    pub fn of(v: &Value) -> Rc<dyn ITool> {
        Rc::new(Tool {
            name: text(v, "name").unwrap(),
            description: text(v, "description").unwrap(),
            schema: v
                .get("inputSchema")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Tool {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn description(&self) -> String {
        self.description.clone()
    }
    fn input_schema(&self) -> Object {
        self.schema.clone()
    }
    async fn execute(
        &self,
        _input: Object,
        _context: ToolContext,
    ) -> Result<sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult, AppError>
    {
        Err(AppError::new("the recordings run no tool"))
    }
}

impl ITool for Tool {}

/// What the channel was sent.
#[derive(Default)]
pub struct Sent(pub RefCell<Vec<Value>>);

pub struct Cli(pub Rc<Sent>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Cli {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.0.0.borrow_mut().push(Value::Array(vec![
            s("text"),
            s(chat_id),
            Value::String(text.clone()),
        ]));
        Ok(())
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.0.0.borrow_mut().push(Value::Array(vec![
            s("markdown"),
            s(chat_id),
            Value::String(markdown.clone()),
        ]));
        Ok(())
    }
}

impl Channel for Cli {}

pub fn capabilities(vision: bool) -> ProviderCapabilities {
    ProviderCapabilities {
        max_tokens: 4096.0,
        streaming: false,
        structured_streaming: false,
        tool_calling: true,
        vision,
        system_prompt: true,
        ..ProviderCapabilities::default()
    }
}

/// A provider that answers what it is told and keeps what it was asked.
pub struct Scripted {
    pub name: String,
    pub vision: bool,
    pub asked: RefCell<Vec<(JsString, Vec<ConversationMessage>)>>,
    pub answer: Box<dyn Fn() -> Result<ProviderResponse, AppError>>,
}

impl Scripted {
    pub fn silent() -> Rc<Self> {
        Self::new("mock", false, || Ok(response(JsString::new())))
    }

    pub fn new(
        name: &str,
        vision: bool,
        answer: impl Fn() -> Result<ProviderResponse, AppError> + 'static,
    ) -> Rc<Self> {
        Rc::new(Self {
            name: name.to_owned(),
            vision,
            asked: RefCell::default(),
            answer: Box::new(answer),
        })
    }
}

pub fn response(text: JsString) -> ProviderResponse {
    ProviderResponse {
        text,
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: None,
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        capabilities(self.vision)
    }
    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.asked
            .borrow_mut()
            .push((system_prompt.clone(), messages));
        (self.answer)()
    }
}

pub struct Providers(pub Rc<dyn IAIProvider>);

impl PickedProviders for Providers {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("mock".to_owned()),
            model: Some("default".to_owned()),
            selection_mode: None,
        }))
    }
}

impl EngineProviderManager for Providers {}

impl RoutingProviders for Providers {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self.0.clone())
    }
    fn get_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(self.0.clone()))
    }
}

pub fn metadata_of(v: &Value) -> WorkerToolMetadata {
    let flag = |key| v.get(key).and_then(Value::as_bool);
    WorkerToolMetadata {
        read_only: flag("readOnly"),
        control_plane_only: flag("controlPlaneOnly"),
        requires_bridge: flag("requiresBridge"),
        available: flag("available"),
        availability_reason: text(v, "availabilityReason"),
    }
}

/// `registerTool` belongs to the second half: this puts in place what the original recorded
/// that it made of each tool. `recorded` holds those `[name, metadata]` pairs; a tool that is
/// not there is one the original refused.
pub fn register_as_recorded(recorded: Rc<RefCell<Vec<Value>>>) -> TestHooks {
    TestHooks {
        register_tool: Some(Rc::new(move |orchestrator: &Orchestrator, tool, _| {
            let name = tool.name();
            let found = recorded.borrow().iter().rev().find_map(|entry| {
                let pair = entry.as_array()?;
                (pair[0].as_str()?.to_string_lossy() == name).then(|| metadata_of(&pair[1]))
            });
            if let Some(metadata) = found {
                orchestrator.put_tool_for_tests(tool, metadata);
            }
            Ok(())
        })),
        ..TestHooks::default()
    }
}

pub fn options(
    providers: Rc<dyn EngineProviderManager>,
    tools: Vec<Rc<dyn ITool>>,
    sent: Rc<Sent>,
    project_path: &str,
) -> OrchestratorOptions {
    let channel: Rc<dyn OrchestratorChannel> = Rc::new(Cli(sent));
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let mut options =
        OrchestratorOptions::new(providers, tools, channel, project_path.to_owned(), health);
    options.read_only = false;
    options.require_confirmation = false;
    options
}

pub fn plain() -> Rc<Orchestrator> {
    let options = options(
        Rc::new(Providers(Scripted::silent())),
        Vec::new(),
        Rc::default(),
        "/project",
    );
    Orchestrator::new(options).unwrap()
}

/// Gives the options the write host `withTaskExecutionContext` asks the second half for.
pub fn with_write_host(opts: &mut OrchestratorOptions) {
    let db = sb_sqlite::Db::spawn().unwrap();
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
}
