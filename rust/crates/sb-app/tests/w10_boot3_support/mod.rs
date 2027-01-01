//! What the ports of W10-BOOT3's boot stage tests share.

#![allow(dead_code, clippy::unwrap_used, clippy::disallowed_methods)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::bootstrap_stages::stage_runtime::tools::StageTools;
use sb_channels::channels::hub::hub_channel::{HubMember, Optional};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::{AppError, LocalFuture};
use sb_extensions::env::ProcessEnv;
use sb_extensions::skills::World;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_nodehost::agents::plugins::plugin_loader::{PluginHost, PluginModule};
use sb_nodehost::core::strada_mcp_tool_loader::McpThrown;
pub use sb_replay::TempDir;
use sb_toolset::core::tool_registry::{StradaMcpLoad, ToolHost, ToolRegistry};

/// Drives the future on the product's executor.
pub fn run<T: 'static>(future: impl Future<Output = T> + 'static) -> T {
    let out = Rc::new(RefCell::new(None));
    let kept = out.clone();
    sb_rt::run(async move {
        let value = future.await;
        *kept.borrow_mut() = Some(value);
    })
    .unwrap();
    out.borrow_mut().take().unwrap()
}

/// The folder's path with its links resolved.
pub fn resolved(folder: &TempDir) -> String {
    let path = sb_log::node_fs::canonicalize(folder.path()).unwrap();
    path.to_str().unwrap().to_owned()
}

/// One call a fake registry received.
#[derive(Clone)]
pub struct Call {
    pub name: String,
    pub input: Object,
    pub context: ToolContext,
}

impl Call {
    /// The input as JSON, to compare whole.
    pub fn json(&self) -> String {
        sb_js::json::stringify(&Value::Object(self.input.clone())).unwrap()
    }
}

type Answer = Box<dyn Fn(&str) -> (JsString, Option<bool>)>;

/// The original's fake registry: the names it offers, one answer per tool, and what it was
/// asked.
pub struct Fake {
    pub names: Vec<String>,
    pub calls: RefCell<Vec<Call>>,
    pub schemas: Vec<(String, Object)>,
    answer: Answer,
}

impl Fake {
    pub fn new(
        names: &[&str],
        answer: impl Fn(&str) -> (JsString, Option<bool>) + 'static,
    ) -> Self {
        Self {
            names: names.iter().map(|n| (*n).to_owned()).collect(),
            calls: RefCell::default(),
            schemas: Vec::new(),
            answer: Box::new(answer),
        }
    }

    /// Every call answers the same.
    pub fn says(names: &[&str], content: &str, is_error: bool) -> Self {
        let content = JsString::from(content);
        Self::new(names, move |_| (content.clone(), is_error.then_some(true)))
    }

    pub fn input(&self, at: usize) -> Object {
        self.calls.borrow()[at].input.clone()
    }

    pub fn inputs(&self) -> Vec<String> {
        self.calls.borrow().iter().map(Call::json).collect()
    }
}

/// The registry as the stage takes it, the test keeping its own handle.
pub struct Shared(pub Rc<Fake>);

pub fn shared(fake: Fake) -> (Rc<Fake>, Rc<dyn StageTools>) {
    let fake = Rc::new(fake);
    let tools: Rc<dyn StageTools> = Rc::new(Shared(fake.clone()));
    (fake, tools)
}

impl StageTools for Shared {
    fn available_tool_names(&self) -> Vec<String> {
        self.0.names.clone()
    }

    fn run(
        &self,
        name: &str,
        input: Object,
        context: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        self.0.calls.borrow_mut().push(Call {
            name: name.to_owned(),
            input,
            context,
        });
        let (content, is_error) = (self.0.answer)(name);
        Box::pin(std::future::ready(Ok(ToolExecutionResult {
            content,
            is_error,
            metadata: None,
        })))
    }

    fn input_schema_of(&self, name: &str) -> Option<Object> {
        self.0
            .schemas
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, schema)| schema.clone())
    }
}

/// A member of an input, as a string.
pub fn string(input: &Object, key: &str) -> Option<String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

pub fn number(input: &Object, key: &str) -> Option<f64> {
    input.get(key).and_then(Value::as_number)
}

pub fn parsed(json: &str) -> Value {
    sb_js::json::parse(json).unwrap()
}

/// The original's object literal channel: what it sent, and whether it can tell a queued
/// message from a sent one (`sendMarkdownDelivered`, when `delivered` is set).
#[derive(Default)]
pub struct Channel_ {
    pub name: String,
    pub delivered: std::cell::Cell<Option<bool>>,
    pub claims: Option<fn(&str) -> bool>,
    pub sent: RefCell<Vec<(String, String)>>,
}

impl Channel_ {
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..Self::default()
        }
    }

    fn keep(&self, chat_id: &str, text: &JsString) {
        self.sent
            .borrow_mut()
            .push((chat_id.to_owned(), text.to_string_lossy()));
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for Channel_ {
    fn name(&self) -> String {
        self.name.clone()
    }
    async fn connect(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn disconnect(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn is_healthy(&self) -> bool {
        true
    }
}

impl IChannelReceiver for Channel_ {
    fn on_message(&self, _: MessageHandler) {}
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Channel_ {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.keep(chat_id, text);
        Ok(())
    }
    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.keep(chat_id, markdown);
        Ok(())
    }
}

impl Channel for Channel_ {}

impl IChannelAdapter for Channel_ {
    fn claims_chat_id(&self, chat_id: &str) -> Option<bool> {
        self.claims.map(|claims| claims(chat_id))
    }
}

impl HubMember for Channel_ {
    fn markdown_delivered<'a>(
        &'a self,
        chat_id: &'a str,
        markdown: &'a JsString,
    ) -> Optional<'a, bool> {
        let delivered = self.delivered.get()?;
        self.keep(chat_id, markdown);
        Some(Box::pin(async move { Ok(delivered) }))
    }
}

// ─── A real registry ─────────────────────────────────────────────────────────

struct NoPlugins;

impl PluginHost for NoPlugins {
    fn import(&self, _: &str, _: u64) -> sb_rt::Task<Result<Rc<dyn PluginModule>, McpThrown>> {
        unreachable!("no test loads a plugin")
    }
}

/// `new ToolRegistry()`: nothing in it until a test registers a tool.
pub fn tool_registry() -> Rc<ToolRegistry> {
    registry_loading(Rc::new(|_| unreachable!("no test loads Strada.MCP")))
}

/// The same, for a test that runs the registry's own start, which looks for Strada.MCP: none
/// is installed where a test lives.
pub fn tool_registry_without_strada_mcp() -> Rc<ToolRegistry> {
    registry_loading(Rc::new(|_| Box::pin(std::future::ready(Ok(None)))))
}

fn registry_loading(strada_mcp: StradaMcpLoad) -> Rc<ToolRegistry> {
    let db = sb_sqlite::Db::spawn().unwrap();
    let off = || AppError::new("not part of this test");
    let host = ToolHost {
        plugins: Rc::new(NoPlugins),
        strada_mcp,
        browser: Rc::new(move || Err(off())),
        speech: Rc::new(move || Err(off())),
        create_skill: Rc::new(move || {
            World::system(ProcessEnv::from_entries(Vec::new()), db.clone())
        }),
        openai_api_key: Rc::new(|| None),
        dotnet_available: Rc::new(|| false),
    };
    Rc::new(ToolRegistry::new(&[], host))
}

/// A registered tool that answers `ok` and keeps what it was asked.
pub struct Recorder {
    pub name: &'static str,
    pub content: &'static str,
    pub asked: RefCell<Vec<Object>>,
}

impl Recorder {
    pub fn register(
        registry: &ToolRegistry,
        name: &'static str,
        content: &'static str,
    ) -> Rc<Self> {
        let tool = Rc::new(Self {
            name,
            content,
            asked: RefCell::default(),
        });
        registry.register(tool.clone(), None).unwrap();
        tool
    }

    pub fn inputs(&self) -> Vec<String> {
        self.asked
            .borrow()
            .iter()
            .map(|input| sb_js::json::stringify(&Value::Object(input.clone())).unwrap())
            .collect()
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Recorder {
    fn name(&self) -> String {
        self.name.to_owned()
    }
    fn description(&self) -> String {
        "install".to_owned()
    }
    fn input_schema(&self) -> Object {
        parsed(r#"{"type":"object","properties":{}}"#)
            .as_object()
            .unwrap()
            .clone()
    }
    async fn execute(
        &self,
        input: Object,
        _: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.asked.borrow_mut().push(input);
        Ok(ToolExecutionResult {
            content: self.content.into(),
            is_error: None,
            metadata: None,
        })
    }
}

impl ITool for Recorder {}

/// `{ projectPath: "/p", workingDirectory: "/p", readOnly: false }`.
pub fn context(root: &str) -> ToolContext {
    ToolContext {
        project_path: root.to_owned(),
        working_directory: root.to_owned(),
        ..ToolContext::default()
    }
}

/// `tools.execute(name, input, context)` / `tools.get(name).execute(input)`.
pub async fn execute(registry: Rc<ToolRegistry>, name: &str, input: &str) -> ToolExecutionResult {
    let input = parsed(input).as_object().unwrap().clone();
    registry.execute(name, input, context("/p")).await.unwrap()
}
