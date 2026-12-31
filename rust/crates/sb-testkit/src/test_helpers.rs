//! `test-helpers.ts`: the small doubles and samples every suite uses. A `vi.fn` member is a
//! [`Spy`] a test can reprogram.

use std::cell::{Cell, RefCell};
use std::io;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage,
    ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::vault::vault_interface::{
    IVault, VaultFile, VaultKind, VaultQuery, VaultQueryResult, VaultStats, VaultSyncResult,
    VaultUpdate,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_records::identity::identity_state::IdentityState;
use sb_retrieval::vault::embedding_adapter::{EmbeddingProvider, VectorHit, VectorStore};
use sb_rt::{date_now, set_immediate, start};

use crate::spy::{Promised, Spy};
use crate::tests::helpers::mock_provider::usage;

/// The arguments of `sendMarkdown`.
pub type MarkdownArgs = (String, JsString, Option<SendMarkdownOptions>);

/// `createMockChannel`'s object.
pub struct StubChannel {
    pub name: String,
    pub connect: Spy<(), Promised<Result<(), AppError>>>,
    pub disconnect: Spy<(), Promised<Result<(), AppError>>>,
    pub on_message: Spy<MessageHandler, ()>,
    pub send_text: Spy<(String, JsString), Promised<Result<(), AppError>>>,
    pub send_markdown: Spy<MarkdownArgs, Promised<Result<(), AppError>>>,
    pub is_healthy: Spy<(), bool>,
}

pub fn create_mock_channel() -> StubChannel {
    StubChannel {
        name: "mock".to_owned(),
        connect: Spy::resolving(Ok(())),
        disconnect: Spy::resolving(Ok(())),
        on_message: Spy::new(|_| ()),
        send_text: Spy::resolving(Ok(())),
        send_markdown: Spy::resolving(Ok(())),
        is_healthy: Spy::new(|()| true),
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for StubChannel {
    fn name(&self) -> String {
        self.name.clone()
    }

    async fn connect(&self) -> Result<(), AppError> {
        self.connect.call(()).await
    }

    async fn disconnect(&self) -> Result<(), AppError> {
        self.disconnect.call(()).await
    }

    fn is_healthy(&self) -> bool {
        self.is_healthy.call(())
    }
}

impl IChannelReceiver for StubChannel {
    fn on_message(&self, handler: MessageHandler) {
        self.on_message.call(handler);
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for StubChannel {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.send_text
            .call((chat_id.to_owned(), text.clone()))
            .await
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.send_markdown
            .call((chat_id.to_owned(), markdown.clone(), options))
            .await
    }
}

impl Channel for StubChannel {}

impl IChannelAdapter for StubChannel {}

/// The arguments of a `chat` that is a spy itself, which sees the options too.
pub type CallArgs = (
    JsString,
    Vec<ConversationMessage>,
    Vec<ToolDefinition>,
    Option<ProviderCallOptions>,
);

/// `createMockProvider`'s object. It has no `chatStream`.
pub struct StubProvider {
    pub name: String,
    pub capabilities: ProviderCapabilities,
    pub chat: Spy<CallArgs, Promised<Result<ProviderResponse, AppError>>>,
}

/// `Partial<ProviderResponse>`: `None` is an absent member.
#[derive(Clone, Debug, Default)]
pub struct ResponseOverrides {
    pub text: Option<JsString>,
    pub tool_calls: Option<Vec<sb_contracts::agents::providers::provider_core_interface::ToolCall>>,
    pub stop_reason: Option<StopReason>,
    pub usage: Option<TokenUsage>,
}

pub fn create_mock_provider(response: ResponseOverrides) -> StubProvider {
    let answer = ProviderResponse {
        text: response.text.unwrap_or_else(|| "Mock response".into()),
        tool_calls: response.tool_calls.unwrap_or_default(),
        stop_reason: response.stop_reason.unwrap_or(StopReason::EndTurn),
        usage: Some(response.usage.unwrap_or_else(|| usage(100.0, 50.0))),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    };
    StubProvider {
        name: "mock-provider".to_owned(),
        capabilities: ProviderCapabilities {
            max_tokens: 4096.0,
            streaming: false,
            structured_streaming: false,
            tool_calling: true,
            vision: false,
            system_prompt: true,
            ..ProviderCapabilities::default()
        },
        chat: Spy::resolving(Ok(answer)),
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for StubProvider {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.clone()
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.chat
            .call((system_prompt.clone(), messages, tools, options))
            .await
    }
}

/// `createMockTool`'s object.
pub struct StubTool {
    pub name: String,
    pub description: String,
    pub input_schema: Object,
    pub execute: Spy<(Object, ToolContext), Promised<Result<ToolExecutionResult, AppError>>>,
}

/// `Partial<ToolExecutionResult>`.
#[derive(Clone, Debug, Default)]
pub struct ToolResultOverrides {
    pub content: Option<JsString>,
    pub is_error: Option<bool>,
    pub metadata: Option<ToolResultMetadata>,
}

pub fn create_mock_tool(name: &str, result: ToolResultOverrides) -> StubTool {
    let answer = ToolExecutionResult {
        content: result
            .content
            .unwrap_or_else(|| format!("{name} result").into()),
        is_error: result.is_error,
        metadata: result.metadata,
    };
    let mut input_schema = Object::new();
    input_schema.insert("type", "object");
    input_schema.insert("properties", Value::Object(Object::new()));
    input_schema.insert("required", Value::Array(Vec::new()));
    StubTool {
        name: name.to_owned(),
        description: format!("Mock tool: {name}"),
        input_schema,
        execute: Spy::resolving(Ok(answer)),
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for StubTool {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        self.description.clone()
    }

    fn input_schema(&self) -> Object {
        self.input_schema.clone()
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.execute.call((input, context)).await
    }
}

impl ITool for StubTool {}

/// A test's overrides are struct update syntax over this.
pub fn create_tool_context() -> ToolContext {
    ToolContext {
        project_path: "/test/project".to_owned(),
        working_directory: "/test/project".to_owned(),
        read_only: false,
        ..ToolContext::default()
    }
}

/// `mkdtemp(prefix)`: a new directory, six characters after the prefix, only its owner's.
pub fn make_temp_dir(prefix: &str) -> io::Result<String> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    loop {
        let mut random = [0_u8; 6];
        getrandom::fill(&mut random).map_err(|e| io::Error::other(e.to_string()))?;
        let suffix: String = random
            .iter()
            .filter_map(|b| LETTERS.get(usize::from(*b) % LETTERS.len()))
            .map(|&b| char::from(b))
            .collect();
        let dir = format!("{prefix}{suffix}");
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

/// `join(tmpdir(), prefix)`. An empty variable counts as absent.
fn temp_prefix(prefix: &str) -> String {
    let dir = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(std::env::var_os)
        .find(|dir| !dir.is_empty())
        .map_or_else(
            || "/tmp".to_owned(),
            |dir| dir.to_string_lossy().into_owned(),
        );
    sb_js::path::join(&[&dir, prefix])
}

/// `rm(dir, { recursive: true, force: true })`.
fn remove(dir: &str) -> io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        // A test may have put a file in its place.
        Err(error) if error.kind() == io::ErrorKind::NotADirectory => std::fs::remove_file(dir),
        done => done,
    }
}

/// Why [`with_temp_dir`] failed: the body's error, unless making or removing the directory did.
#[derive(Debug, thiserror::Error)]
pub enum TempDirError<E: std::error::Error + 'static> {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Body(E),
}

/// Runs `body` with a temporary directory and removes it after, also when `body` fails.
pub async fn with_temp_dir<E, F>(body: F) -> Result<(), TempDirError<E>>
where
    E: std::error::Error + Clone + 'static,
    F: FnOnce(String) -> LocalFuture<'static, Result<(), E>>,
{
    let dir = make_temp_dir(&temp_prefix("strada-test-"))?;
    set_immediate().await;
    let outcome = start(body(dir.clone())).await;
    let removed = remove(&dir);
    set_immediate().await;
    removed?;
    outcome.map_err(TempDirError::Body)
}

/// Temporary directories of a suite, removed together.
pub struct TempDirTracker {
    default_prefix: String,
    dirs: RefCell<Vec<String>>,
}

/// `default_prefix` is `None` for the parameter's default.
pub fn create_temp_dir_tracker(default_prefix: Option<&str>) -> TempDirTracker {
    TempDirTracker {
        default_prefix: default_prefix.unwrap_or("strada-test-").to_owned(),
        dirs: RefCell::default(),
    }
}

impl TempDirTracker {
    pub fn make_dir(&self, prefix: Option<&str>) -> io::Result<String> {
        let dir = make_temp_dir(&temp_prefix(prefix.unwrap_or(&self.default_prefix)))?;
        self.dirs.borrow_mut().push(dir.clone());
        Ok(dir)
    }

    /// The list is emptied first: what a failed removal leaves is not tried again.
    pub fn cleanup(&self) -> io::Result<()> {
        let dirs = std::mem::take(&mut *self.dirs.borrow_mut());
        for dir in dirs {
            remove(&dir)?;
        }
        Ok(())
    }
}

pub type Embed = Rc<dyn Fn(Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>>>;

/// `createFakeEmbedding`'s object; a test's overrides replace its fields.
#[derive(Clone)]
pub struct FakeEmbedding {
    pub model: String,
    pub dim: f64,
    pub embed: Embed,
}

pub fn create_fake_embedding() -> FakeEmbedding {
    FakeEmbedding {
        model: "fake-embed".to_owned(),
        dim: 4.0,
        embed: Rc::new(|texts| {
            let vectors = vec![vec![1.0, 0.0, 0.0, 0.0]; texts.len()];
            Box::pin(std::future::ready(Ok(vectors)))
        }),
    }
}

impl EmbeddingProvider for FakeEmbedding {
    fn model(&self) -> String {
        self.model.clone()
    }

    fn dim(&self) -> f64 {
        self.dim
    }

    fn embed(&self, texts: Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>> {
        (self.embed)(texts)
    }
}

/// An in-memory vector store. It is semantic by default, so that the fusion path runs.
pub struct FakeVectorStore {
    semantic: bool,
    next: Cell<f64>,
    /// In the order of the original's `Map`.
    items: RefCell<Vec<(f64, Value)>>,
}

pub fn create_fake_vector_store(semantic: Option<bool>) -> FakeVectorStore {
    FakeVectorStore {
        semantic: semantic.unwrap_or(true),
        next: Cell::new(1.0),
        items: RefCell::default(),
    }
}

impl VectorStore for FakeVectorStore {
    fn add(&self, _vector: Vec<f32>, payload: Value) -> Result<f64, AppError> {
        let id = self.next.get();
        self.next.set(id + 1.0);
        self.items.borrow_mut().push((id, payload));
        Ok(id)
    }

    fn remove(&self, id: f64) -> Result<(), AppError> {
        self.items.borrow_mut().retain(|(own, _)| *own != id);
        Ok(())
    }

    fn search(&self, _vector: Vec<f32>, k: f64) -> Result<Vec<VectorHit>, AppError> {
        let items = self.items.borrow();
        // `slice(0, k)`: a negative end counts from the back, and NaN is 0.
        let count = items.len() as f64;
        let end = if k.is_nan() { 0.0 } else { k.trunc() };
        let end = if end < 0.0 {
            (count + end).max(0.0)
        } else {
            end.min(count)
        };
        Ok(items
            .iter()
            .take(end as usize)
            .map(|(id, payload)| VectorHit {
                id: *id,
                score: 1.0,
                payload: Some(payload.clone()),
            })
            .collect())
    }

    fn clear(&self) -> Result<(), AppError> {
        self.items.borrow_mut().clear();
        Ok(())
    }

    fn semantic(&self) -> Option<bool> {
        Some(self.semantic)
    }
}

type Unsubscribe = Rc<dyn Fn()>;
type UpdateListener = Rc<dyn Fn(VaultUpdate)>;

/// `createFakeVault`'s object; a test reprograms a method or sets a field. The ported `IVault`
/// has no `rebuild`, so neither has this.
pub struct FakeVault {
    pub id: String,
    pub kind: VaultKind,
    pub root_path: String,
    pub init: Spy<(), Promised<Result<(), AppError>>>,
    pub sync: Spy<(), Promised<Result<VaultSyncResult, AppError>>>,
    pub query: Spy<VaultQuery, Promised<Result<VaultQueryResult, AppError>>>,
    pub stats: Spy<(), Promised<Result<VaultStats, AppError>>>,
    pub dispose: Spy<(), Promised<Result<(), AppError>>>,
    pub list_files: Spy<(), Result<Vec<VaultFile>, AppError>>,
    pub read_file: Spy<String, Promised<Result<String, AppError>>>,
    pub on_update: Spy<UpdateListener, Result<Unsubscribe, AppError>>,
}

pub fn create_fake_vault() -> FakeVault {
    FakeVault {
        id: "unity:abc12345".to_owned(),
        kind: VaultKind::UnityProject,
        root_path: "/tmp/fake-root".to_owned(),
        init: Spy::resolving(Ok(())),
        sync: Spy::resolving(Ok(VaultSyncResult {
            changed: 0.0,
            failed: 0.0,
            duration_ms: 1.0,
            canvas: None,
        })),
        query: Spy::resolving(Ok(VaultQueryResult {
            hits: Vec::new(),
            budget_used: 0.0,
            truncated: false,
        })),
        stats: Spy::resolving(Ok(VaultStats {
            file_count: 1.0,
            symbol_count: 3.0,
            chunk_count: 2.0,
            last_indexed_at: Some(123.0),
            db_bytes: 10.0,
        })),
        dispose: Spy::resolving(Ok(())),
        list_files: Spy::new(|_| Ok(Vec::new())),
        read_file: Spy::resolving(Ok("body".to_owned())),
        on_update: Spy::new(|_| {
            let unsubscribe: Unsubscribe = Rc::new(|| ());
            Ok(unsubscribe)
        }),
    }
}

#[async_trait::async_trait(?Send)]
impl IVault for FakeVault {
    fn id(&self) -> String {
        self.id.clone()
    }

    fn kind(&self) -> VaultKind {
        self.kind
    }

    fn root_path(&self) -> String {
        self.root_path.clone()
    }

    async fn init(&self) -> Result<(), AppError> {
        self.init.call(()).await
    }

    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        self.sync.call(()).await
    }

    async fn query(&self, q: VaultQuery) -> Result<VaultQueryResult, AppError> {
        self.query.call(q).await
    }

    async fn stats(&self) -> Result<VaultStats, AppError> {
        self.stats.call(()).await
    }

    async fn dispose(&self) -> Result<(), AppError> {
        self.dispose.call(()).await
    }

    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        self.list_files.call(())
    }

    async fn read_file(&self, path: &str) -> Result<String, AppError> {
        self.read_file.call(path.to_owned()).await
    }

    fn on_update(&self, listener: UpdateListener) -> Result<Unsubscribe, AppError> {
        self.on_update.call(listener)
    }
}

/// A sample identity; a test's overrides are struct update syntax over this.
pub fn make_identity_state() -> IdentityState {
    IdentityState {
        agent_uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
        agent_name: "Strada Brain".to_owned(),
        first_boot_ts: 1_709_856_000_000.0,
        boot_count: 5.0,
        cumulative_uptime_ms: 5_580_000.0,
        last_activity_ts: 1_709_942_400_000.0,
        total_messages: 42.0,
        total_tasks: 10.0,
        project_context: "/projects/MyGame".into(),
        clean_shutdown: true,
        previous_session_activity_ts: None,
    }
}

/// A one-node tree whose task is running.
pub fn make_goal_tree(task_description: &str) -> GoalTree {
    let root_id = "goal_test_root".to_owned();
    let created_at = date_now() - 600_000.0;
    let updated_at = date_now() - 300_000.0;
    let mut nodes = GoalNodes::new();
    nodes.set(
        root_id.clone(),
        GoalNode {
            id: root_id.clone(),
            parent_id: None,
            task: task_description.into(),
            depends_on: Vec::new(),
            depth: 0.0,
            status: GoalStatus::Executing,
            result: None,
            error: None,
            created_at,
            updated_at,
            started_at: None,
            completed_at: None,
            retry_count: None,
            redecomposition_count: None,
            review_status: None,
            review_iterations: None,
        },
    );
    GoalTree {
        root_id,
        session_id: "session-1".to_owned(),
        task_description: task_description.into(),
        nodes,
        created_at: date_now() - 600_000.0,
        plan_summary: None,
    }
}
