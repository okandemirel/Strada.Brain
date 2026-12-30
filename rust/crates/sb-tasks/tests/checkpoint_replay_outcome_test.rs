//! `agents/checkpoint-replay-outcome.test.ts`: a replay by hand is answered "resumed" before it
//! has done anything, so the mission is only given up once the replay's run has completed.
//!
//! Real orchestrator, task manager, both stores and command handler; only the provider and the
//! channel are stand-ins.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorChannel, OrchestratorOptions};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::tasks::types::{TaskCommand, TaskStatus};
use sb_contracts::traits::CommandGate;
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_js::JsString;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_records::checkpoint_store::{Checkpoint, CheckpointStage, TaskCheckpointStore};
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_rt::{date_now, sleep};
use sb_tasks::tasks::command_handler::{CommandHandler, CommandHandlerDeps, CommandHandlerOptions};
use sb_tasks::tasks::lineage_state::{Row, RowReader};
use sb_tasks::tasks::mission_wake::stale_wake_reason;
use sb_tasks::tasks::task_manager::TaskManager;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;
use sb_turn::agents::orchestrator_write_gate::ChatWork;

use support::{Stores, js, run, task};

const CHAT: &str = "chat-1";
const TASK: &str = "task_aaaaaaaa";
const PROMPT: &str = "Build the invoice page";

#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Done,
    Unavailable,
    /// Does not answer until the test releases it.
    Held,
}

struct Provider {
    answer: Cell<Answer>,
    calls: Cell<u32>,
    released: Cell<bool>,
}

fn done() -> ProviderResponse {
    ProviderResponse {
        text: js("The invoice page is built."),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: None,
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        "mock".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            tool_calling: true,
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
        self.calls.set(self.calls.get() + 1);
        match self.answer.get() {
            Answer::Done => Ok(done()),
            Answer::Unavailable => Err(AppError::new("503 Service Unavailable")),
            Answer::Held => {
                while !self.released.get() {
                    sleep(10.0).await;
                }
                Ok(done())
            }
        }
    }
}

struct Providers(Rc<Provider>);

impl PickedProviders for Providers {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("mock".to_owned()),
            model: Some("mock-model".to_owned()),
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

#[derive(Default)]
struct Said(RefCell<Vec<String>>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Said {
    async fn send_text(&self, _: &str, text: &JsString) -> Result<(), AppError> {
        self.0.borrow_mut().push(text.to_string_lossy());
        Ok(())
    }

    async fn send_markdown(
        &self,
        _: &str,
        markdown: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push(markdown.to_string_lossy());
        Ok(())
    }
}

impl Channel for Said {}

struct World {
    stores: Stores,
    checkpoints: Rc<TaskCheckpointStore>,
    manager: Rc<TaskManager>,
    handler: Rc<CommandHandler>,
    orch: Rc<Orchestrator>,
    provider: Rc<Provider>,
    said: Rc<Said>,
}

impl World {
    fn new() -> Self {
        let stores = Stores::new();
        sb_log::logger::create_logger_with_console(
            "debug",
            &stores.dir.join("log"),
            Box::new(std::io::sink()),
        )
        .unwrap();
        let mut checkpoints =
            TaskCheckpointStore::new(stores.db.clone(), stores.dir.join("checkpoints.db"));
        checkpoints.initialize().unwrap();
        let checkpoints = Rc::new(checkpoints);
        let (manager, _) = stores.manager();
        let said: Rc<Said> = Rc::default();
        let provider = Rc::new(Provider {
            answer: Cell::new(Answer::Done),
            calls: Cell::new(0),
            released: Cell::new(false),
        });
        let channel: Rc<dyn OrchestratorChannel> = said.clone();
        let mut options = OrchestratorOptions::new(
            Rc::new(Providers(provider.clone())),
            Vec::new(),
            channel,
            stores.dir.path().to_owned(),
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        );
        options.read_only = false;
        options.require_confirmation = false;
        let mut env = sb_log::runtime_paths::Env::new();
        env.insert(
            "STRADA_TOOL_FAILURE_DIR".to_owned(),
            stores.dir.join("failures"),
        );
        options.env = Some(Rc::new(env));
        let orch = Orchestrator::new(options).unwrap();
        orch.set_task_manager(manager.clone());
        orch.set_task_checkpoint_store(checkpoints.clone());
        let db = stores.db.clone();
        let chat_work: ChatWork =
            Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())));
        let handler = CommandHandler::new(CommandHandlerDeps {
            task_manager: manager.clone(),
            channel: said.clone(),
            provider_manager: None,
            dm_policy: None,
            user_profile_store: None,
            soul_loader: None,
            runtime_artifact_manager: None,
            project_scope_fingerprint: None,
            heartbeat_loop: None,
            chat_work,
            options: CommandHandlerOptions::default(),
        });
        handler.set_task_checkpoint_store(checkpoints.clone());
        handler.set_orchestrator(orch.clone());
        World {
            stores,
            checkpoints,
            manager,
            handler,
            orch,
            provider,
            said,
        }
    }

    async fn blocked_mission(&self) {
        let mut row = task(TASK);
        row.title = "invoice".into();
        row.status = TaskStatus::Blocked;
        row.prompt = PROMPT.into();
        row.result = Some("Transient failure. Auto-retry 1/10 in ~30s.".into());
        self.stores.storage.save(&row).unwrap();
        self.checkpoints
            .save(&Checkpoint::new(
                TASK,
                CHAT,
                date_now(),
                CheckpointStage::ProviderFailed,
                PROMPT,
                Vec::new(),
            ))
            .await
            .unwrap();
    }

    fn row(&self) -> sb_contracts::tasks::types::Task {
        self.stores.storage.load(TASK).unwrap().unwrap()
    }

    /// Why the mission's timer would do nothing now.
    fn stale(&self) -> Option<String> {
        let tip = self.manager.find_latest_lineage_task(TASK).unwrap();
        let tip = tip.as_ref().map(Row::from);
        stale_wake_reason(Some(&*self.manager as &dyn RowReader), TASK, tip.as_ref())
    }

    async fn checkpointed(&self) -> bool {
        self.checkpoints
            .load_by_task_id(&TASK.into())
            .await
            .unwrap()
            .is_some()
    }

    async fn command(&self, command: TaskCommand) {
        self.handler
            .handle(CHAT.to_owned(), command, Vec::new(), None, None)
            .await
            .unwrap();
    }

    async fn ask(&self, by: By) {
        match by {
            By::Retry => self.command(TaskCommand::Retry).await,
            By::Sentence => {
                self.handler
                    .try_handle_implicit_recovery(CHAT.to_owned(), js("devam et"), None, None)
                    .await
                    .unwrap();
            }
        }
    }

    async fn until(&self, what: &str, mut holds: impl FnMut(&Self) -> bool) {
        for _ in 0..20_000 {
            if holds(self) {
                return;
            }
            sleep(50.0).await;
        }
        panic!(
            "never {what}: said {:?}, calls {}",
            self.said.0.borrow(),
            self.provider.calls.get()
        );
    }

    async fn close(self) {
        // Session writes land in the directory: wait for them before removing it.
        self.orch.dispose().await;
    }
}

#[derive(Clone, Copy)]
enum By {
    Retry,
    Sentence,
}

fn dies_and_keeps_its_mission(by: By) {
    run(async move {
        let world = World::new();
        world.provider.answer.set(Answer::Unavailable);
        world.blocked_mission().await;

        world.ask(by).await;

        // The checkpoint was cleared at dispatch; it comes back when the replay fails.
        for _ in 0..100 {
            if world.checkpointed().await {
                break;
            }
            sleep(30_000.0).await;
        }
        assert!(world.checkpointed().await);
        assert!(world.provider.calls.get() > 1);
        assert_eq!(world.row().status, TaskStatus::Blocked);
        let result = world.row().result.unwrap().to_string_lossy();
        assert!(result.contains("Auto-retry 1/10"), "{result}");
        assert_eq!(world.stale(), None);

        let before = world.provider.calls.get();
        world.provider.answer.set(Answer::Done);
        world.command(TaskCommand::Retry).await;
        world
            .until("failed", |w| w.row().status == TaskStatus::Failed)
            .await;
        assert!(world.provider.calls.get() > before);
        world.close().await;
    });
}

#[test]
fn a_hand_replay_that_dies_keeps_its_mission_by_retry() {
    dies_and_keeps_its_mission(By::Retry);
}

#[test]
fn a_hand_replay_that_dies_keeps_its_mission_by_a_plain_devam_et() {
    dies_and_keeps_its_mission(By::Sentence);
}

fn completes_and_takes_the_mission_over(by: By) {
    run(async move {
        let world = World::new();
        world.blocked_mission().await;

        world.ask(by).await;

        world
            .until("failed", |w| w.row().status == TaskStatus::Failed)
            .await;
        assert!(world.stale().is_some());
        assert!(!world.checkpointed().await);
        world.close().await;
    });
}

#[test]
fn a_hand_replay_that_completes_takes_the_mission_over_by_retry() {
    completes_and_takes_the_mission_over(By::Retry);
}

#[test]
fn a_hand_replay_that_completes_takes_the_mission_over_by_a_plain_devam_et() {
    completes_and_takes_the_mission_over(By::Sentence);
}

#[test]
fn a_second_retry_while_it_runs_starts_nothing() {
    run(async {
        let world = World::new();
        world.provider.answer.set(Answer::Held);
        world.blocked_mission().await;

        world.command(TaskCommand::Continue).await;
        world.until("asked", |w| w.provider.calls.get() == 1).await;
        world.said.0.borrow_mut().clear();
        world.command(TaskCommand::Retry).await;

        let said = world.said.0.borrow().join("\n");
        assert!(said.contains("not started a second time"), "{said}");
        assert!(!said.contains("resubmitting"), "{said}");
        assert_eq!(world.row().status, TaskStatus::Blocked);

        world.provider.released.set(true);
        world
            .until("failed", |w| w.row().status == TaskStatus::Failed)
            .await;
        world.close().await;
    });
}
