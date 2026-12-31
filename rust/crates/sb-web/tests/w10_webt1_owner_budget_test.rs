//! `channels/web/channel.test.ts`: the case that wires the portal to the real command handler
//! and message router, the way `stage-runtime` does.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
#[path = "w10_webt1_support/recorded.rs"]
mod recorded;

use std::cell::RefCell;
use std::rc::Rc;

use common::web::{Setup, TestPortal, Ws, connect_profile};
use sb_contracts::channels::channel_core_interface::IChannelReceiver;
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::orchestrator_contract::{IBackgroundExecutor, ProgressSink};
use sb_contracts::tasks::types::Task;
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::checkpoint_replay::{CheckpointStore, ReplayStart};
use sb_js::JsString;
use sb_records::checkpoint_store::{Checkpoint, CheckpointStage};
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_records::tasks::task_storage::TaskStorage;
use sb_rt::{AbortSignal, start};
use sb_tasks::tasks::command_handler::{
    ChatInstanceStanding, ChatStandingSource, CommandBudget, CommandHandler, CommandHandlerDeps,
    CommandHandlerOptions, Resubmitted, ResumeOrchestrator, chat_channel_access_from_config,
    chat_instance_authority,
};
use sb_tasks::tasks::message_router::{MessageRouter, MessageRouterOptions};
use sb_tasks::tasks::task_manager::TaskManager;
use sb_web::channels::web::channel::WebChannel;

const OWNER_ID: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const GUEST_ID: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

/// `chatInstanceAuthority(config, channel)`: the portal says how its own callers stand.
struct Portal(WebChannel);

impl ChatStandingSource for Portal {
    fn instance_standing_of(&self, caller: &ChatCaller) -> Option<ChatInstanceStanding> {
        IChannelAdapter::instance_standing_of(&self.0, caller).map(|s| ChatInstanceStanding {
            facts: s.facts,
            role: s.role,
        })
    }
}

/// The case submits nothing.
struct NoExecutor;

impl IBackgroundExecutor for NoExecutor {
    fn enqueue(&self, _: Task, _: AbortSignal, _: ProgressSink) -> Result<(), AppError> {
        panic!("nothing is submitted")
    }
    fn pause_conversation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn resume_conversation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn is_conversation_paused(&self, _: &str) -> Result<bool, AppError> {
        Ok(false)
    }
}

#[derive(Default)]
struct Budget(RefCell<Vec<f64>>);

impl CommandBudget for Budget {
    fn set_interactive_token_budget(&self, tokens: f64) -> Result<(), AppError> {
        self.0.borrow_mut().push(tokens);
        Ok(())
    }
}

/// Each identity's own checkpoint: a guest gets one by pausing its own task.
struct Checkpoints;

impl CheckpointStore for Checkpoints {
    fn load_latest(
        &self,
        chat_id: &JsString,
        _: Option<&JsString>,
    ) -> LocalFuture<'static, Result<Option<Checkpoint>, AppError>> {
        let checkpoint = Checkpoint::new(
            format!("task-of-{}", chat_id.to_string_lossy()),
            chat_id.clone(),
            1.0,
            CheckpointStage::BudgetExceeded,
            "go",
            Vec::new(),
        );
        Box::pin(async move { Ok(Some(checkpoint)) })
    }
    fn clear(&self, _: &JsString) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(async { Ok(()) })
    }
    fn clear_run(&self, _: &str) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(async { Ok(()) })
    }
}

#[derive(Default)]
struct Orchestrator(RefCell<u32>);

impl ResumeOrchestrator for Orchestrator {
    fn continue_from_checkpoint(
        self: Rc<Self>,
        _: String,
        _: String,
        _: Option<String>,
    ) -> LocalFuture<'static, Result<ReplayStart, AppError>> {
        *self.0.borrow_mut() += 1;
        Box::pin(async {
            Ok(ReplayStart::Resumed {
                carried: start(async { Ok(true) }),
            })
        })
    }
    fn resubmit_blocked_task(
        self: Rc<Self>,
        _: String,
        _: Option<String>,
    ) -> LocalFuture<'static, Result<Resubmitted, AppError>> {
        panic!("no task is resubmitted")
    }
}

/// Every `text` a socket was sent, markdown included.
fn said(ws: &Ws) -> String {
    ws.messages()
        .iter()
        .filter_map(|m| m["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Waits for a state, long enough for a loaded machine.
async fn until(what: &str, done: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "timed out waiting for {what}"
        );
        sb_rt::sleep(1.0).await;
    }
}

fn refused_line(text: &str) -> bool {
    text.lines().any(|line| {
        line.strip_prefix("Refused: guest identity ")
            .and_then(|rest| rest.split_once(' '))
            .is_some_and(|(who, rest)| {
                !who.is_empty() && rest.starts_with("may not change this instance's setup")
            })
    })
}

#[test]
fn refuses_a_guests_plain_language_budget_change_that_never_reached_the_portals_gate_as_token() {
    sb_rt::run(async {
        let portal = TestPortal::new(Setup::default());
        let channel = portal.channel.clone();
        let owner = connect_profile(&channel, portal.port, Some(OWNER_ID)).await;
        let guest = connect_profile(&channel, portal.port, Some(GUEST_ID)).await;

        let dir = common::TempDir::new("strada-webt1-owner-");
        let db = sb_sqlite::Db::spawn().unwrap();
        let storage = Rc::new(TaskStorage::new(db.clone(), dir.join("tasks.db")));
        storage.initialize().unwrap();
        let tasks = TaskManager::new(storage, Rc::new(NoExecutor), None);
        let chat_work = {
            let db = db.clone();
            Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())))
        };

        let budget = Rc::new(Budget::default());
        let orchestrator = Rc::new(Orchestrator::default());
        let config =
            sb_config::config::config::load_config(Some(&sb_log::runtime_paths::Env::from([
                (
                    "ANTHROPIC_API_KEY".to_owned(),
                    ["sk-", "ant-invented-key"].concat(),
                ),
                ("UNITY_PROJECT_PATH".to_owned(), dir.path()),
            ])))
            .unwrap();
        let authority = chat_instance_authority(
            chat_channel_access_from_config(&config),
            Some(Rc::new(Portal(channel.clone()))),
        );
        let handler = CommandHandler::new(CommandHandlerDeps {
            task_manager: tasks.clone(),
            channel: Rc::new(channel.clone()),
            provider_manager: None,
            dm_policy: None,
            user_profile_store: None,
            soul_loader: None,
            runtime_artifact_manager: None,
            project_scope_fingerprint: None,
            heartbeat_loop: None,
            chat_work: chat_work.clone(),
            options: CommandHandlerOptions {
                instance_authority: Some(authority),
                ..CommandHandlerOptions::default()
            },
        });
        handler.set_unified_budget_manager(budget.clone());
        handler.set_task_checkpoint_store(Rc::new(Checkpoints));
        handler.set_orchestrator(orchestrator.clone());
        let router = MessageRouter::new(
            tasks,
            handler,
            Some(Rc::new(channel.clone())),
            &[],
            MessageRouterOptions {
                burst_window_ms: 5.0,
                max_burst_messages: 4.0,
                metrics: None,
            },
            chat_work,
        );
        let routed = router.clone();
        channel.on_message(Rc::new(move |msg| {
            let run = start(routed.clone().route(msg));
            Box::pin(async move { run.await })
        }));

        let sentence =
            serde_json::json!({ "type": "message", "text": "I raised the budget to 100000k" });
        guest.ws.send(&sentence);
        until("the refusal", || refused_line(&said(&guest.ws))).await;
        assert!(budget.0.borrow().is_empty());
        assert_eq!(*orchestrator.0.borrow(), 0);

        // The owner's identical sentence still sets it and resumes the run.
        owner.ws.send(&sentence);
        until("the resume", || *orchestrator.0.borrow() == 1).await;
        owner.ws.sync().await;
        assert_eq!(*budget.0.borrow(), [100_000_000.0]);
        assert!(!said(&owner.ws).contains("Refused"));

        // The very words the original says to each.
        let original = recorded::recorded("budget");
        for (name, ws) in [("guest", &guest.ws), ("owner", &owner.ws)] {
            let texts: Vec<_> = ws
                .messages()
                .iter()
                .filter(|m| m["text"].is_string())
                .map(|m| serde_json::json!({ "type": m["type"], "text": m["text"] }))
                .collect();
            assert_eq!(serde_json::Value::Array(texts), original[name], "{name}");
        }
        assert_eq!(
            original["budgetCalls"][0]["interactiveTokenBudget"],
            100_000_000
        );
        assert_eq!(original["resumes"], 1);

        router.dispose();
        sb_contracts::channels::channel_core_interface::IChannelCore::disconnect(&channel)
            .await
            .unwrap();
    })
    .unwrap();
}
