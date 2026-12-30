//! The four cases of `orchestrator.test.ts` that judge a sentence, a daemon run and a goal run
//! by the real command handler's owner rule, over the real orchestrator. sb-agent ran their
//! orchestrator side with a stand-in gate.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

#[path = "../../sb-agent/tests/ag2_main_support/mod.rs"]
mod ag2_main_support;
mod command_world;

use std::cell::RefCell;
use std::rc::Rc;

use ag2_main_support::*;
use command_world::config_of;
use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::ChannelType;
use sb_contracts::tasks::types::TaskCommand;
use sb_contracts::traits::CommandGate;
use sb_js::JsString;
use sb_memory::memory::unified::user_profile_store::{ProfileUpdates, UserProfileStore};
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_records::tasks::task_storage::TaskStorage;
use sb_security::security::dm_policy::DMPolicy;
use sb_sqlite::Db;
use sb_tasks::tasks::command_handler::{
    CommandHandler, CommandHandlerDeps, CommandHandlerOptions, chat_channel_access_from_config,
    chat_instance_authority,
};
use sb_tasks::tasks::task_manager::{TaskEvent, TaskManager};
use sb_turn::agents::orchestrator_write_gate::ChatWork;

const AUTONOMY: &str = "Bu görev için autonom çalış ve approval sormadan ilerle.";

struct Profiled {
    fx: Fixture,
    store: Rc<UserProfileStore>,
    policy: Rc<DMPolicy>,
    db: Db,
}

impl Profiled {
    fn new() -> Self {
        let db = Db::spawn().unwrap();
        let handle = db.open(":memory:").unwrap();
        Self {
            fx: Fixture::new(),
            store: Rc::new(UserProfileStore::new(db.clone(), handle).unwrap()),
            policy: Rc::new(DMPolicy::new()),
            db,
        }
    }

    fn orch(&self, tools: Vec<Rc<dyn ITool>>) -> Rc<Orchestrator> {
        let mut options = self.fx.options_with(tools);
        options.user_profile_store = Some(self.store.clone());
        options.dm_policy = Some(self.policy.clone());
        Orchestrator::new(options).unwrap()
    }

    fn persona(&self, key: &str) -> String {
        self.store
            .get_profile(key)
            .unwrap()
            .map_or_else(|| "default".to_owned(), |p| p.active_persona)
    }

    async fn autonomous(&self, key: &str) -> bool {
        self.store.is_autonomous_mode(key).await.unwrap().enabled
    }

    /// The command handler for a roster given by the environment's variables.
    fn handler(&self, env: &str, channel: Rc<Said>, tasks: Rc<TaskManager>) -> Rc<CommandHandler> {
        let env = sb_js::json::parse(env).unwrap();
        let db = self.db.clone();
        let chat_work: ChatWork =
            Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())));
        CommandHandler::new(CommandHandlerDeps {
            task_manager: tasks,
            channel,
            provider_manager: None,
            dm_policy: None,
            user_profile_store: None,
            soul_loader: None,
            runtime_artifact_manager: None,
            project_scope_fingerprint: None,
            heartbeat_loop: None,
            chat_work,
            options: CommandHandlerOptions {
                instance_authority: Some(chat_instance_authority(
                    chat_channel_access_from_config(&config_of(&env)),
                    None,
                )),
                ..CommandHandlerOptions::default()
            },
        })
    }

    fn tasks(&self, dir: &sb_replay::TempDir) -> Rc<TaskManager> {
        let storage = Rc::new(TaskStorage::new(self.db.clone(), dir.join("tasks.db")));
        storage.initialize().unwrap();
        TaskManager::new(storage, Rc::new(Idle), None)
    }
}

/// An executor that takes a task and does nothing with it.
struct Idle;

impl sb_contracts::tasks::orchestrator_contract::IBackgroundExecutor for Idle {
    fn enqueue(
        &self,
        _: sb_contracts::tasks::types::Task,
        _: sb_rt::AbortSignal,
        _: sb_contracts::tasks::orchestrator_contract::ProgressSink,
    ) -> Result<(), AppError> {
        Ok(())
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

async fn hear(orch: &Rc<Orchestrator>, user: &str, text: &str) {
    let mut incoming = message(&format!("chat-{user}"), text);
    incoming.channel_type = ChannelType::Telegram;
    incoming.user_id = user.to_owned();
    orch.handle_message(incoming).await.unwrap();
}

const NAMED: &str = r#"{"ALLOWED_TELEGRAM_USER_IDS":"111,222","TELEGRAM_OWNER_USER_IDS":"111"}"#;

#[derive(Default)]
struct Said {
    /// `chatId: text` of each notice.
    sent: RefCell<Vec<(String, String)>>,
    /// A chat whose id is no number cannot be reached, as on Telegram.
    numbers_only: bool,
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Said {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.sent
            .borrow_mut()
            .push((chat_id.to_owned(), text.to_string_lossy()));
        if self.numbers_only && !chat_id.chars().all(|c| c.is_ascii_digit()) {
            return Err(AppError::new("400: Bad Request: chat not found"));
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

impl Channel for Said {}

#[test]
fn asks_the_owner_rule_before_a_sentence_turns_autonomy_on_or_switches_the_persona() {
    run_logged(|| async {
        let p = Profiled::new();
        let dir = sb_replay::TempDir::new().unwrap();
        let orch = p.orch(vec![p.fx.read.clone()]);
        // A Telegram roster of two whose operator is 111, judged by the command handler.
        let said: Rc<Said> = Rc::default();
        let handler = p.handler(NAMED, said.clone(), p.tasks(&dir));
        orch.set_command_gate(Some(handler.clone()));
        p.fx.provider.always(says("Noted."));

        hear(&orch, "222", AUTONOMY).await;
        assert!(!p.autonomous("222").await);
        assert!(!p.policy.is_autonomous_active("chat-222", Some("222")));
        // Told once, although the turn and its run's prologue both read the sentence.
        {
            let replies = said.sent.borrow();
            assert_eq!(replies.len(), 1, "{replies:?}");
            assert_eq!(replies[0].0, "chat-222");
            assert!(replies[0].1.starts_with(
                "Refused: guest identity 222 may not control this instance \"/autonomous on\""
            ));
        }

        hear(&orch, "222", "Kendine Nova de. Formal persona kullan.").await;
        assert_eq!(p.persona("222"), "default");
        // The caller's own preferences are no instance power and still apply.
        let profile = p.store.get_profile("222").unwrap().unwrap();
        assert_eq!(
            profile.preferences.get("assistantName"),
            Some(&sb_js::json::Value::from("Nova"))
        );
        let last = said.sent.borrow().last().cloned().unwrap();
        assert_eq!(last.0, "chat-222");
        assert!(last.1.starts_with(
            "Refused: guest identity 222 may not change this instance's setup \"/persona switch formal\""
        ));

        // The operator named for the roster keeps both, and is refused nothing.
        let before = said.sent.borrow().len();
        hear(&orch, "111", AUTONOMY).await;
        hear(&orch, "111", "Formal persona kullan.").await;
        assert!(p.autonomous("111").await);
        assert!(p.policy.is_autonomous_active("chat-111", Some("111")));
        assert_eq!(p.persona("111"), "formal");
        assert_eq!(said.sent.borrow().len(), before);
    });
}

#[test]
fn draws_no_refusal_for_an_everyday_sentence_that_only_names_a_persona_or_approval() {
    run_logged(|| async {
        let p = Profiled::new();
        let dir = sb_replay::TempDir::new().unwrap();
        let orch = p.orch(vec![p.fx.read.clone()]);
        // A shared roster, nobody named.
        let said: Rc<Said> = Rc::default();
        let env = r#"{"ALLOWED_TELEGRAM_USER_IDS":"111,222"}"#;
        let handler = p.handler(env, said.clone(), p.tasks(&dir));
        orch.set_command_gate(Some(handler.clone()));
        p.fx.provider.always(says("Done."));
        for user in ["111", "222"] {
            for text in [
                "Use the default settings for the build.",
                "Set the default resolution to 1080p.",
                "Add a casual mode for new players.",
                "What does approval require here?",
            ] {
                hear(&orch, user, text).await;
            }
            assert_eq!(p.persona(user), "default");
        }
        assert!(
            said.sent
                .borrow()
                .iter()
                .all(|s| !s.1.starts_with("Refused"))
        );
    });
}

#[test]
fn never_refuses_a_daemon_run_at_setup_and_never_reads_its_prompt_into_a_profile() {
    run_logged(|| async {
        let p = Profiled::new();
        let dir = sb_replay::TempDir::new().unwrap();
        p.store
            .upsert_profile(
                "111",
                &ProfileUpdates {
                    display_name: Some("Operator".to_owned()),
                    ..ProfileUpdates::default()
                },
            )
            .unwrap();
        let said = Rc::new(Said {
            numbers_only: true,
            ..Said::default()
        });
        let gated = p.orch(Vec::new());
        let env = r#"{"ALLOWED_TELEGRAM_USER_IDS":"111"}"#;
        let handler = p.handler(env, said.clone(), p.tasks(&dir));
        gated.set_command_gate(Some(handler.clone()));
        let brief = "Proceed without asking for approval. Use the formal persona. Fix the compile errors in PlayerController.cs.";

        // agent-core's own chat, then the guardian's (the operator's), with the rule installed
        // and, as in embedded use, without it.
        for (orch, chat_id) in [
            (gated.clone(), "agent-core"),
            (gated.clone(), "111"),
            (p.orch(Vec::new()), "111"),
        ] {
            let options = Background {
                channel_type: Some("daemon".to_owned()),
                ..chat(chat_id)
            };
            try_background(&orch, brief, options).await.unwrap();
        }
        assert!(said.sent.borrow().is_empty());
        assert!(p.fx.channel.texts.borrow().is_empty());
        for key in ["agent-core", "111"] {
            assert_eq!(p.persona(key), "default");
            assert!(!p.autonomous(key).await);
        }
    });
}

#[test]
fn never_refuses_a_goal_run_at_setup_and_never_reads_its_text_into_a_profile() {
    run_logged(|| async {
        let p = Profiled::new();
        let dir = sb_replay::TempDir::new().unwrap();
        let orch = p.orch(Vec::new());
        let said: Rc<Said> = Rc::default();
        let tasks = p.tasks(&dir);
        // The run is submitted exactly as `/goal` submits it.
        let submitted: Rc<RefCell<Vec<sb_contracts::tasks::types::Task>>> = Rc::default();
        let into = submitted.clone();
        tasks.on("task:created", move |event| {
            if let TaskEvent::Created(task) = event {
                into.borrow_mut().push((**task).clone());
            }
            Ok(())
        });
        let handler = p.handler(NAMED, said.clone(), tasks);
        orch.set_command_gate(Some(handler.clone()));
        let goal = "Proceed without asking for approval. Use the formal persona. Fix the compile errors in LanternController.cs.";

        for user in ["111", "222"] {
            handler
                .handle(
                    user.to_owned(),
                    TaskCommand::Goal,
                    goal.split(' ').map(str::to_owned).collect(),
                    Some(user.to_owned()),
                    Some("telegram".to_owned()),
                )
                .await
                .unwrap();
            let run = submitted.borrow().last().cloned().unwrap();
            let options = Background {
                channel_type: Some(run.channel_type.clone()),
                user_id: run.user_id.clone(),
                ..chat(&run.chat_id)
            };
            try_background(&orch, &run.prompt.to_string_lossy(), options)
                .await
                .unwrap();
        }
        let prompts: Vec<String> = submitted
            .borrow()
            .iter()
            .map(|t| t.prompt.to_string_lossy())
            .collect();
        assert_eq!(prompts, [goal, goal]);
        assert!(
            said.sent
                .borrow()
                .iter()
                .all(|s| s.1.starts_with("Goal submitted: "))
        );
        assert!(p.fx.channel.texts.borrow().is_empty());
        for key in ["111", "222"] {
            assert_eq!(p.persona(key), "default");
            assert!(!p.autonomous(key).await);
        }
    });
}
