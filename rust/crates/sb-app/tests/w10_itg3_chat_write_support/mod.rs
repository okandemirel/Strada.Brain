//! What the cases of `tasks/chat-write-confirmation.test.ts` stand on: the route a chat message
//! really takes (router, task manager, background executor, the V2 worker run and the tool
//! gate), with only the provider, the channel and the tools as stand-ins.

#![allow(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::large_futures,
    dead_code
)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::rc::Rc;

pub use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorChannel, OrchestratorOptions};
use sb_app::core::bootstrap::node_bridge::{BridgeOrchestrator, WorkerRunner};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage, ToolCall,
    ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolCategory, ToolContext, ToolExecutionResult, ToolMetadata, ToolRiskLevel,
};
use sb_contracts::agents::tools::tool_interface::{ChainToolShape, ITool};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelInteractive, IChannelSender, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::tasks::types::{Task, TaskCommand, TaskStatus};
use sb_contracts::traits::{CommandGate, NodeSupervisor};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_memory::memory::unified::user_profile_store::UserProfileStore;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_records::tasks::task_storage::TaskStorage;
use sb_replay::TempDir;
use sb_sqlite::Db;
use sb_tasks::tasks::background_executor::{BackgroundExecutor, BackgroundExecutorOptions};
use sb_tasks::tasks::message_router::{MessageRouter, MessageRouterOptions};
use sb_tasks::tasks::task_manager::TaskManager;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;
use sb_turn::agents::orchestrator_write_gate::ChatWork;
use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceLeaseManager, WorkspaceLeaseManagerOptions,
};

/// A group chat: the sender's id is not the chat's id.
pub const CHAT: &str = "group-7";
pub const SENDER: &str = "sender-1";

/// Makes the process's logger, once.
fn init_log() {
    static DIR: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| TempDir::new().unwrap());
    sb_log::create_logger("error", &format!("{}/chat.log", dir.path())).unwrap();
}

/// One test's loop. One test at a time: the verifier reads the process's log ring, where
/// another test's errors would count against this run.
pub fn run(test: impl Future<Output = ()> + 'static) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    init_log();
    sb_rt::run(test).unwrap();
}

/// `vi.waitFor`: up to 60 s for a state.
pub async fn wait_for(what: &str, mut holds: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !holds() {
        assert!(started.elapsed().as_secs() < 60, "still waiting: {what}");
        sb_rt::sleep(5.0).await;
    }
}

pub fn js(text: &str) -> JsString {
    JsString::from(text)
}

pub fn text(value: &JsString) -> String {
    value.to_string_lossy()
}

/// An object from `serde_json`-like pairs.
pub fn object(entries: &[(&str, Value)]) -> Object {
    let mut object = Object::new();
    for (key, value) in entries {
        object.insert(*key, value.clone());
    }
    object
}

pub fn input(entries: &[(&str, &str)]) -> Value {
    let pairs: Vec<(&str, Value)> = entries.iter().map(|(k, v)| (*k, Value::from(*v))).collect();
    Value::Object(object(&pairs))
}

pub fn lines(count: usize) -> String {
    (0..count)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn tool_call(id: &str, name: &str, input: Value) -> ToolCall {
    ToolCall {
        id: Value::from(id),
        name: name.to_owned(),
        input,
        provider_metadata: None,
    }
}

pub fn delete_call(id: &str) -> ToolCall {
    tool_call(
        id,
        "file_delete",
        input(&[("path", &format!("notes/{id}.txt"))]),
    )
}

pub fn put(root: &str, path: &str, content: &str) -> String {
    let full = sb_js::path::join(&[root, path]);
    std::fs::create_dir_all(sb_js::path::dirname(&full)).unwrap();
    std::fs::write(&full, content).unwrap();
    full
}

/// git without what a hook exports: `GIT_DIR` would aim it at this repository.
pub fn git(cwd: &str, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    command.current_dir(cwd).args([
        "-c",
        "user.email=t@example.invalid",
        "-c",
        "user.name=t",
        "-c",
        "commit.gpgsign=false",
    ]);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let done = command.args(args).output().unwrap();
    assert!(done.status.success(), "git {args:?}: {done:?}");
}

/// The project under git, with these files committed.
pub fn commit(root: &str, paths: &[String]) {
    git(root, &["init", "-q"]);
    put(
        root,
        ".gitignore",
        "tasks.db*\nprofiles.db*\nmemory/\n.strada*\n",
    );
    for path in paths {
        put(root, path, "before\n");
    }
    let mut add = vec!["add", ".gitignore"];
    add.extend(paths.iter().map(String::as_str));
    git(root, &add);
    git(root, &["commit", "-qm", "seed"]);
}

// ---------------------------------------------------------------------------------------------
// The channel

/// How one question is answered.
pub type Answer = Rc<dyn Fn() -> sb_rt::Task<Result<JsString, AppError>>>;

pub fn answering(answer: &str) -> Answer {
    let answer = js(answer);
    Rc::new(move || {
        let answer = answer.clone();
        sb_rt::start(async move { Ok(answer) })
    })
}

/// `async () => Promise.reject(new Error(message))`.
pub fn rejecting(message: &'static str) -> Answer {
    Rc::new(move || sb_rt::start(async move { Err(AppError::new(message)) }))
}

/// A question that stays open until the returned function answers it.
pub fn open_answer() -> (Answer, impl Fn(&str)) {
    let held: Rc<RefCell<Option<sb_rt::Task<Result<JsString, AppError>>>>> = Rc::default();
    let keep = held.clone();
    let answer: Answer = Rc::new(move || {
        let pending = sb_rt::Task::pending();
        *keep.borrow_mut() = Some(pending.clone());
        pending
    });
    (answer, move |value: &str| {
        if let Some(pending) = held.borrow_mut().take() {
            pending.settle(Ok(js(value)));
        }
    })
}

pub struct Chan {
    pub asked: RefCell<Vec<ConfirmationRequest>>,
    pub answer: RefCell<Answer>,
    /// `mockImplementationOnce`.
    pub once: RefCell<VecDeque<Answer>>,
    pub can_ask: bool,
    /// `canRequestConfirmation = () => false`.
    pub hub_cannot_ask: Cell<bool>,
    pub sent_text: RefCell<Vec<(String, String)>>,
}

impl Chan {
    pub fn answer_with(&self, answer: Answer) {
        *self.answer.borrow_mut() = answer;
    }

    pub fn answer_once(&self, answer: Answer) {
        self.once.borrow_mut().push_back(answer);
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Chan {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.sent_text
            .borrow_mut()
            .push((chat_id.to_owned(), text.to_string_lossy()));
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
impl IChannelInteractive for Chan {
    async fn request_confirmation(
        &self,
        request: ConfirmationRequest,
    ) -> Result<JsString, AppError> {
        self.asked.borrow_mut().push(request);
        let once = self.once.borrow_mut().pop_front();
        let answer = once.unwrap_or_else(|| self.answer.borrow().clone());
        answer().await
    }
}

impl Channel for Chan {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        if self.can_ask { Some(self) } else { None }
    }
    fn can_request_confirmation(&self, _: &str) -> Option<bool> {
        self.hub_cannot_ask.get().then_some(false)
    }
}

// ---------------------------------------------------------------------------------------------
// The provider

pub struct Model {
    calls: Vec<ToolCall>,
    stall_after_tools: bool,
    turn: Cell<u32>,
    pub chats: Cell<usize>,
    /// The model is only asked to review shell commands, and lets them through.
    pub reviewing: Cell<bool>,
}

impl Model {
    pub fn reset_script(&self) {
        self.turn.set(0);
    }
}

fn reply(said: &str, tool_calls: Vec<ToolCall>) -> ProviderResponse {
    let stop_reason = if tool_calls.is_empty() {
        StopReason::EndTurn
    } else {
        StopReason::ToolUse
    };
    ProviderResponse {
        text: js(said),
        tool_calls,
        stop_reason,
        usage: Some(TokenUsage {
            input_tokens: 10.0,
            output_tokens: 10.0,
            total_tokens: 20.0,
            ..Default::default()
        }),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Model {
    fn name(&self) -> String {
        "mock".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            streaming: false,
            structured_streaming: false,
            tool_calling: true,
            vision: false,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.chats.set(self.chats.get() + 1);
        if self.reviewing.get() {
            return Ok(reply(r#"{"decision":"approve","reason":"ok"}"#, Vec::new()));
        }
        self.turn.set(self.turn.get() + 1);
        match self.turn.get() {
            1 => Ok(reply("Plan: delete the notes.", Vec::new())),
            2 => Ok(reply("", self.calls.clone())),
            _ if self.stall_after_tools => std::future::pending().await,
            _ => Ok(reply("Done.", Vec::new())),
        }
    }
}

struct Manager(Rc<Model>);

impl PickedProviders for Manager {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("mock".to_owned()),
            model: Some("mock-model".to_owned()),
            selection_mode: None,
        }))
    }
}

impl EngineProviderManager for Manager {}

impl RoutingProviders for Manager {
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

// ---------------------------------------------------------------------------------------------
// The tools

/// What a tool does with a call.
pub type Effect = Rc<dyn Fn(&Object, &ToolContext) -> String>;

/// A stand-in tool: it counts its runs.
pub struct Stub {
    pub name: String,
    pub runs: Rc<Cell<usize>>,
    pub effect: Effect,
    /// `metadata.isReadOnly`, where the original's stand-in declares it.
    pub declared_read_only: Option<bool>,
    /// The chain whose plan this tool shows, for one with `plannedOperations`.
    pub chain: Option<Rc<dyn ITool>>,
}

impl Stub {
    pub fn answering(name: &str, content: &'static str, runs: Rc<Cell<usize>>) -> Self {
        Stub {
            name: name.to_owned(),
            runs,
            effect: Rc::new(move |_, _| content.to_owned()),
            declared_read_only: None,
            chain: None,
        }
    }

    /// `writeTool(name)`.
    pub fn writing(name: &str) -> (Rc<dyn ITool>, Rc<Cell<usize>>) {
        let runs = Rc::new(Cell::new(0));
        let mut stub = Stub::answering(name, "ran", runs.clone());
        stub.declared_read_only = Some(false);
        (Rc::new(stub), runs)
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Stub {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn description(&self) -> String {
        self.name.clone()
    }
    fn input_schema(&self) -> Object {
        object(&[
            ("type", Value::from("object")),
            ("properties", Value::Object(Object::new())),
        ])
    }
    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.runs.set(self.runs.get() + 1);
        Ok(ToolExecutionResult {
            content: js(&(self.effect)(&input, &context)),
            is_error: None,
            metadata: None,
        })
    }
}

impl ITool for Stub {
    fn as_chain(&self) -> Option<&dyn ChainToolShape> {
        self.chain.as_ref().and_then(|chain| chain.as_chain())
    }
    fn metadata(&self) -> Option<ToolMetadata> {
        self.declared_read_only.map(|read_only| ToolMetadata {
            name: self.name.clone(),
            description: self.name.clone(),
            category: ToolCategory::File,
            risk_level: ToolRiskLevel::Safe,
            is_read_only: read_only,
            requires_confirmation: false,
            examples: None,
            version: None,
            author: None,
            dependencies: None,
            tags: None,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// The process

/// Nothing routed here is a command.
struct NoCommands;

#[async_trait::async_trait(?Send)]
impl CommandGate for NoCommands {
    async fn command_gate(
        &self,
        _: sb_contracts::tasks::command_handler::ChatCaller,
        _: TaskCommand,
        _: Vec<String>,
    ) -> Result<bool, AppError> {
        Ok(true)
    }
    async fn handle(
        &self,
        _: String,
        _: TaskCommand,
        _: Vec<String>,
        _: Option<String>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

/// The supervisor the orchestrator is built with. It takes nothing until a case sets what it
/// does, which is how `supervisorBrain` assigned after a run reads.
#[derive(Default)]
pub struct Switch {
    pub armed: RefCell<Option<Rc<dyn NodeSupervisor>>>,
}

#[async_trait::async_trait(?Send)]
impl NodeSupervisor for Switch {
    fn should_execute(
        &self,
        task: String,
        goal_tree: Option<sb_contracts::goals::types::GoalTree>,
    ) -> Result<bool, AppError> {
        match self.armed.borrow().as_ref() {
            Some(brain) => brain.should_execute(task, goal_tree),
            None => Ok(false),
        }
    }
    async fn execute(
        &self,
        task: String,
        context: sb_contracts::supervisor::supervisor_types::SupervisorContext,
    ) -> Result<Option<sb_contracts::supervisor::supervisor_types::SupervisorResult>, AppError> {
        let brain = self.armed.borrow().clone().unwrap();
        brain.execute(task, context).await
    }
}

pub struct Setup {
    pub answer: Option<Answer>,
    pub can_ask: bool,
    pub calls: Vec<ToolCall>,
    pub autonomous_in_profile: bool,
    /// `REQUIRE_EDIT_CONFIRMATION`; on unless a case turns it off.
    pub require_confirmation: bool,
    /// Task runs get a workspace lease, as they do in the daemon.
    pub leased: bool,
    /// The model says nothing after its tool calls: the process dies mid-run.
    pub stall_after_tools: bool,
    /// The orchestrator has a supervisor a case can arm.
    pub supervisor: bool,
    /// Start over the files a previous process left.
    pub restart: Option<Rc<TempDir>>,
}

impl Default for Setup {
    fn default() -> Self {
        Setup {
            answer: None,
            can_ask: true,
            calls: vec![delete_call("a")],
            autonomous_in_profile: false,
            require_confirmation: true,
            leased: false,
            stall_after_tools: false,
            supervisor: false,
            restart: None,
        }
    }
}

pub struct Run {
    pub temp: Rc<TempDir>,
    pub dir: String,
    pub executor: Rc<BackgroundExecutor>,
    pub storage: Rc<TaskStorage>,
    pub orch: Rc<Orchestrator>,
    pub tasks: Rc<TaskManager>,
    pub router: Rc<MessageRouter>,
    pub channel: Rc<Chan>,
    pub model: Rc<Model>,
    /// The runs of `file_delete` and of the tools copied from it.
    pub deletes: Rc<Cell<usize>>,
    pub profiles: Option<Rc<UserProfileStore>>,
    pub chat_work: ChatWork,
    pub switch: Rc<Switch>,
    pub db: Db,
    _leases: Option<TempDir>,
}

pub fn setup(options: Setup) -> Run {
    let restarted = options.restart.is_some();
    let temp = options
        .restart
        .unwrap_or_else(|| Rc::new(TempDir::new().unwrap()));
    let dir = temp.path().to_string();
    // Notes nothing keeps a copy of: no repository holds them.
    if !restarted {
        for name in ["a", "b"] {
            put(&dir, &format!("notes/{name}.txt"), "before\n");
        }
    }
    let channel = Rc::new(Chan {
        asked: RefCell::default(),
        answer: RefCell::new(options.answer.unwrap_or_else(|| answering("Yes"))),
        once: RefCell::default(),
        can_ask: options.can_ask,
        hub_cannot_ask: Cell::new(false),
        sent_text: RefCell::default(),
    });
    let model = Rc::new(Model {
        calls: options.calls,
        stall_after_tools: options.stall_after_tools,
        turn: Cell::new(0),
        chats: Cell::new(0),
        reviewing: Cell::new(false),
    });
    let deletes = Rc::new(Cell::new(0));
    let delete_tool: Rc<dyn ITool> =
        Rc::new(Stub::answering("file_delete", "deleted", deletes.clone()));

    let db = Db::spawn().unwrap();
    let chat_work: ChatWork = {
        let db = db.clone();
        Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())))
    };
    let profiles = options.autonomous_in_profile.then(|| {
        let handle = db.open(&sb_js::path::join(&[&dir, "profiles.db"])).unwrap();
        Rc::new(UserProfileStore::new(db.clone(), handle).unwrap())
    });

    let orchestrator_channel: Rc<dyn OrchestratorChannel> = channel.clone();
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let mut orch_options = OrchestratorOptions::new(
        Rc::new(Manager(model.clone())),
        vec![delete_tool],
        orchestrator_channel,
        dir.clone(),
        health.clone(),
    );
    orch_options.read_only = false;
    orch_options.require_confirmation = options.require_confirmation;
    orch_options.memory_db_path = Some(sb_js::path::join(&[&dir, "memory"]));
    orch_options.user_profile_store = profiles.clone();
    orch_options.chat_work = Some(chat_work.clone());
    // The stand-in provider has no stream.
    orch_options.streaming_enabled = Some(false);
    let switch = Rc::new(Switch::default());
    if options.supervisor {
        orch_options.supervisor_brain = Some(switch.clone());
    }
    let orch = Orchestrator::new(orch_options).unwrap();

    let storage = Rc::new(TaskStorage::new(
        db.clone(),
        sb_js::path::join(&[&dir, "tasks.db"]),
    ));
    storage.initialize().unwrap();
    let mut executor_options =
        BackgroundExecutorOptions::new(BridgeOrchestrator::handle(&orch), health);
    let mut leases = None;
    if options.leased {
        let lease_root = TempDir::new().unwrap();
        let manager = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
            project_root: dir.clone(),
            lease_root: Some(lease_root.path().to_string()),
            ..WorkspaceLeaseManagerOptions::default()
        })
        .unwrap();
        executor_options.workspace_lease_manager = Some(Rc::new(manager));
        leases = Some(lease_root);
    }
    let executor = Rc::new(BackgroundExecutor::new(executor_options));
    let tasks = TaskManager::new(storage.clone(), Rc::new((*executor).clone()), None);
    executor.set_task_manager(tasks.clone());
    let sender: Rc<dyn IChannelSender> = channel.clone();
    let router = MessageRouter::new(
        tasks.clone(),
        Rc::new(NoCommands),
        Some(sender),
        &[],
        MessageRouterOptions {
            burst_window_ms: 0.0,
            max_burst_messages: 1.0,
            metrics: None,
        },
        chat_work.clone(),
    );

    Run {
        temp,
        dir,
        executor,
        storage,
        orch,
        tasks,
        router,
        channel,
        model,
        deletes,
        profiles,
        chat_work,
        switch,
        db,
        _leases: leases,
    }
}

impl Run {
    pub fn asked(&self) -> usize {
        self.channel.asked.borrow().len()
    }

    pub fn request(&self, index: usize) -> ConfirmationRequest {
        self.channel.asked.borrow()[index].clone()
    }

    pub async fn send(&self) {
        let message = IncomingMessage {
            channel_type: ChannelType::from("telegram"),
            chat_id: CHAT.to_owned(),
            conversation_id: None,
            monitor_scope: None,
            user_id: SENDER.to_owned(),
            text: js("delete the old notes"),
            attachments: None,
            reply_to: None,
            reply_token: None,
            timestamp: sb_rt::date_now(),
        };
        let router = self.router.clone();
        sb_rt::start(async move { router.route(message).await })
            .await
            .unwrap();
        // The router submits when its burst window closes.
        wait_for("the task of the message", || self.all().len() == 1).await;
    }

    pub fn all(&self) -> Vec<Task> {
        self.tasks.list_tasks(CHAT, None).unwrap()
    }

    pub fn only(&self) -> Task {
        self.all()[0].clone()
    }

    pub fn status(&self, id: &str) -> TaskStatus {
        self.tasks.get_status(id).unwrap().unwrap().status
    }

    /// The task has ended and its run has unwound.
    pub async fn settled(&self, id: &str) {
        wait_for("the task to settle", || {
            matches!(
                self.status(id),
                TaskStatus::Completed
                    | TaskStatus::Failed
                    | TaskStatus::Blocked
                    | TaskStatus::Cancelled
            ) && !self.executor.has_running_tasks()
                && self.orch.active_run_scope_count_for_tests() == 0
        })
        .await;
    }

    /// `run.settled()` of the one task.
    pub async fn settle_only(&self) {
        let id = self.only().id;
        self.settled(&id).await;
    }

    /// The cleanups of one process. The directory goes with the last handle on it.
    pub async fn close(self) {
        self.router.dispose();
        (*self.executor).clone().shutdown().await.unwrap();
        self.storage.close().unwrap();
    }
}

/// `backgroundExecutor` as the node bridge takes it.
pub fn worker_runner(run: &Run) -> Rc<dyn WorkerRunner> {
    Rc::new(run.executor.clone())
}
