//! `src/campaign/campaign-reconnect.test.ts`: a web chat id belongs to the socket, so after a
//! restart or a long disconnect the same person writes from a new one. Their gate, cancel and
//! revive must still find the campaign, and nobody else's message may take it.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::orchestrator_contract::{IBackgroundExecutor, ProgressSink};
use sb_contracts::tasks::types::{Task, TaskCommand};
use sb_contracts::traits::CommandGate;
use sb_js::JsString;
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_records::tasks::task_storage::TaskStorage;
use sb_rt::AbortSignal;
use sb_tasks::tasks::message_router::{MessageRouter, MessageRouterOptions};
use sb_tasks::tasks::task_manager::TaskManager;
use sb_turn::agents::orchestrator_write_gate::ChatWork;

use super::super::commands::CampaignContext;
use super::{CampaignManager, Rig, js, run_test, write};

struct Idle;

impl IBackgroundExecutor for Idle {
    fn enqueue(&self, _: Task, _: AbortSignal, _: ProgressSink) -> Result<(), AppError> {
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

type OnCommand = Box<dyn FnOnce()>;

/// The command handler: `handle` is the test's spy.
#[derive(Default)]
struct Commands {
    handled: RefCell<usize>,
    next: RefCell<Option<OnCommand>>,
}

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
        _: String,
        _: TaskCommand,
        _: Vec<sb_js::JsString>,
        _: Option<String>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        *self.handled.borrow_mut() += 1;
        if let Some(next) = self.next.borrow_mut().take() {
            next();
        }
        Ok(())
    }

    async fn handle_object_member(
        &self,
        _: String,
        _: &'static str,
        _: Vec<sb_js::JsString>,
        _: Option<String>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }

    async fn try_handle_implicit_recovery(
        &self,
        _: String,
        _: JsString,
        _: Option<String>,
        _: Option<String>,
    ) -> Result<bool, AppError> {
        Ok(false)
    }
}

#[derive(Clone, Copy, Debug)]
enum Entry {
    Route,
    PreRoute,
}

struct Held {
    rig: Rig,
    manager: Rc<CampaignManager>,
    router: Rc<MessageRouter>,
    commands: Rc<Commands>,
    id: String,
}

/// A campaign held at the approval gate, started from the first socket.
fn held() -> Held {
    let rig = Rig::new("");
    write(rig.path("docs/Orchard_GDD.md"), "# Orchard GDD");
    let manager = rig.manager();
    let db = rig.db.clone();
    let storage = Rc::new(TaskStorage::new(db.clone(), rig.path("tasks.db")));
    storage.initialize().unwrap();
    let tasks = TaskManager::new(storage, Rc::new(Idle), None);
    let chat_work: ChatWork =
        Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())));
    let commands: Rc<Commands> = Rc::default();
    let router = MessageRouter::new(
        tasks,
        commands.clone(),
        None,
        &[],
        MessageRouterOptions {
            burst_window_ms: 5.0,
            max_burst_messages: 5.0,
            metrics: None,
        },
        chat_work,
    );
    router.set_campaign_manager(manager.clone());
    let ctx = CampaignContext {
        chat_id: "socket-1".into(),
        channel_type: "web".into(),
        user_id: "profile-1".into(),
        conversation_id: Some("profile-1".into()),
    };
    let campaign = manager
        .start_from_idea(&ctx, &js("an orchard game"))
        .unwrap();
    let id = campaign.with(|c| c.id.clone());
    rig.change(&id, |c| {
        c.state = sb_acceptance::campaign::model::CampaignState::AwaitingApproval;
    });
    Held {
        rig,
        manager,
        router,
        commands,
        id,
    }
}

impl Held {
    async fn send(&self, entry: Entry, message: IncomingMessage) {
        match entry {
            Entry::Route => {
                self.router.clone().route(message).await.unwrap();
            }
            Entry::PreRoute => {
                self.router.clone().pre_route(message).await.unwrap();
            }
        }
    }

    async fn end(self) {
        self.router.dispose();
        self.manager.dispose().unwrap().await;
    }
}

fn said(chat_id: &str, text: &str, who: &str, conversation: &str) -> IncomingMessage {
    IncomingMessage {
        channel_type: ChannelType::Web,
        chat_id: chat_id.into(),
        conversation_id: Some(conversation.into()),
        monitor_scope: None,
        user_id: who.into(),
        text: js(text),
        attachments: None,
        reply_to: None,
        reply_token: None,
        timestamp: sb_rt::date_now(),
    }
}

#[test]
fn answers_a_cancel_sent_in_words() {
    for entry in [Entry::Route, Entry::PreRoute] {
        run_test(async move {
            let held = held();
            held.send(
                entry,
                said("socket-2", "campaign cancel", "profile-1", "profile-1"),
            )
            .await;

            let stored = held.rig.get(&held.id);
            assert_eq!(stored.state.as_str(), "cancelled", "{entry:?}");
            assert_eq!(stored.chat_id, "socket-2", "{entry:?}");
            held.end().await;
        });
    }
}

#[test]
fn is_this_chats_campaign_before_a_slash_command_runs() {
    for entry in [Entry::Route, Entry::PreRoute] {
        run_test(async move {
            let held = held();
            let found: Rc<RefCell<Option<String>>> = Rc::default();
            let (storage, seen) = (held.rig.storage.clone(), found.clone());
            *held.commands.next.borrow_mut() = Some(Box::new(move || {
                let campaign = storage.find_awaiting_approval("socket-2", None).unwrap();
                *seen.borrow_mut() = campaign.map(|c| c.id.clone());
            }));

            held.send(
                entry,
                said("socket-2", "/campaign cancel", "profile-1", "profile-1"),
            )
            .await;

            assert_eq!(*held.commands.handled.borrow(), 1, "{entry:?}");
            assert_eq!(
                found.borrow().as_deref(),
                Some(held.id.as_str()),
                "{entry:?}"
            );
            held.end().await;
        });
    }
}

#[test]
fn stays_where_it_is_for_another_person_or_a_message_that_names_no_conversation() {
    run_test(async {
        let held = held();
        held.send(
            Entry::PreRoute,
            said("socket-2", "campaign cancel", "profile-2", "profile-2"),
        )
        .await;
        held.send(
            Entry::PreRoute,
            said("socket-3", "campaign cancel", "profile-1", ""),
        )
        .await;

        let stored = held.rig.get(&held.id);
        assert_eq!(stored.chat_id, "socket-1");
        assert_eq!(stored.state.as_str(), "awaiting-approval");
        held.end().await;
    });
}
