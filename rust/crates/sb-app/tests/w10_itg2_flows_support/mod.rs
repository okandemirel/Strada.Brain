//! What the integration cases of `src/tests/integration` stand on: the orchestrator over the
//! scripted provider and the mock channel, as each original's `beforeEach` builds it.

#![allow(clippy::unwrap_used, dead_code)]

use std::future::Future;
use std::rc::Rc;

use sb_agent::agents::orchestrator::{
    Orchestrator, OrchestratorChannel, OrchestratorOptions, WorkerToolMetadata,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, StopReason, ToolCall, UserContent,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{IChannelCore, IChannelReceiver};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_selector::PickedProviders;
use sb_replay::TempDir;
use sb_testkit::tests::helpers::mock_channel::MockChannelAdapter;
use sb_testkit::tests::helpers::mock_provider::{
    MockAiProvider, MockProviderConfig, PartialResponse, create_mock_provider,
    create_mock_tool_call,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;

/// `createLogger("error", ...)`, once for the process.
fn init_log() {
    static DIR: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| TempDir::new().unwrap());
    sb_log::create_logger("error", &format!("{}/strada-test.log", dir.path())).unwrap();
}

/// One test's loop. One test at a time, as vitest runs a file: the verifier reads the
/// process's log ring.
pub fn run(test: impl Future<Output = ()> + 'static) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    init_log();
    sb_rt::run(test).unwrap();
}

/// `{ getProvider: () => mockProvider }`: a manager with that one method.
struct Manager(Rc<MockAiProvider>);

impl PickedProviders for Manager {}
impl EngineProviderManager for Manager {}
impl RoutingProviders for Manager {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self.0.clone())
    }
}

pub fn provider() -> Rc<MockAiProvider> {
    create_mock_provider(MockProviderConfig::default())
}

/// `mkdtemp`, and where the orchestrator's failed calls are archived in place of the
/// process's temp root.
pub struct Project {
    dir: TempDir,
    archive: TempDir,
}

impl Project {
    pub fn new() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
            archive: TempDir::new().unwrap(),
        }
    }

    pub fn path(&self) -> String {
        self.dir.path()
    }

    pub fn join(&self, relative: &str) -> std::path::PathBuf {
        std::path::Path::new(&self.dir.path()).join(relative)
    }

    pub fn write(&self, relative: &str, content: &str) {
        let full = self.join(relative);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, content).unwrap();
    }

    pub fn read(&self, relative: &str) -> std::io::Result<String> {
        std::fs::read_to_string(self.join(relative))
    }
}

/// The constructor arguments the cases vary. Each `false` and empty list is what the
/// originals pass or leave unset.
#[derive(Default)]
pub struct Setup {
    pub tools: Vec<Rc<dyn ITool>>,
    /// `toolMetadata`, where a case's tool declares it.
    pub metadata: Vec<(String, WorkerToolMetadata)>,
    pub require_confirmation: bool,
    pub read_only: bool,
    pub streaming_enabled: bool,
    pub rag: Option<Rc<dyn sb_contracts::rag::traits::IRAGPipeline>>,
}

/// `new Orchestrator(...)`, `channel.connect()` and `channel.onMessage(handleMessage)`.
pub async fn connected(
    model: &Rc<MockAiProvider>,
    channel: &Rc<MockChannelAdapter>,
    project: &Project,
    setup: Setup,
) -> Rc<Orchestrator> {
    let sink: Rc<dyn OrchestratorChannel> = channel.clone();
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let mut options = OrchestratorOptions::new(
        Rc::new(Manager(model.clone())),
        setup.tools,
        sink,
        project.path(),
        health,
    );
    options.read_only = setup.read_only;
    options.require_confirmation = setup.require_confirmation;
    options.streaming_enabled = Some(setup.streaming_enabled);
    options.rag_pipeline = setup.rag;
    options.tool_metadata_record = setup.metadata;
    options.env = Some(Rc::new(sb_log::runtime_paths::Env::from([(
        "STRADA_TOOL_FAILURE_DIR".to_owned(),
        project.archive.path(),
    )])));
    let orchestrator = Orchestrator::new(options).unwrap();
    channel.connect().await.unwrap();
    let handler = orchestrator.clone();
    channel.on_message(Rc::new(move |message| handler.handle_message(message)));
    orchestrator
}

/// `channel.simulateIncomingMessage(chat, text)`.
pub async fn say(channel: &MockChannelAdapter, chat: &str, text: &str) {
    channel
        .simulate_incoming_message(chat, &js(text), None, None, None)
        .await
        .unwrap();
}

pub fn js(text: &str) -> JsString {
    JsString::from(text)
}

pub fn has_markdown(channel: &MockChannelAdapter, text: &str) -> bool {
    channel.has_markdown_containing(&js(text), None)
}

pub fn has_markdown_in(channel: &MockChannelAdapter, text: &str, chat: &str) -> bool {
    channel.has_markdown_containing(&js(text), Some(chat))
}

pub fn last_markdown(channel: &MockChannelAdapter, chat: &str) -> String {
    channel
        .get_last_markdown(chat)
        .expect("a markdown message")
        .text
        .to_string_lossy()
}

/// `createMockToolCall(id, name, input)` with string inputs.
pub fn call(id: &str, name: &str, input: &[(&str, &str)]) -> ToolCall {
    let mut object = Object::new();
    for (key, value) in input {
        object.insert(*key, Value::from(*value));
    }
    create_mock_tool_call(id, name, object)
}

/// The same with a numeric `limit`.
pub fn call_limited(id: &str, name: &str, input: &[(&str, &str)], limit: f64) -> ToolCall {
    let mut call = call(id, name, input);
    let mut object = call.input.as_object().cloned().unwrap();
    object.insert("limit", Value::Number(limit));
    call.input = Value::Object(object);
    call
}

/// `{ text, toolCalls, stopReason }`, the usage left to the queue's default.
pub fn reply(text: &str, calls: Vec<ToolCall>, stop: StopReason) -> PartialResponse {
    PartialResponse {
        text: Some(js(text)),
        tool_calls: Some(calls),
        stop_reason: Some(stop),
        usage: None,
    }
}

pub fn says(text: &str) -> PartialResponse {
    reply(text, Vec::new(), StopReason::EndTurn)
}

pub fn asks(text: &str, call: ToolCall) -> PartialResponse {
    reply(text, vec![call], StopReason::ToolUse)
}

/// `tool.input[key]` of a scripted call.
pub fn input_of(call: &ToolCall, key: &str) -> String {
    call.input
        .get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

/// A message's content where it is a string: `typeof m.content === "string" ? m.content : ""`.
pub fn string_content(message: &ConversationMessage) -> String {
    match message {
        ConversationMessage::User(user) => match &user.content {
            UserContent::Text(text) => text.to_string_lossy(),
            UserContent::Blocks(_) => String::new(),
        },
        ConversationMessage::Assistant(assistant) => assistant.content.to_string_lossy(),
    }
}

pub fn joined(messages: &[ConversationMessage]) -> String {
    messages
        .iter()
        .map(string_content)
        .collect::<Vec<_>>()
        .join(" ")
}

pub use sb_contracts::agents::providers::provider_core_interface::StopReason as Stop;

// ---------------------------------------------------------------------------------------------
// The RAG pipeline double

use sb_contracts::LocalFuture;
use sb_contracts::rag::traits::{IRAGPipeline, IndexProjectOptions};
use sb_contracts::rag::types::{ContextBudget, IndexingStats, SearchOptions, SearchResult};
use sb_testkit::spy::{Promised, Spy};

type Found = Promised<Result<Vec<SearchResult>, AppError>>;

/// `mockRagPipeline`: `search` is a spy, the rest answers as the originals script it.
pub struct Rag {
    pub search_spy: Spy<(JsString, Option<SearchOptions>), Found>,
    pub stats: IndexingStats,
}

pub fn stats(files: f64, chunks: f64) -> IndexingStats {
    IndexingStats {
        total_files: files,
        total_chunks: chunks,
        indexed_at: sb_rt::date_now(),
        duration_ms: 100.0,
        changed_files: files,
        errors: Vec::new(),
    }
}

impl Rag {
    pub fn new(
        search: impl Fn(&JsString) -> Vec<SearchResult> + 'static,
        stats: IndexingStats,
    ) -> Rc<Self> {
        Rc::new(Self {
            search_spy: Spy::new(move |(query, _): &(JsString, Option<SearchOptions>)| {
                let found: LocalFuture<'static, _> =
                    Box::pin(std::future::ready(Ok(search(query))));
                found
            }),
            stats,
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Rag {
    async fn initialize(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn shutdown(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn index_file(&self, _: &str, _: &str) -> Result<f64, AppError> {
        Ok(5.0)
    }
    async fn remove_file(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    async fn index_project(
        &self,
        _: &str,
        _: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        Ok(self.stats.clone())
    }
    async fn search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        sb_rt::start(self.search_spy.call((query.clone(), options))).await
    }
    fn format_context(
        &self,
        results: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        let spans: Vec<String> = results.iter().map(rendered).collect();
        Ok(js(&spans.join("\n\n")))
    }
    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        Ok(self.stats.clone())
    }
}

/// One span as `formatContext` of rag-search writes it.
fn rendered(result: &SearchResult) -> String {
    use sb_contracts::rag::types::ChunkBody;
    let ChunkBody::Code(code) = &result.chunk.body else {
        return String::new();
    };
    format!(
        "### [{}] {}:L{}-{} ({}% match)\n```csharp\n{}\n```",
        code.kind.as_str().to_uppercase(),
        result.chunk.base.file_path,
        code.start_line,
        code.end_line,
        (result.final_score * 100.0).round(),
        result.chunk.base.content.to_string_lossy(),
    )
}
