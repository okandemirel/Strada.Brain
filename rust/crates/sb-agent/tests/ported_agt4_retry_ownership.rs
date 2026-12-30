//! `orchestrator-retry-ownership.test.ts` (ORC-14): `/retry` and `/continue` act as the owner.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod ag2_turns_support;

use std::cell::RefCell;
use std::rc::Rc;

use ag2_turns_support::*;
use sb_agent::agents::orchestrator::{CheckpointParams, Orchestrator, Resubmission};
use sb_contracts::AppError;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::traits::{TaskControl, TaskControlSubmitOptions};
use sb_goals::tasks::checkpoint_replay::ReplayStart;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_records::checkpoint_store::{Checkpoint, TaskCheckpointStore};
use sb_replay::TempDir;
use sb_sqlite::Db;

/// What `handleMessage` was given, in place of running it.
type Handled = Rc<RefCell<Vec<IncomingMessage>>>;

/// The one blocked task of the case, and the ids it was told to fail.
struct Tasks {
    owner: Option<String>,
    chat: String,
    channel: String,
    conversation: Option<String>,
    failed: RefCell<Vec<String>>,
}

impl TaskControl for Tasks {
    fn submit(
        &self,
        _: String,
        _: String,
        _: String,
        _: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        Err(AppError::new("unused"))
    }
    fn get_status(&self, _: String) -> Result<Option<Task>, AppError> {
        Ok(Some(Task {
            id: "task-1".to_owned(),
            chat_id: self.chat.clone(),
            channel_type: self.channel.clone(),
            conversation_id: self.conversation.clone(),
            monitor_scope: None,
            user_id: self.owner.clone(),
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: JsString::new(),
            status: TaskStatus::Blocked,
            prompt: js("deploy the build to production"),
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
        }))
    }
    fn list_active_tasks(&self, _: String) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn fail(&self, task_id: String, _: String) -> Result<(), AppError> {
        self.failed.borrow_mut().push(task_id);
        Ok(())
    }
}

struct Harness {
    orch: Rc<Orchestrator>,
    handled: Handled,
    tasks: Rc<Tasks>,
    _project: TempDir,
}

fn harness(owner: Option<&str>, chat: &str, channel: &str, conversation: Option<&str>) -> Harness {
    let project = TempDir::new().unwrap();
    let model = Model::new(queued(Vec::new(), None));
    let sent: Rc<Chan> = Rc::default();
    let mut opts = options(&model, Vec::new(), &sent, &project.path());
    let handled: Handled = Rc::default();
    let seen = handled.clone();
    opts.test_hooks.handle_message = Some(Rc::new(move |message| {
        seen.borrow_mut().push(message);
        Box::pin(std::future::ready(Ok(())))
    }));
    let orch = Orchestrator::new(opts).unwrap();
    let tasks = Rc::new(Tasks {
        owner: owner.map(str::to_owned),
        chat: chat.to_owned(),
        channel: channel.to_owned(),
        conversation: conversation.map(str::to_owned),
        failed: RefCell::default(),
    });
    orch.set_task_manager(tasks.clone());
    Harness {
        orch,
        handled,
        tasks,
        _project: project,
    }
}

fn shared(owner: Option<&str>) -> Harness {
    harness(owner, "shared-channel", "discord", None)
}

impl Harness {
    /// Runs `/retry` and waits for the detached message to reach `handleMessage`.
    async fn retry(&self, user: &str) -> Resubmission {
        let outcome = self.orch.resubmit_blocked_task("task-1", Some(user));
        if matches!(outcome, Resubmission::Submitted) {
            while self.handled.borrow().is_empty() {
                sb_rt::yield_now().await;
            }
        }
        outcome
    }

    fn only(&self) -> IncomingMessage {
        let handled = self.handled.borrow();
        assert_eq!(handled.len(), 1);
        handled[0].clone()
    }
}

mod resubmit_blocked_task {
    use super::*;

    #[test]
    fn another_users_retry_is_refused_and_the_owners_task_is_untouched() {
        run(async {
            let h = shared(Some("user-A"));
            let result = h.retry("user-B").await;
            assert!(
                matches!(result, Resubmission::Error { ref reason } if reason == "user_mismatch")
            );
            assert!(h.tasks.failed.borrow().is_empty());
            assert!(h.handled.borrow().is_empty());
        });
    }

    #[test]
    fn the_owners_own_retry_resubmits() {
        run(async {
            let h = shared(Some("user-A"));
            assert!(matches!(h.retry("user-A").await, Resubmission::Submitted));
            assert_eq!(h.tasks.failed.borrow().len(), 1);
            let message = h.only();
            assert_eq!(message.user_id, "user-A");
            assert_eq!(message.text, js("deploy the build to production"));
        });
    }

    #[test]
    fn a_task_with_no_recorded_owner_stays_retryable() {
        run(async {
            let h = shared(None);
            assert!(matches!(h.retry("user-B").await, Resubmission::Submitted));
        });
    }

    #[test]
    fn reruns_in_the_tasks_conversation_not_the_connections_chat_id() {
        run(async {
            let h = harness(Some("profile-7"), "conn-5b1d", "web", Some("profile-7"));
            h.retry("profile-7").await;
            let message = h.only();
            assert_eq!(message.channel_type, ChannelType::Web);
            assert_eq!(message.chat_id, "conn-5b1d");
            assert_eq!(message.user_id, "profile-7");
            assert_eq!(message.conversation_id.as_deref(), Some("profile-7"));
        });
    }

    #[test]
    fn an_ownerless_task_reruns_as_the_caller_not_as_an_empty_user() {
        run(async {
            let h = shared(None);
            h.retry("user-B").await;
            assert_eq!(h.only().user_id, "user-B");
        });
    }
}

mod continue_from_checkpoint {
    use super::*;

    struct Resume {
        h: Harness,
        store: Rc<TaskCheckpointStore>,
        _dir: TempDir,
    }

    fn resume() -> Resume {
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let mut store = TaskCheckpointStore::new(db, format!("{}/checkpoints.db", dir.path()))
            .with_strada_home(format!("{}/home", dir.path()));
        store.initialize().unwrap();
        let store = Rc::new(store);
        let h = shared(None);
        h.orch.set_task_checkpoint_store(store.clone());
        Resume {
            h,
            store,
            _dir: dir,
        }
    }

    /// Saves a checkpoint `build the second level` with these fields, resumes it, and returns
    /// what reached `handleMessage`.
    async fn resumed(
        fields: &[(&str, &str)],
        chat: &str,
        task: &str,
        user: &str,
    ) -> IncomingMessage {
        let r = resume();
        let mut cp = Object::new();
        for (key, value) in fields {
            cp.insert(*key, Value::from(*value));
        }
        cp.insert("taskId", task);
        cp.insert("chatId", chat);
        cp.insert("timestamp", sb_rt::date_now());
        cp.insert("stage", "provider_failed");
        cp.insert("lastUserMessage", "build the second level");
        cp.insert("touchedFiles", Value::Array(Vec::new()));
        r.store.save(&Checkpoint::from_object(cp)).await.unwrap();
        let start =
            r.h.orch
                .clone()
                .continue_from_checkpoint(
                    chat.to_owned(),
                    Some(task.to_owned()),
                    Some(user.to_owned()),
                )
                .await;
        let ReplayStart::Resumed { carried } = start else {
            panic!("not resumed");
        };
        let _ = carried.await;
        r.h.only()
    }

    #[test]
    fn replays_a_shared_channel_checkpoint_as_its_owner_on_its_channel() {
        run(async {
            let message = resumed(
                &[("userId", "user-A"), ("channelType", "discord")],
                "shared-channel",
                "task-7",
                "user-A",
            )
            .await;
            assert_eq!(message.channel_type, ChannelType::Discord);
            assert_eq!(message.chat_id, "shared-channel");
            assert_eq!(message.user_id, "user-A");
            assert_eq!(message.text, js("build the second level"));
        });
    }

    #[test]
    fn keeps_a_web_owners_profile_and_conversation_not_the_connections_chat_id() {
        run(async {
            let message = resumed(
                &[
                    ("userId", "profile-7"),
                    ("channelType", "web"),
                    ("conversationId", "profile-7"),
                ],
                "conn-5b1d",
                "task-8",
                "profile-7",
            )
            .await;
            assert_eq!(message.channel_type, ChannelType::Web);
            assert_eq!(message.chat_id, "conn-5b1d");
            assert_eq!(message.user_id, "profile-7");
            assert_eq!(message.conversation_id.as_deref(), Some("profile-7"));
        });
    }

    #[test]
    fn a_checkpoint_with_no_recorded_owner_resumes_as_the_caller_not_as_the_chat_id() {
        run(async {
            let message = resumed(&[], "shared-channel", "task-9", "user-B").await;
            assert_eq!(message.user_id, "user-B");
        });
    }

    #[test]
    fn the_orchestrators_checkpoint_writers_record_where_the_owner_was_talking() {
        run(async {
            let r = resume();
            let params = |last: &str| CheckpointParams {
                task_id: "task-1".to_owned(),
                chat_id: "conn-5b1d".to_owned(),
                user_id: Some("profile-7".to_owned()),
                channel_type: Some("web".to_owned()),
                conversation_id: Some("profile-7".to_owned()),
                last_user_message: js(last),
                touched_files: Vec::new(),
            };
            let written = |last: &'static str| {
                let store = r.store.clone();
                async move {
                    let cp = store.load_by_task_id(&js("task-1")).await.unwrap().unwrap();
                    assert_eq!(cp.text("lastUserMessage"), Some(&js(last)));
                    assert_eq!(cp.text("channelType"), Some(&js("web")));
                    assert_eq!(cp.text("conversationId"), Some(&js("profile-7")));
                }
            };
            r.h.orch
                .clone()
                .save_budget_exceeded_checkpoint_for_tests(params("x"), 1.0, 2.0)
                .await
                .unwrap();
            written("x").await;
            r.h.orch
                .clone()
                .save_rolling_checkpoint_for_tests(params("y"))
                .await
                .unwrap();
            written("y").await;
        });
    }
}
