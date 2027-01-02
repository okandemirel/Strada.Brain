//! `src/tasks/message-router.answer.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::types::{Task, TaskCommand};
use sb_contracts::traits::CommandGate;
use sb_js::JsString;
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_rt::{date_now, sleep};
use sb_tasks::tasks::message_router::{MessageRouter, MessageRouterOptions};
use sb_tasks::tasks::pending_question::QUESTION_NOTICE;
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskEvent, TaskManager};
use sb_turn::agents::orchestrator_write_gate::ChatWork;

use support::{Stores, js, run};

struct Commands;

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

const WINDOW_MS: f64 = 60_000.0;

struct Room {
    /// Keeps the database and its directory for as long as the room.
    _stores: Stores,
    tasks: Rc<TaskManager>,
    router: Rc<MessageRouter>,
}

impl Room {
    fn new() -> Self {
        let stores = Stores::new();
        let (tasks, _) = stores.manager();
        let db = stores.db.clone();
        let chat_work: ChatWork =
            Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())));
        let router = MessageRouter::new(
            tasks.clone(),
            Rc::new(Commands),
            None,
            &[],
            MessageRouterOptions {
                burst_window_ms: WINDOW_MS,
                max_burst_messages: f64::INFINITY,
                metrics: None,
            },
            chat_work,
        );
        Room {
            _stores: stores,
            tasks,
            router,
        }
    }

    /// The task a message from this person submits, once its burst window has closed.
    async fn say_as(&self, text: &str, chat_id: &str, who: &str) -> Task {
        let msg = IncomingMessage {
            channel_type: ChannelType::Web,
            chat_id: chat_id.to_owned(),
            conversation_id: Some(who.to_owned()),
            monitor_scope: None,
            user_id: who.to_owned(),
            text: js(text),
            attachments: None,
            reply_to: None,
            reply_token: None,
            timestamp: date_now(),
        };
        let submitted: Rc<RefCell<Option<Task>>> = Rc::default();
        let into = submitted.clone();
        self.tasks.once("task:created", move |event| {
            if let TaskEvent::Created(task) = event {
                *into.borrow_mut() = Some((**task).clone());
            }
            Ok(())
        });
        self.router.clone().route(msg).await.unwrap();
        sleep(WINDOW_MS).await;
        submitted.borrow_mut().take().unwrap()
    }

    async fn say(&self, text: &str) -> Task {
        self.say_as(text, "socket-2", "profile-1").await
    }

    fn submit(&self, prompt: &str, campaign: Option<&str>) -> Task {
        self.tasks
            .submit(
                "socket-1",
                "web",
                &js(prompt),
                SubmitOptions {
                    user_id: Some("profile-1".to_owned()),
                    conversation_id: Some("profile-1".to_owned()),
                    campaign_id: campaign.map(str::to_owned),
                    ..SubmitOptions::default()
                },
            )
            .unwrap()
    }

    fn running(&self) -> Task {
        self.submit("Build the orchard game", None)
    }

    fn block(&self, task: &Task, result: &str) {
        self.tasks.block(&task.id, &js(result)).unwrap();
    }

    fn ask(&self, task: &Task) {
        self.block(task, "Seeds or seasons?\n\n1. Seeds\n2. Seasons");
        self.tasks
            .append_task_notice(&task.id, &js(QUESTION_NOTICE))
            .unwrap();
    }

    /// A task that stopped on a question, asked on an earlier socket.
    fn asked(&self, campaign: Option<&str>) -> Task {
        let task = self.submit("Build the orchard game", campaign);
        self.ask(&task);
        task
    }

    fn close(&self) {
        self.router.dispose();
    }
}

#[test]
fn continues_that_task_with_the_request_the_question_and_the_answer() {
    run(async {
        let room = Room::new();
        let question = room.asked(None);

        let next = room.say("the second one").await;

        assert_eq!(next.parent_id, Some(question.id));
        assert_eq!(next.chat_id, "socket-2");
        for part in [
            "Build the orchard game",
            "Seeds or seasons?",
            "2. Seasons",
            "the second one",
        ] {
            assert!(next.prompt.to_string().contains(part), "{part}");
        }
        room.close();
    });
}

#[test]
fn answers_once_the_message_after_it_is_a_request_of_its_own() {
    run(async {
        let room = Room::new();
        room.asked(None);
        room.say("the second one").await;

        let next = room.say("now add a scoreboard").await;

        assert_eq!(next.prompt, js("now add a scoreboard"));
        assert_eq!(next.parent_id, None);
        room.close();
    });
}

#[test]
fn reaches_the_question_when_a_follow_up_was_sent_while_the_run_was_still_working() {
    run(async {
        let room = Room::new();
        let first = room.running();
        let follow_up = room.submit("also make the trees blue", None);
        room.ask(&first);
        room.block(
            &follow_up,
            "Transient failure — boom. Auto-retry 1/10 in ~30s.",
        );

        assert_eq!(room.say("the second one").await.parent_id, Some(first.id));
        room.close();
    });
}

#[test]
fn reaches_the_question_when_a_campaign_sprint_was_submitted_after_it() {
    run(async {
        let room = Room::new();
        let question = room.asked(None);
        room.submit("sprint 2 of the orchard campaign", Some("campaign-1"));

        assert_eq!(
            room.say("the second one").await.parent_id,
            Some(question.id)
        );
        room.close();
    });
}

#[test]
fn answers_the_newest_question_and_does_not_then_dig_up_an_older_one() {
    run(async {
        let room = Room::new();
        let older = room.submit("Build the pond", None);
        let newer = room.submit("Build the barn", None);
        room.ask(&older);
        sleep(5.0).await;
        room.ask(&newer);

        assert_eq!(room.say("the second one").await.parent_id, Some(newer.id));
        assert_eq!(room.say("now add a scoreboard").await.parent_id, None);
        room.close();
    });
}

#[test]
fn is_not_read_into() {
    run(async {
        type Arrange = fn(&Room);
        let rows: [(&str, Arrange, &str); 3] = [
            (
                "another person's message",
                |room| {
                    room.asked(None);
                },
                "profile-2",
            ),
            (
                "a campaign's sprint",
                |room| {
                    room.asked(Some("campaign-1"));
                },
                "profile-1",
            ),
            (
                "an ordinary block",
                |room| {
                    let task = room.submit("Build it", None);
                    room.block(&task, "Transient failure — boom. Auto-retry 1/10 in ~30s.");
                },
                "profile-1",
            ),
        ];
        for (name, arrange, who) in rows {
            let room = Room::new();
            arrange(&room);

            let next = room.say_as("the second one", "socket-2", who).await;

            assert_eq!(next.prompt, js("the second one"), "{name}");
            room.close();
        }
    });
}
