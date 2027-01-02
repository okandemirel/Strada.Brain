//! The port's side of `fixtures/sb-orchestrate/W8-DEL2/world.ts`: the same steps over the real
//! registry, ledger and agent memories, with a stand-in orchestrator that writes down every call.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::{FrameworkKnowledge, Orchestrator, OrchestratorOptions};
use sb_budget::budget::budget_config_store::{BudgetConfigUpdate, SubLimitsUpdate};
use sb_budget::budget::unified_budget_manager::{BudgetEvent, BudgetEventBus};
use sb_budget::budget::unified_budget_manager::{BudgetProcessOptions, UnifiedBudgetManager};
use sb_contracts::agents::multi::agent_types::AgentConfig;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::memory::unified::unified_memory_interface::MemoryEmbeddingConfig;
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::types::{Task as TaskRow, TaskCommand, TaskStatus, TaskUsageEvent};
use sb_contracts::traits::{CommandGate, MonitorSink};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::logger::{get_log_ring_buffer, get_logger_safe};
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::agent_manager::{
    AgentManager, AgentManagerOptions, AgentOrchestrator, AgentTaskView, MemoryConfig,
    SharedOrchestratorDeps, ToolRegistryLike,
};
use sb_orchestrate::agents::multi::agent_registry::AgentRegistry;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_selector::PickedProviders;
use sb_records::checkpoint_store::TaskCheckpointStore;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::{Bus, Task, date_now, sleep, start, yield_now};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;

#[path = "../../../sb-budget/tests/common/daemon_storage.rs"]
#[allow(dead_code, unused_imports, clippy::unwrap_used, clippy::expect_used)]
mod budget_store;

fn s(text: &str) -> Value {
    Value::String(text.into())
}

fn quoted(text: &JsString) -> String {
    json::stringify(&Value::String(text.clone())).unwrap()
}

fn text_of(v: &Value, key: &str) -> Option<String> {
    v.as_object()?
        .get(key)?
        .as_str()
        .map(|s| s.to_string_lossy())
}

fn num_of(v: &Value, key: &str) -> Option<f64> {
    v.as_object()?.get(key)?.as_number()
}

fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object()?.get(key)
}

fn flag(v: &Value, key: &str) -> bool {
    field(v, key).and_then(Value::as_bool) == Some(true)
}

#[derive(Default)]
struct Held {
    handle: bool,
    submit: bool,
    dispose: bool,
}

/// What both sides write into.
#[derive(Default)]
pub struct World {
    trace: RefCell<Vec<String>>,
    ids: RefCell<Vec<String>>,
    at0: Cell<f64>,
    unsettled: Cell<usize>,
    waiting: RefCell<Vec<(&'static str, Task<()>)>>,
    held: RefCell<Held>,
    orchestrators: RefCell<Vec<Built>>,
    /// The usage each request reports before it ends.
    reports: RefCell<Option<TaskUsageEvent>>,
    send_fails: Cell<bool>,
    list_throws: Cell<bool>,
    tasks: RefCell<Vec<Value>>,
    /// The cap a listener of `agent:budget_exceeded` sets, and the manager it sets it on.
    raise_cap_to: Cell<Option<f64>>,
    manager: RefCell<std::rc::Weak<AgentManager>>,
}

struct Built {
    on_usage: Rc<dyn Fn(TaskUsageEvent) -> Result<(), sb_contracts::AppError>>,
    memory: Rc<dyn IMemoryManager>,
}

impl World {
    fn label(&self, id: &str) -> String {
        let mut ids = self.ids.borrow_mut();
        let at = ids.iter().position(|known| known == id).unwrap_or_else(|| {
            ids.push(id.to_owned());
            ids.len() - 1
        });
        format!("agent#{}", at + 1)
    }

    fn agent_id(&self, k: f64) -> String {
        self.ids
            .borrow()
            .get(k as usize - 1)
            .cloned()
            .unwrap_or_else(|| "00000000-0000-0000-0000-000000000000".to_owned())
    }

    /// Every UUID in `text` by the label of its first appearance.
    fn masked(&self, text: &str) -> String {
        let bytes = text.as_bytes();
        let is_uuid = |at: usize| {
            bytes.len() >= at + 36
                && bytes[at..at + 36].iter().enumerate().all(|(i, b)| match i {
                    8 | 13 | 18 | 23 => *b == b'-',
                    _ => b.is_ascii_digit() || (b'a'..=b'f').contains(b),
                })
        };
        let mut out = String::new();
        let mut from = 0;
        let mut at = 0;
        while at < bytes.len() {
            if is_uuid(at) {
                out.push_str(text.get(from..at).unwrap());
                out.push_str(&self.label(text.get(at..at + 36).unwrap()));
                at += 36;
                from = at;
            } else {
                at += 1;
            }
        }
        out.push_str(text.get(from..).unwrap());
        out
    }

    /// The log lines written since the last look, into the trace.
    fn drain(&self) {
        let ring = get_log_ring_buffer();
        let marker = format!("--mark {}", MARKS.get());
        let from = ring
            .iter()
            .rposition(|line| line.message.to_string_lossy() == marker)
            .map_or(0, |at| at + 1);
        for line in &ring[from..] {
            let message = line.message.to_string_lossy();
            let logged = [
                "AgentManager",
                "Agent memory",
                "Buffered burst",
                "dropped-message",
                "eviction guard",
                "queue/burst",
                "memory-count",
                "configured cap",
                "AgentDBMemory] Re-embed",
            ]
            .iter()
            .any(|part| message.contains(part))
                || message.starts_with("[AgentDBMemory] Shutting down")
                || message.starts_with("[AgentDBMemory] Initializing");
            if !logged {
                continue;
            }
            let mut text = format!("log {} {}", line.level.name(), self.masked(&message));
            if !message.starts_with("[AgentDBMemory]") {
                let mut meta = line.meta.clone().unwrap_or_default();
                meta.remove("dbPath");
                meta.remove("stack");
                let written = json::stringify(&Value::Object(meta)).unwrap();
                text = format!("{text} {}", self.masked(&written));
            }
            self.trace.borrow_mut().push(text);
        }
        MARKS.set(MARKS.get() + 1);
        let _ = get_logger_safe().info(format!("--mark {}", MARKS.get()).as_str(), None);
    }

    fn say(&self, line: &str) {
        self.drain();
        let line = self.masked(line);
        self.trace
            .borrow_mut()
            .push(format!("@{} {line}", date_now() - self.at0.get()));
    }

    fn hold(&self, which: &'static str) -> Option<Task<()>> {
        let held = self.held.borrow();
        let on = match which {
            "handle" => held.handle,
            "submit" => held.submit,
            _ => held.dispose,
        };
        on.then(|| {
            let gate = Task::pending();
            self.waiting.borrow_mut().push((which, gate.clone()));
            gate
        })
    }

    fn release(&self, which: &str) {
        match which {
            "handle" => self.held.borrow_mut().handle = false,
            "submit" => self.held.borrow_mut().submit = false,
            _ => self.held.borrow_mut().dispose = false,
        }
        let mine: Vec<_> = self
            .waiting
            .borrow()
            .iter()
            .filter(|(w, _)| *w == which)
            .map(|(_, gate)| gate.clone())
            .collect();
        self.waiting.borrow_mut().retain(|(w, _)| *w != which);
        for gate in mine {
            gate.settle(());
        }
    }

    async fn settle(&self) {
        for _ in 0..1_000_000 {
            if self.unsettled.get() <= self.waiting.borrow().len() {
                break;
            }
            yield_now().await;
        }
        sleep(1.0).await;
    }

    /// Runs a call of the scenario, and writes what it came to when it has.
    fn track<T: Clone + 'static>(
        self: &Rc<Self>,
        counted: bool,
        work: impl Future<Output = T> + 'static,
        done: impl FnOnce(&World, T) + 'static,
    ) {
        self.unsettled.set(self.unsettled.get() + 1);
        let call = start(work);
        let world = self.clone();
        let written = start(async move {
            let result = call.await;
            world.unsettled.set(world.unsettled.get() - 1);
            done(&world, result);
        });
        if counted {
            let world = self.clone();
            let _ = start(async move {
                let mut n = 0;
                while !written.is_settled() && n < 1000 {
                    yield_now().await;
                    n += 1;
                }
                world.say(&format!("ticks {n}"));
            });
        }
    }
}

// ─── the stand-ins ──────────────────────────────────────────────────────────
struct Stand {
    world: Rc<World>,
    n: usize,
}

impl Stand {
    fn say(&self, what: &str) {
        self.world.say(&format!("orch#{}{what}", self.n));
    }
}

impl AgentOrchestrator for Stand {
    fn set_unified_budget_manager(&self, _: Rc<UnifiedBudgetManager>) {
        self.say(".setUnifiedBudgetManager");
    }
    fn set_workspace_bus(&self, _: WorkspaceBus) {
        self.say(".setWorkspaceBus");
    }
    fn set_monitor_lifecycle(&self, _: Rc<dyn MonitorSink>) {
        self.say(".setMonitorLifecycle");
    }
    fn set_goal_storage(&self, _: Rc<GoalStorage>) {
        self.say(".setGoalStorage");
    }
    fn set_task_checkpoint_store(&self, _: Rc<TaskCheckpointStore>) {
        self.say(".setTaskCheckpointStore");
    }
    fn set_command_gate(&self, _: Option<Rc<dyn CommandGate>>) {
        self.say(".setCommandGate");
    }
    fn set_framework_prompt_generator(
        &self,
        _: Rc<dyn FrameworkKnowledge>,
    ) -> Result<(), AppError> {
        self.say(".setFrameworkPromptGenerator");
        Ok(())
    }
    fn add_tool(&self, tool: Rc<dyn ITool>) -> Result<(), AppError> {
        self.say(&format!(".addTool {}", tool.name()));
        Ok(())
    }
    fn handle_message(&self, msg: IncomingMessage) -> LocalFuture<'static, Result<(), AppError>> {
        self.say(&format!(
            ".handleMessage {} {}",
            msg.chat_id,
            quoted(&msg.text)
        ));
        let gate = self.world.hold("handle");
        let reports = self.world.reports.borrow().clone();
        let on_usage = self.world.orchestrators.borrow()[self.n - 1]
            .on_usage
            .clone();
        Box::pin(async move {
            match gate {
                Some(gate) => gate.await,
                None => yield_now().await,
            }
            if let Some(reports) = reports {
                on_usage(reports)?;
            }
            Ok(())
        })
    }
    fn cleanup_sessions(&self) -> Result<(), AppError> {
        self.say(".cleanupSessions");
        Ok(())
    }
    fn dispose(&self) -> Task<()> {
        self.say(".dispose");
        match self.world.hold("dispose") {
            Some(gate) => {
                let world = self.world.clone();
                let n = self.n;
                start(async move {
                    gate.await;
                    world.say(&format!("orch#{n}.disposed"));
                })
            }
            None => {
                let done = Task::pending();
                done.settle(());
                done
            }
        }
    }
    fn engine(&self) -> Option<Rc<Orchestrator>> {
        None
    }
}

struct NamedTool(String);

#[async_trait::async_trait(?Send)]
impl IToolBase for NamedTool {
    fn name(&self) -> String {
        self.0.clone()
    }
    fn description(&self) -> String {
        self.0.clone()
    }
    fn input_schema(&self) -> Object {
        Object::new()
    }
    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        Err(AppError::new("never run"))
    }
}

impl ITool for NamedTool {}

struct NoTools;

impl ToolRegistryLike for NoTools {
    fn get_all_tools(&self) -> Vec<Rc<dyn ITool>> {
        Vec::new()
    }
    fn get_metadata_map(
        &self,
    ) -> Rc<RefCell<LinkedHashMap<String, sb_agent::agents::orchestrator::WorkerToolMetadata>>>
    {
        Rc::default()
    }
}

struct Chat(Rc<World>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Chat {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.0.say(&format!("send {chat_id} {}", quoted(text)));
        if self.0.send_fails.get() {
            return Err(AppError::new("the channel is closed"));
        }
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

impl Channel for Chat {}

struct Events(Rc<World>);

impl sb_rt::Emit<LearningEvent> for Events {
    fn emit(&self, event: &LearningEvent) {
        let (name, lifecycle, extra) = match event {
            LearningEvent::AgentCreated(e) => ("agent:created", e, None),
            LearningEvent::AgentStarted(e) => ("agent:started", e, None),
            LearningEvent::AgentStopped(e) => ("agent:stopped", e, None),
            LearningEvent::AgentEvicted(e) => ("agent:evicted", e, None),
            LearningEvent::AgentBudgetExceeded(e) => {
                ("agent:budget_exceeded", &e.lifecycle, Some(e))
            }
            _ => panic!("an event the manager does not send"),
        };
        let mut payload = Object::new();
        payload.insert("agentId", s(&lifecycle.agent_id));
        payload.insert("key", s(&lifecycle.key));
        payload.insert("channelType", s(lifecycle.channel_type.as_str()));
        payload.insert("chatId", s(&lifecycle.chat_id));
        payload.insert(
            "timestamp",
            Value::Number(lifecycle.timestamp - self.0.at0.get()),
        );
        if let Some(budget) = extra {
            payload.insert("usedUsd", Value::Number(budget.used_usd));
            payload.insert("capUsd", Value::Number(budget.cap_usd));
            payload.insert("pct", Value::Number(budget.pct));
        }
        let written = json::stringify(&Value::Object(payload)).unwrap();
        self.0.say(&format!("event {name} {written}"));
        if extra.is_some()
            && let Some(cap) = self.0.raise_cap_to.get()
            && let Some(manager) = self.0.manager.borrow().upgrade()
        {
            manager.set_budget_cap(&lifecycle.agent_id, cap).unwrap();
        }
    }
}

struct Tasks {
    world: Rc<World>,
    list_all: bool,
}

impl Tasks {
    fn row(&self, t: &Value) -> TaskRow {
        let agent_id = num_of(t, "agent").map(|k| self.world.agent_id(k));
        TaskRow {
            estimated_cost_usd: None,
            id: "task_1".to_owned(),
            chat_id: text_of(t, "chatId").unwrap(),
            channel_type: text_of(t, "channelType").unwrap(),
            conversation_id: text_of(t, "conversationId"),
            monitor_scope: None,
            user_id: None,
            goal_root_id: None,
            agent_id,
            campaign_id: None,
            title: JsString::from("t"),
            status: TaskStatus::Executing,
            prompt: JsString::from("p"),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: 0.0,
            updated_at: 0.0,
            cancel_reason: None,
            completed_at: None,
            parent_id: None,
            origin: None,
            trigger_name: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_tree: None,
            force_shared_planning: None,
            user_content: None,
            attachments: None,
            orchestrator: None,
        }
    }

    fn listed(&self, chat: Option<&str>) -> Result<Vec<TaskRow>, AppError> {
        if self.world.list_throws.get() {
            return Err(AppError::new("the task table is locked"));
        }
        Ok(self
            .world
            .tasks
            .borrow()
            .iter()
            .filter(|t| chat.is_none_or(|c| text_of(t, "chatId").as_deref() == Some(c)))
            .map(|t| self.row(t))
            .collect())
    }
}

impl AgentTaskView for Tasks {
    fn list_active_tasks(&self, chat_id: &str) -> Result<Vec<TaskRow>, AppError> {
        self.world.say(&format!("tasks.listActive {chat_id}"));
        self.listed(Some(chat_id))
    }
    fn list_all_active_tasks(&self) -> Option<Result<Vec<TaskRow>, AppError>> {
        self.list_all.then(|| {
            self.world.say("tasks.listAll");
            self.listed(None)
        })
    }
}

struct Commands(Rc<World>);

#[async_trait::async_trait(?Send)]
impl CommandGate for Commands {
    async fn command_gate(
        &self,
        _: ChatCaller,
        _: TaskCommand,
        _: Vec<sb_js::JsString>,
    ) -> Result<bool, AppError> {
        Ok(true)
    }
    async fn handle(
        &self,
        chat_id: String,
        command: TaskCommand,
        args: Vec<sb_js::JsString>,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<(), AppError> {
        let args: Vec<String> = args.iter().map(|a| a.to_string_lossy()).collect();
        self.said(command.as_str(), &chat_id, &args, user_id, channel_type);
        Ok(())
    }
    async fn handle_object_member(
        &self,
        chat_id: String,
        member: &'static str,
        args: Vec<sb_js::JsString>,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<(), AppError> {
        let args: Vec<String> = args.iter().map(|a| a.to_string_lossy()).collect();
        self.said(member, &chat_id, &args, user_id, channel_type);
        Ok(())
    }
}

impl Commands {
    fn said(
        &self,
        command: &str,
        chat_id: &str,
        args: &[String],
        user_id: Option<String>,
        channel_type: Option<String>,
    ) {
        let args = Value::Array(args.iter().map(|a| s(a)).collect());
        self.0.say(&format!(
            "command {command} {chat_id} {} {} {}",
            json::stringify(&args).unwrap(),
            user_id.unwrap_or_default(),
            channel_type.unwrap_or_default()
        ));
    }
}

struct NoMonitor;

impl MonitorSink for NoMonitor {
    fn request_start(
        &self,
        _: String,
        _: sb_js::JsString,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn join_episode(
        &self,
        _: String,
        _: sb_js::JsString,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn goal_decomposed(
        &self,
        _: String,
        _: sb_contracts::goals::types::GoalTree,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn goal_restructured(
        &self,
        _: String,
        _: sb_contracts::goals::types::GoalTree,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn request_end(&self, _: String, _: Option<bool>, _: Option<String>) -> Result<(), AppError> {
        Ok(())
    }
    fn join_episode_end(
        &self,
        _: String,
        _: Option<bool>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn step_batch(
        &self,
        _: String,
        _: f64,
        _: String,
        _: Option<String>,
        _: Option<bool>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

/// The embedder of the scenarios.
fn embedding(world: &Rc<World>) -> MemoryEmbeddingConfig {
    fn vectors(world: &World, texts: &[JsString]) -> Vec<Vec<f64>> {
        let list = Value::Array(texts.iter().map(|t| Value::String(t.clone())).collect());
        world.say(&format!(
            "embed {} {}",
            texts.len(),
            json::stringify(&list).unwrap()
        ));
        texts
            .iter()
            .map(|t| {
                let units = t.units();
                vec![
                    (units.len() % 7) as f64,
                    1.0,
                    0.5,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    f64::from(units.first().copied().unwrap_or(0) % 5),
                ]
            })
            .collect()
    }
    let single = world.clone();
    let batch = world.clone();
    MemoryEmbeddingConfig {
        dimensions: 8.0,
        embedding_provider: Some(Rc::new(move |text: JsString| {
            let out = vectors(&single, std::slice::from_ref(&text)).remove(0);
            Box::pin(std::future::ready(Ok(out)))
        })),
        embedding_provider_batch: Some(Rc::new(move |texts: Vec<JsString>| {
            let out = vectors(&batch, &texts);
            Box::pin(std::future::ready(Ok(out)))
        })),
        embedding_provider_id: Some("fake:model:8".to_owned()),
    }
}

// ─── a scenario ─────────────────────────────────────────────────────────────
struct Stores {
    base: String,
    registry: Rc<AgentRegistry>,
    tracker: Rc<AgentBudgetTracker>,
    memory_db: sb_sqlite::Db,
}

fn make(
    world: &Rc<World>,
    stores: &Stores,
    config: &Value,
    with_embedding: bool,
) -> Rc<AgentManager> {
    let created = world.clone();
    let manager = AgentManager::new(AgentManagerOptions {
        authorized_paths_store: None,
        framework_prompt_generator: None,
        config: AgentConfig {
            enabled: true,
            default_budget_usd: num_of(config, "defaultBudgetUsd").unwrap_or(5.0),
            max_concurrent: num_of(config, "maxConcurrent").unwrap_or(4.0),
            idle_timeout_ms: num_of(config, "idleTimeoutMs").unwrap_or(0.0),
            max_memory_entries: num_of(config, "maxMemoryEntries").unwrap_or(1000.0),
        },
        registry: stores.registry.clone(),
        budget_tracker: stores.tracker.clone(),
        event_bus: Rc::new(Events(world.clone())),
        provider_manager: Rc::new(NoProviders),
        tool_registry: Rc::new(NoTools),
        channel: Rc::new(Chat(world.clone())),
        project_path: format!("{}/project", stores.base),
        read_only: false,
        require_confirmation: false,
        rag_pipeline: None,
        default_language: None,
        stream_initial_timeout_ms: None,
        stream_stall_timeout_ms: None,
        streaming_enabled: None,
        strada_deps: Default::default(),
        strada_config: None,
        goal_decomposer: None,
        get_identity_state: None,
        re_retrieval_config: None,
        embedding_provider: None,
        memory_config: MemoryConfig {
            dimensions: 8.0,
            db_base_path: stores.base.clone(),
            embedding: with_embedding.then(|| embedding(world)),
        },
        soul_loader: None,
        dm_policy: None,
        user_profile_store: None,
        message_burst_window_ms: num_of(config, "burstWindowMs"),
        max_burst_messages: num_of(config, "maxBurst"),
        supervisor_brain: None,
        goal_storage: None,
        vault_registry: None,
        vault_write_hook_budget_ms: None,
        provider_router: None,
        shared_orchestrator_deps: SharedOrchestratorDeps::default(),
        task_checkpoint_store: None,
        env: Default::default(),
        provider_health: ProviderHealthRegistry::new(Default::default(), Default::default()),
        memory_db: stores.memory_db.clone(),
        create_orchestrator: Rc::new(move |options: OrchestratorOptions| {
            let n = created.orchestrators.borrow().len() + 1;
            created.orchestrators.borrow_mut().push(Built {
                on_usage: options.on_usage.unwrap(),
                memory: options.memory_manager.unwrap(),
            });
            created.say(&format!("construct orch#{n}"));
            let stand = Rc::new(Stand {
                world: created.clone(),
                n,
            });
            STANDS.with_borrow_mut(|held| held.push((Rc::as_ptr(&stand).cast(), n)));
            Ok(stand as Rc<dyn AgentOrchestrator>)
        }),
    });
    *world.manager.borrow_mut() = Rc::downgrade(&manager);
    if text_of(config, "submitter").as_deref() == Some("yes") {
        let said = world.clone();
        manager.set_background_task_submitter(Rc::new(move |msg, agent, orchestrator| {
            let n = stand_number(&orchestrator);
            said.say(&format!(
                "submit orch#{n} {} {} {} attachments={} length={} {}",
                agent.id,
                agent.status.as_str(),
                msg.chat_id,
                msg.attachments
                    .as_ref()
                    .map_or("-".to_owned(), |a| a.len().to_string()),
                msg.text.units().len(),
                quoted(&msg.text)
            ));
            let gate = said.hold("submit");
            Box::pin(async move {
                if let Some(gate) = gate {
                    gate.await;
                }
                Ok(())
            })
        }));
    }
    manager
}

/// The number of the stand-in an agent runs on.
fn stand_number(orchestrator: &Rc<dyn AgentOrchestrator>) -> usize {
    STANDS.with_borrow(|stands| {
        stands
            .iter()
            .rev()
            .find(|(held, _)| std::ptr::addr_eq(*held, Rc::as_ptr(orchestrator)))
            .map_or(0, |(_, n)| *n)
    })
}

thread_local! {
    /// The last mark written into the log: the ring outlives a case.
    static MARKS: Cell<u32> = const { Cell::new(0) };
    static STANDS: RefCell<Vec<(*const u8, usize)>> = const { RefCell::new(Vec::new()) };
}

/// The stand-in orchestrator asks no provider anything.
struct NoProviders;

impl PickedProviders for NoProviders {}

impl RoutingProviders for NoProviders {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Err(AppError::new("no provider"))
    }
}

impl EngineProviderManager for NoProviders {}

/// The budget events go nowhere.
struct Quiet;

impl BudgetEventBus for Quiet {
    fn emit(&self, _: BudgetEvent) -> Result<(), AppError> {
        Ok(())
    }
}

pub async fn scenario(input: Value, scratch: String) -> Value {
    let world = Rc::new(World::default());
    let at0 = date_now();
    world.at0.set(at0);
    // What earlier cases logged is not part of this one.
    world.drain();
    world.trace.borrow_mut().clear();
    let config = field(&input, "config")
        .cloned()
        .unwrap_or(Value::Object(Object::new()));
    let base = format!("{scratch}/scenario");
    std::fs::create_dir_all(&base).unwrap();
    let daemon_db = sb_sqlite::Db::spawn().unwrap();
    let daemon_path = format!("{base}/daemon.db");
    let storage = Rc::new(
        DaemonStorage::new(daemon_db.clone(), daemon_path.clone())
            .with_strada_home(format!("{scratch}/home")),
    );
    storage.initialize().unwrap();
    let tracker = Rc::new(AgentBudgetTracker::new(storage.clone()));
    tracker.initialize().unwrap();
    storage.migrate_budget_source().unwrap();
    let registry_db = sb_sqlite::Db::spawn().unwrap();
    let registry_handle = registry_db.open(":memory:").unwrap();
    let registry = Rc::new(AgentRegistry::new(registry_db, registry_handle));
    registry.initialize().unwrap();
    let stores = Stores {
        base: base.clone(),
        registry,
        tracker,
        memory_db: sb_sqlite::Db::spawn().unwrap(),
    };
    world.drain();
    world.trace.borrow_mut().clear();

    let embedded = flag(&config, "embedding");
    let mut manager = make(&world, &stores, &config, embedded);
    let budget = budget_store::DaemonStorage::open(&daemon_path);
    let budget = Rc::new(budget);
    let steps = field(&input, "steps").unwrap().as_array().unwrap().to_vec();

    for step in steps.iter() {
        if let Some(route) = field(step, "route") {
            let chat = text_of(route, "chat").unwrap();
            let text = field(route, "text").unwrap().as_str().unwrap().clone();
            let tag = format!("route {chat} {}", quoted(&text));
            world.say(&tag);
            let msg = IncomingMessage {
                channel_type: ChannelType::from(
                    text_of(route, "channel").as_deref().unwrap_or("cli"),
                ),
                chat_id: chat,
                conversation_id: text_of(route, "conv"),
                monitor_scope: None,
                user_id: "u".to_owned(),
                text,
                attachments: num_of(route, "attachments").map(|count| {
                    (0..count as usize)
                        .map(|i| Attachment {
                            r#type: AttachmentType::File,
                            name: format!("f{i}"),
                            url: None,
                            data: None,
                            mime_type: None,
                            size: None,
                        })
                        .collect()
                }),
                reply_to: None,
                reply_token: None,
                timestamp: date_now(),
            };
            world.track(
                flag(step, "ticks"),
                manager.clone().route_message(msg),
                move |world, result| match result {
                    Ok(None) => world.say(&format!("{tag} -> undefined")),
                    Ok(Some(reply)) => world.say(&format!("{tag} -> {}", quoted(&reply))),
                    Err(error) => world.say(&format!("{tag} !! {}", error.message)),
                },
            );
            if !flag(step, "nowait") {
                world.settle().await;
            }
        } else if let Some(ms) = num_of(step, "advance") {
            world.settle().await;
            // The last millisecond is armed late, so a timer due at the same instant fires
            // first. A timer of 0 ms takes one.
            if ms > 1.0 {
                sleep(ms - 1.0).await;
            }
            sleep(1.0).await;
        } else if flag(step, "settle") {
            world.settle().await;
        } else if flag(step, "evictIdle") {
            manager.evict_idle_agents();
            world.settle().await;
        } else if let Some(k) = num_of(step, "stop") {
            let id = world.agent_id(k);
            let force = flag(step, "force");
            world.track(
                flag(step, "ticks"),
                manager.clone().stop_agent(id, force),
                move |world, result| match result {
                    Ok(()) => world.say(&format!("stop agent#{k} done")),
                    Err(error) => world.say(&format!("stop agent#{k} !! {}", error.message)),
                },
            );
            world.settle().await;
        } else if let Some(k) = num_of(step, "start") {
            let id = world.agent_id(k);
            world.track(
                flag(step, "ticks"),
                manager.clone().start_agent(id),
                move |world, result| match result {
                    Ok(()) => world.say(&format!("start agent#{k} done")),
                    Err(error) => world.say(&format!("start !! {}", error.message)),
                },
            );
            world.settle().await;
        } else if let Some(cap) = field(step, "budgetCap") {
            let cap = cap.as_array().unwrap();
            let id = world.agent_id(cap[0].as_number().unwrap());
            manager
                .set_budget_cap(&id, cap[1].as_number().unwrap())
                .unwrap();
        } else if let Some(cap) = num_of(step, "raiseCapWhenExceeded") {
            world.raise_cap_to.set(Some(cap));
        } else if let Some(usage) = field(step, "reports") {
            world.reports.replace(Some(TaskUsageEvent {
                provider: text_of(usage, "provider").unwrap(),
                model: text_of(usage, "model"),
                input_tokens: num_of(usage, "input").unwrap(),
                output_tokens: num_of(usage, "output").unwrap(),
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
            }));
        } else if field(step, "ledgerRefuses").is_some() {
            daemon_db
                .with(&storage.get_database().unwrap(), |c| {
                    sb_sqlite::exec(c, "CREATE TRIGGER ledger_refuses BEFORE INSERT ON budget_entries BEGIN SELECT RAISE(ABORT, 'database is locked'); END")
                })
                .unwrap();
        } else if let Some(usage) = field(step, "usage") {
            let n = num_of(usage, "orch").unwrap() as usize;
            let on_usage = world.orchestrators.borrow()[n - 1].on_usage.clone();
            on_usage(TaskUsageEvent {
                provider: text_of(usage, "provider").unwrap(),
                model: text_of(usage, "model"),
                input_tokens: num_of(usage, "input").unwrap(),
                output_tokens: num_of(usage, "output").unwrap(),
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
            })
            .unwrap();
        } else if let Some(unified) = field(step, "unified") {
            let unified_manager = Rc::new(UnifiedBudgetManager::new(
                budget.clone(),
                Rc::new(Quiet),
                Some(Rc::new(|_: &str| None)),
                BudgetProcessOptions::default(),
            ));
            if let Some(usd) = num_of(unified, "agentDefaultUsd") {
                unified_manager
                    .update_config(&BudgetConfigUpdate {
                        sub_limits: Some(SubLimitsUpdate {
                            agent_default_usd: Some(usd),
                            ..Default::default()
                        }),
                        ..Default::default()
                    })
                    .unwrap();
            }
            manager.set_unified_budget_manager(unified_manager);
            world.say(&format!(
                "default cap {}",
                sb_js::number::number_to_string(manager.get_default_agent_cap_usd().unwrap())
            ));
        } else if flag(step, "workspace") {
            manager.set_workspace_runtime(Bus::new(|_| {}, date_now), Rc::new(NoMonitor));
        } else if flag(step, "commands") {
            manager.set_command_handler(Rc::new(Commands(world.clone())));
        } else if let Some(names) = field(step, "delegation") {
            let names: Vec<String> = names
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n.as_str().unwrap().to_string_lossy())
                .collect();
            let said = world.clone();
            manager.set_delegation_factory(Rc::new(move |agent: &str, depth: f64| {
                said.say(&format!(
                    "delegation tools for {agent} depth {}",
                    sb_js::number::number_to_string(depth)
                ));
                Ok(names
                    .iter()
                    .map(|n| Rc::new(NamedTool(n.clone())) as Rc<dyn ITool>)
                    .collect())
            }));
        } else if let Some(view) = field(step, "taskManager") {
            manager.set_task_manager(Rc::new(Tasks {
                world: world.clone(),
                list_all: flag(view, "listAll"),
            }));
        } else if let Some(tasks) = field(step, "tasks") {
            *world.tasks.borrow_mut() = tasks.as_array().unwrap().to_vec();
        } else if let Some(throws) = field(step, "listThrows") {
            world.list_throws.set(throws.as_bool().unwrap());
        } else if let Some(fails) = field(step, "sendFails") {
            world.send_fails.set(fails.as_bool().unwrap());
        } else if let Some(which) = text_of(step, "hold") {
            let mut held = world.held.borrow_mut();
            match which.as_str() {
                "handle" => held.handle = true,
                "submit" => held.submit = true,
                _ => held.dispose = true,
            }
        } else if let Some(which) = text_of(step, "release") {
            world.release(&which);
            world.settle().await;
        } else if let Some(notes) = field(step, "notes") {
            let n = num_of(notes, "orch").unwrap() as usize;
            let memory = world.orchestrators.borrow()[n - 1].memory.clone();
            for i in 0..num_of(notes, "count").unwrap() as usize {
                let note = JsString::from(format!("note number {i} about subject s{i}").as_str());
                let memory = memory.clone();
                // `storeNote` has no caller in the product and is not ported: any stored
                // entry raises the count the same way.
                start(async move { memory.store_conversation("", &note, None).await.map(|_| ()) })
                    .await
                    .unwrap();
            }
            world.settle().await;
        } else if flag(step, "agents") {
            world.say(&format!("live {}", manager.get_active_count()));
            for a in manager.get_all_agents().unwrap() {
                world.say(&format!(
                    "row {} {} {} {} created={} active={} cap={} entries={}",
                    a.id,
                    a.key,
                    a.chat_id,
                    a.status.as_str(),
                    sb_js::number::number_to_string(a.created_at - at0),
                    sb_js::number::number_to_string(a.last_activity - at0),
                    sb_js::number::number_to_string(a.budget_cap_usd),
                    sb_js::number::number_to_string(a.memory_entry_count),
                ));
            }
            for a in manager.get_all_agents().unwrap() {
                let live = match manager.get_live_orchestrator(&a.id) {
                    Some(o) => format!("orch#{}", stand_number(&o)),
                    None => "none".to_owned(),
                };
                world.say(&format!("live orchestrator {}: {live}", a.id));
            }
        } else if flag(step, "spend") {
            let rows = budget
                .all(
                    "SELECT agent_id, cost_usd, source, model, tokens_in, tokens_out FROM budget_entries ORDER BY rowid",
                    Vec::new(),
                )
                .unwrap();
            for r in rows {
                let cell = |key: &str| match r.get(key) {
                    Some(Value::String(v)) => v.to_string_lossy(),
                    Some(Value::Number(n)) => sb_js::number::number_to_string(*n),
                    _ => "null".to_owned(),
                };
                world.say(&format!(
                    "spend {} {} {} {}/{} {}",
                    cell("agent_id"),
                    cell("source"),
                    cell("model"),
                    cell("tokens_in"),
                    cell("tokens_out"),
                    cell("cost_usd")
                ));
            }
        } else if flag(step, "shutdown") {
            world.say("shutdown");
            let counted = flag(step, "ticks");
            world.track(
                counted,
                manager.clone().shutdown(),
                |world, result| match result {
                    Ok(()) => world.say("shutdown done"),
                    Err(error) => world.say(&format!("shutdown !! {}", error.message)),
                },
            );
            world.settle().await;
        } else if let Some(restart) = field(step, "restart") {
            start(manager.clone().shutdown()).await.unwrap();
            world.say("restart");
            manager = make(
                &world,
                &stores,
                &config,
                flag(restart, "embedding") || embedded,
            );
            world.settle().await;
        } else if flag(step, "reEmbedIdle") {
            let done = Rc::new(Cell::new(false));
            let idle = manager.when_memory_re_embed_idle();
            let (seen, said) = (done.clone(), world.clone());
            let _ = start(async move {
                idle.await;
                seen.set(true);
                said.say("re-embed idle");
            });
            for _ in 0..100 {
                if done.get() {
                    break;
                }
                sleep(250.0).await;
            }
        } else {
            panic!("no such step");
        }
    }
    world.drain();
    start(manager.clone().shutdown()).await.unwrap();
    world.settle().await;
    world.drain();

    Value::Array(world.trace.borrow().iter().map(|line| s(line)).collect())
}
