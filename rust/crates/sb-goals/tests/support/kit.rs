//! What the counterparts of the original's unit tests share: goal trees built by hand, the
//! logger and a scripted provider.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard};

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, StreamCallback,
    TokenUsage, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_goals::goals::decompose::decomposer::{
    DecomposeError, DecomposeOptions, DecomposerSettings, GoalDecomposer,
};
use sb_goals::goals::decomposition_usage::DecompositionUsageSink;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;

pub fn goal(
    id: &str,
    parent: Option<&str>,
    task: &str,
    depth: f64,
    status: GoalStatus,
) -> GoalNode {
    let now = sb_rt::date_now();
    GoalNode {
        id: id.to_owned(),
        parent_id: parent.map(str::to_owned),
        task: task.into(),
        depends_on: Vec::new(),
        depth,
        status,
        result: None,
        error: None,
        created_at: now,
        updated_at: now,
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    }
}

pub fn after(mut node: GoalNode, depends_on: &[&str]) -> GoalNode {
    node.depends_on = depends_on.iter().map(|d| (*d).to_owned()).collect();
    node
}

pub fn goal_tree(root_id: &str, task: &str, nodes: Vec<GoalNode>) -> GoalTree {
    GoalTree {
        root_id: root_id.to_owned(),
        session_id: "test-session".to_owned(),
        task_description: task.into(),
        nodes: nodes
            .into_iter()
            .map(|n| (n.id.clone(), n))
            .collect::<GoalNodes>(),
        created_at: sb_rt::date_now(),
        plan_summary: None,
    }
}

pub fn tasks_at(tree: &GoalTree, depth: f64) -> Vec<String> {
    tree.nodes
        .iter()
        .filter(|(_, n)| n.depth == depth)
        .map(|(_, n)| n.task.to_string_lossy())
        .collect()
}

// ---- the logger -----------------------------------------------------------------------------

/// The logger is process-global: a test that reads it holds this for as long as it runs.
static LOG: Mutex<()> = Mutex::new(());

pub struct Logs {
    marker: String,
    _dir: TempDir,
    _held: MutexGuard<'static, ()>,
}

pub struct Line {
    pub level: &'static str,
    pub message: String,
    pub meta: Value,
}

impl Logs {
    pub fn start() -> Self {
        let held = LOG
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = TempDir::new().unwrap();
        let logger = create_logger("debug", &format!("{}/log.log", dir.path())).unwrap();
        let marker = format!("mark {}", dir.path());
        logger
            .log(sb_log::Level::Info, marker.as_str(), None)
            .unwrap();
        Logs {
            marker,
            _dir: dir,
            _held: held,
        }
    }

    pub fn lines(&self) -> Vec<Line> {
        let ring = get_log_ring_buffer();
        let from = ring
            .iter()
            .rposition(|e| e.message.to_string_lossy() == self.marker)
            .map(|at| at + 1)
            .expect("the marker is still in the ring");
        ring.iter()
            .skip(from)
            .map(|entry| Line {
                level: entry.level.name(),
                message: entry.message.to_string_lossy(),
                meta: entry.meta.clone().map_or(Value::Null, |meta| {
                    json::parse_js(&json::stringify(&Value::Object(meta)).unwrap().into()).unwrap()
                }),
            })
            .collect()
    }

    /// The first warning whose message holds `part`.
    pub fn warning(&self, part: &str) -> Option<Line> {
        self.lines()
            .into_iter()
            .find(|l| l.level == "warn" && l.message.contains(part))
    }
}

// ---- the provider ---------------------------------------------------------------------------

pub fn usage(input: f64, output: f64) -> TokenUsage {
    TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input + output,
        ..TokenUsage::default()
    }
}

/// One answer of the script.
#[derive(Clone)]
pub struct Reply {
    pub text: String,
    pub usage: Option<TokenUsage>,
    pub error: Option<AppError>,
    /// A streaming call hands the text out in two chunks and answers with an empty text.
    pub text_only_in_chunks: bool,
}

pub fn says(text: impl Into<String>) -> Reply {
    Reply {
        text: text.into(),
        usage: Some(usage(10.0, 10.0)),
        error: None,
        text_only_in_chunks: false,
    }
}

pub fn fails(message: &str) -> Reply {
    Reply {
        error: Some(AppError::new(message)),
        ..says("")
    }
}

#[derive(Clone)]
pub struct Call {
    pub streamed: bool,
    pub system: String,
    pub user: String,
    pub options: Option<ProviderCallOptions>,
}

/// Answers from a script, the last entry again once it runs out, and keeps every call.
pub struct Mock {
    pub name: String,
    pub streaming: bool,
    pub max_tokens: f64,
    replies: Vec<Reply>,
    calls: RefCell<Vec<Call>>,
}

impl Mock {
    pub fn new(name: &str, streaming: bool, replies: Vec<Reply>) -> Rc<Self> {
        Rc::new(Mock {
            name: name.to_owned(),
            streaming,
            max_tokens: 8192.0,
            replies,
            calls: RefCell::default(),
        })
    }

    /// The plain provider most tests use: `chat` only.
    pub fn chat_of(texts: &[&str]) -> Rc<Self> {
        Self::new("mock", false, texts.iter().map(|t| says(*t)).collect())
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.borrow().clone()
    }

    pub fn chats(&self) -> usize {
        self.calls.borrow().iter().filter(|c| !c.streamed).count()
    }

    pub fn streams(&self) -> usize {
        self.calls.borrow().iter().filter(|c| c.streamed).count()
    }

    pub fn answer(
        &self,
        streamed: bool,
        system: &JsString,
        messages: &[ConversationMessage],
        options: Option<ProviderCallOptions>,
        on_chunk: Option<&StreamCallback>,
    ) -> Result<ProviderResponse, AppError> {
        let user = messages
            .iter()
            .map(|m| match m {
                ConversationMessage::User(user) => match &user.content {
                    UserContent::Text(text) => text.to_string_lossy(),
                    _ => panic!("blocks"),
                },
                _ => panic!("not a user message"),
            })
            .collect::<Vec<_>>()
            .join(" ");
        let at = self.calls.borrow().len();
        self.calls.borrow_mut().push(Call {
            streamed,
            system: system.to_string_lossy(),
            user,
            options,
        });
        let reply = self
            .replies
            .get(at)
            .or_else(|| self.replies.last())
            .cloned()
            .expect("a script");
        if let Some(error) = reply.error {
            return Err(error);
        }
        let mut text = reply.text.clone();
        if let Some(on_chunk) = on_chunk {
            let chars: Vec<char> = text.chars().collect();
            let (first, second) = chars.split_at(chars.len().div_ceil(2));
            on_chunk(first.iter().collect::<String>().as_str().into());
            on_chunk(second.iter().collect::<String>().as_str().into());
            if reply.text_only_in_chunks {
                text.clear();
            }
        }
        Ok(response(&text, reply.usage))
    }
}

pub fn response(text: &str, usage: Option<TokenUsage>) -> ProviderResponse {
    ProviderResponse {
        text: text.into(),
        tool_calls: Vec::new(),
        stop_reason: StopReason::parse("end_turn").unwrap(),
        usage,
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

pub fn capabilities(streaming: bool, max_tokens: f64) -> ProviderCapabilities {
    ProviderCapabilities {
        max_tokens,
        streaming,
        ..ProviderCapabilities::default()
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Mock {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        capabilities(self.streaming, self.max_tokens)
    }

    async fn chat(
        &self,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.answer(false, system, &messages, options, None)
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        if self.streaming { Some(self) } else { None }
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Mock {
    async fn chat_stream(
        &self,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.answer(true, system, &messages, options, Some(&on_chunk))
    }
}

// ---- the decomposer -------------------------------------------------------------------------

pub fn health() -> ProviderHealthRegistry {
    ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default())
}

/// A decomposer whose archive of refused replies is a directory of its own.
pub struct Planner {
    pub decomposer: Rc<GoalDecomposer>,
    _archive: TempDir,
}

impl std::ops::Deref for Planner {
    type Target = Rc<GoalDecomposer>;

    fn deref(&self) -> &Rc<GoalDecomposer> {
        &self.decomposer
    }
}

pub fn planner_with(
    provider: Option<Rc<dyn IAIProvider>>,
    health: ProviderHealthRegistry,
    settings: DecomposerSettings,
) -> Planner {
    let archive = TempDir::new().unwrap();
    let env: Env = [(
        "STRADA_DECOMPOSITION_FAILURE_DIR".to_owned(),
        archive.path().to_string(),
    )]
    .into_iter()
    .collect();
    Planner {
        decomposer: GoalDecomposer::new(provider, health, Rc::new(env), settings),
        _archive: archive,
    }
}

pub fn planner(provider: Rc<dyn IAIProvider>, max_depth: f64) -> Planner {
    planner_with(
        Some(provider),
        health(),
        DecomposerSettings {
            max_depth,
            ..DecomposerSettings::default()
        },
    )
}

pub fn planner_backoff(provider: Rc<dyn IAIProvider>, max_depth: f64, backoff: &[f64]) -> Planner {
    planner_with(
        Some(provider),
        health(),
        DecomposerSettings {
            max_depth,
            outage_backoff_ms: backoff.to_vec(),
            streaming_enabled: None,
        },
    )
}

/// `await decomposer.decomposeProactive(session, task, options)`.
pub fn propose(
    decomposer: &Rc<GoalDecomposer>,
    session: &str,
    task: &str,
    options: DecomposeOptions,
) -> Result<GoalTree, Rc<DecomposeError>> {
    let future = decomposer
        .clone()
        .decompose_proactive(session.to_owned(), task.into(), options);
    sb_rt::run(async move { future.await.map_err(Rc::new) }).unwrap()
}

/// `await decomposer.decomposeReactive(tree, node, reflection, options)`.
pub fn replan(
    decomposer: &Rc<GoalDecomposer>,
    tree: GoalTree,
    node: &str,
    reflection: &str,
    on_usage: Option<DecompositionUsageSink>,
) -> Option<GoalTree> {
    let future =
        decomposer
            .clone()
            .decompose_reactive(tree, node.to_owned(), reflection.into(), on_usage);
    sb_rt::run(async move { future.await.map_err(Rc::new) })
        .unwrap()
        .unwrap()
}
