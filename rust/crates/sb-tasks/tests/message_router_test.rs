//! `tasks/message-router.test.ts` (all but the cooldown case, which is beside the router) and
//! `tasks/message-router.preroute.test.ts`, over the real task manager and command handler.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::{
    Attachment, ChannelType, IncomingMessage,
};
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::types::TaskCancelReason;
use sb_contracts::tasks::types::{Task, TaskCommand, TaskStatus};
use sb_contracts::traits::{CampaignControl, CommandGate};
use sb_js::JsString;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_rt::sleep;
use sb_tasks::tasks::command_handler::{CommandHandler, CommandHandlerDeps, CommandHandlerOptions};
use sb_tasks::tasks::message_router::{MessageRouter, MessageRouterOptions};
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskEvent, TaskManager};
use sb_turn::agents::orchestrator_write_gate::ChatWork;

use support::{Executor, Stores, js, run};

const WINDOW_MS: f64 = 25.0;

/// What the channel was told: kind, chat, text.
#[derive(Default)]
struct Said(RefCell<Vec<(&'static str, String, String)>>);

impl Said {
    fn of(&self, kind: &str) -> Vec<(String, String)> {
        self.0
            .borrow()
            .iter()
            .filter(|said| said.0 == kind)
            .map(|said| (said.1.clone(), said.2.clone()))
            .collect()
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Said {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.0
            .borrow_mut()
            .push(("text", chat_id.to_owned(), text.to_string_lossy()));
        Ok(())
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.0
            .borrow_mut()
            .push(("markdown", chat_id.to_owned(), markdown.to_string_lossy()));
        Ok(())
    }
}

impl Channel for Said {}

/// A command: chat, command, arguments, user, channel.
type Handled = (String, TaskCommand, Vec<String>, String, String);

/// A command handler that only notes what it was asked.
#[derive(Default)]
struct Gate {
    handled: RefCell<Vec<Handled>>,
    probes: RefCell<Vec<(String, String, String, String)>>,
    recovers: bool,
}

#[async_trait::async_trait(?Send)]
impl CommandGate for Gate {
    async fn command_gate(
        &self,
        _: ChatCaller,
        _: TaskCommand,
        _: Vec<sb_js::JsString>,
    ) -> Result<bool, AppError> {
        Ok(false)
    }

    async fn handle(
        &self,
        chat: String,
        command: TaskCommand,
        args: Vec<sb_js::JsString>,
        user: Option<String>,
        channel: Option<String>,
    ) -> Result<(), AppError> {
        let args: Vec<String> = args.iter().map(|a| a.to_string_lossy()).collect();
        self.handled.borrow_mut().push((
            chat,
            command,
            args,
            user.unwrap_or_default(),
            channel.unwrap_or_default(),
        ));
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
        chat: String,
        text: JsString,
        user: Option<String>,
        channel: Option<String>,
    ) -> Result<bool, AppError> {
        self.probes.borrow_mut().push((
            chat,
            text.to_string_lossy(),
            user.unwrap_or_default(),
            channel.unwrap_or_default(),
        ));
        Ok(self.recovers)
    }
}

/// A campaign layer that takes a message or leaves it.
#[derive(Default)]
struct Campaign {
    takes: bool,
    asked: RefCell<u32>,
}

#[async_trait::async_trait(?Send)]
impl CampaignControl for Campaign {
    fn follow_requester(&self, _: IncomingMessage) -> Result<(), AppError> {
        Ok(())
    }

    async fn try_handle_incoming(&self, _: IncomingMessage) -> Result<bool, AppError> {
        *self.asked.borrow_mut() += 1;
        Ok(self.takes)
    }
}

struct World {
    /// Keeps the database and its directory for as long as the world.
    stores: Stores,
    tasks: Rc<TaskManager>,
    executor: Rc<Executor>,
    created: Rc<RefCell<Vec<Task>>>,
    said: Rc<Said>,
}

impl World {
    fn new() -> Self {
        let stores = Stores::new();
        let (tasks, executor) = stores.manager();
        let created: Rc<RefCell<Vec<Task>>> = Rc::default();
        let into = created.clone();
        tasks.on("task:created", move |event| {
            if let TaskEvent::Created(task) = event {
                into.borrow_mut().push((**task).clone());
            }
            Ok(())
        });
        World {
            stores,
            tasks,
            executor,
            created,
            said: Rc::default(),
        }
    }

    fn chat_work(&self) -> ChatWork {
        let db = self.stores.db.clone();
        Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())))
    }

    fn router(
        &self,
        gate: Rc<dyn CommandGate>,
        notices: &[&str],
        metrics: Option<Rc<MetricsCollector>>,
    ) -> Rc<MessageRouter> {
        let notices: Vec<String> = notices.iter().map(|n| (*n).to_owned()).collect();
        MessageRouter::new(
            self.tasks.clone(),
            gate,
            Some(self.said.clone()),
            &notices,
            MessageRouterOptions {
                burst_window_ms: WINDOW_MS,
                max_burst_messages: 8.0,
                metrics,
            },
            self.chat_work(),
        )
    }

    fn prompts(&self) -> Vec<String> {
        self.created
            .borrow()
            .iter()
            .map(|t| t.prompt.to_string_lossy())
            .collect()
    }

    fn busy(&self) {
        self.tasks
            .submit("chat-1", "cli", &js("earlier"), SubmitOptions::default())
            .unwrap();
        self.created.borrow_mut().clear();
    }
}

fn message(text: &str) -> IncomingMessage {
    from(text, ChannelType::Cli, "chat-1", "user-1")
}

fn from(text: &str, channel_type: ChannelType, chat: &str, user: &str) -> IncomingMessage {
    IncomingMessage {
        channel_type,
        chat_id: chat.to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: user.to_owned(),
        text: js(text),
        attachments: None,
        reply_to: None,
        reply_token: None,
        timestamp: sb_rt::date_now(),
    }
}

async fn routed(router: &Rc<MessageRouter>, messages: &[IncomingMessage]) {
    for msg in messages {
        router.clone().route(msg.clone()).await.unwrap();
    }
    sleep(WINDOW_MS).await;
    for _ in 0..8 {
        sb_rt::set_immediate().await;
    }
}

// ---- message-router.test.ts ----

fn counted(messages: &'static [&'static str]) {
    run(async move {
        let world = World::new();
        let metrics = Rc::new(MetricsCollector::new());
        let router = world.router(Rc::new(Gate::default()), &[], Some(metrics.clone()));
        let messages: Vec<_> = messages.iter().map(|m| message(m)).collect();
        routed(&router, &messages).await;
        assert_eq!(world.prompts().len(), 1);
        assert_eq!(metrics.get_snapshot(None).total_messages, 1.0);
    });
}

#[test]
fn records_one_message_per_submitted_batch_on_the_collector() {
    counted(&["analyze the project"]);
}

#[test]
fn counts_a_coalesced_burst_as_one_message() {
    counted(&["first", "second"]);
}

#[test]
fn two_senders_in_one_room_inside_the_burst_window_are_two_requests() {
    run(async {
        let world = World::new();
        let router = world.router(Rc::new(Gate::default()), &[], None);
        let as_user = |text, user| from(text, ChannelType::Cli, "chat-1", user);
        routed(
            &router,
            &[
                as_user("add a pause menu", "user-A"),
                as_user("fix the jump height", "user-B"),
            ],
        )
        .await;
        let by_user: Vec<(String, String)> = world
            .created
            .borrow()
            .iter()
            .map(|t| (t.user_id.clone().unwrap(), t.prompt.to_string_lossy()))
            .collect();
        assert_eq!(by_user.len(), 2);
        assert!(by_user[0].0 == "user-A" && by_user[0].1.contains("pause menu"));
        assert!(by_user[1].0 == "user-B" && by_user[1].1.contains("jump height"));
        // The same sender's consecutive messages still coalesce.
        world.created.borrow_mut().clear();
        routed(
            &router,
            &[as_user("first", "user-A"), as_user("second", "user-A")],
        )
        .await;
        assert_eq!(world.prompts().len(), 1);
    });
}

#[test]
fn works_without_a_metrics_collector() {
    run(async {
        let world = World::new();
        let router = world.router(Rc::new(Gate::default()), &[], None);
        routed(&router, &[message("no metrics wired")]).await;
        assert_eq!(world.prompts().len(), 1);
    });
}

#[test]
fn sends_startup_notices_once_before_the_first_task() {
    run(async {
        let world = World::new();
        let gate = Rc::new(Gate::default());
        let router = world.router(
            gate.clone(),
            &[
                "RAG disabled: no compatible embedding provider found.",
                "Daemon disabled: budget is missing.",
            ],
            None,
        );
        routed(
            &router,
            &[message("analyze the project"), message("list systems")],
        )
        .await;
        let notices = world.said.of("markdown");
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].0, "chat-1");
        assert!(notices[0].1.contains("*System Status*"));
        assert_eq!(world.prompts().len(), 1);
        assert!(world.prompts()[0].contains("[User message 1]"));
        assert!(gate.handled.borrow().is_empty());
    });
}

fn command_of(command: TaskCommand) -> Handled {
    (
        "chat-1".to_owned(),
        command,
        Vec::new(),
        "user-1".to_owned(),
        "cli".to_owned(),
    )
}

#[test]
fn still_routes_commands_after_sending_startup_notices() {
    run(async {
        let world = World::new();
        let gate = Rc::new(Gate::default());
        let router = world.router(gate.clone(), &["Instinct embeddings disabled."], None);
        routed(&router, &[message("/help")]).await;
        assert_eq!(world.said.of("markdown").len(), 1);
        assert_eq!(*gate.handled.borrow(), [command_of(TaskCommand::Help)]);
        assert!(world.prompts().is_empty());
    });
}

#[test]
fn flushes_a_pending_batch_before_handling_a_command() {
    run(async {
        let world = World::new();
        let gate = Rc::new(Gate::default());
        let router = world.router(gate.clone(), &[], None);
        router.clone().route(message("first")).await.unwrap();
        router.clone().route(message("/status")).await.unwrap();
        // No window has passed: the command flushed the burst.
        assert_eq!(world.prompts(), ["first"]);
        let task = world.created.borrow()[0].clone();
        assert_eq!(
            (task.chat_id.as_str(), task.channel_type.as_str()),
            ("chat-1", "cli")
        );
        assert_eq!(task.user_id.as_deref(), Some("user-1"));
        assert!(task.attachments.is_none() && task.conversation_id.is_none());
        assert_eq!(*gate.handled.borrow(), [command_of(TaskCommand::Status)]);
    });
}

#[test]
fn keeps_different_channel_conversations_isolated_even_when_chat_ids_match() {
    run(async {
        let world = World::new();
        let router = world.router(Rc::new(Gate::default()), &[], None);
        routed(
            &router,
            &[
                message("cli message"),
                from("web message", ChannelType::Web, "chat-1", "user-1"),
            ],
        )
        .await;
        let created: Vec<(String, String, String)> = world
            .created
            .borrow()
            .iter()
            .map(|t| {
                assert!(t.attachments.is_none() && t.conversation_id.is_none());
                assert_eq!(t.user_id.as_deref(), Some("user-1"));
                (
                    t.chat_id.clone(),
                    t.channel_type.clone(),
                    t.prompt.to_string_lossy(),
                )
            })
            .collect();
        let row =
            |channel: &str, text: &str| ("chat-1".to_owned(), channel.to_owned(), text.to_owned());
        assert_eq!(
            created,
            [row("cli", "cli message"), row("web", "web message")]
        );
    });
}

fn told(world: &World, text: &str) -> bool {
    world
        .said
        .of("text")
        .contains(&("chat-1".to_owned(), text.to_owned()))
}

#[test]
fn acknowledges_consecutive_messages_as_one_request() {
    run(async {
        let world = World::new();
        let router = world.router(Rc::new(Gate::default()), &[], None);
        routed(&router, &[message("ilk mesaj"), message("ikinci mesaj")]).await;
        assert!(told(
            &world,
            "Arka arkaya gelen 2 mesajını tek bir istek olarak birleştiriyorum."
        ));
    });
}

#[test]
fn acknowledges_when_a_new_message_is_queued_behind_an_active_task() {
    run(async {
        let world = World::new();
        world.busy();
        let router = world.router(Rc::new(Gate::default()), &[], None);
        routed(&router, &[message("follow-up")]).await;
        assert!(told(
            &world,
            "I queued your latest message and will pick it up as soon as the current task finishes."
        ));
    });
}

#[test]
fn batches_consecutive_follow_ups_into_one_queued_task_while_a_task_is_active() {
    run(async {
        let world = World::new();
        world.busy();
        let router = world.router(Rc::new(Gate::default()), &[], None);
        routed(
            &router,
            &[message("ilk düzeltme"), message("bir de şu hataya bak")],
        )
        .await;
        assert_eq!(world.prompts().len(), 1);
        assert!(world.prompts()[0].contains("[User message 2]\nbir de şu hataya bak"));
        assert_eq!(world.created.borrow()[0].user_id.as_deref(), Some("user-1"));
        assert!(told(
            &world,
            "Son 2 mesajını birlikte kuyruğa aldım. Mevcut işi bitirir bitirmez bunları sırayla işleyeceğim."
        ));
    });
}

// ---- message-router.preroute.test.ts ----

fn front(takes: bool, recovers: bool) -> (World, Rc<Campaign>, Rc<Gate>, Rc<MessageRouter>) {
    let world = World::new();
    let campaign = Rc::new(Campaign {
        takes,
        ..Campaign::default()
    });
    let gate = Rc::new(Gate {
        recovers,
        ..Gate::default()
    });
    let router = world.router(gate.clone(), &[], None);
    router.set_campaign_manager(campaign.clone());
    (world, campaign, gate, router)
}

fn said_by_u(text: &str, chat: &str) -> IncomingMessage {
    from(text, ChannelType::Cli, chat, "u")
}

#[test]
fn pre_route_consumes_a_campaign_revive_so_it_never_becomes_a_task() {
    run(async {
        let (world, campaign, _, router) = front(true, false);
        let msg = said_by_u("kampanya devam", "cli-local");
        assert!(router.pre_route(msg).await.unwrap());
        assert_eq!(*campaign.asked.borrow(), 1);
        sleep(WINDOW_MS).await;
        assert!(world.prompts().is_empty());
    });
}

#[test]
fn pre_route_routes_slash_commands_through_the_router() {
    run(async {
        let (_world, campaign, gate, router) = front(false, false);
        assert!(router.pre_route(said_by_u("/status", "c")).await.unwrap());
        assert_eq!(gate.handled.borrow().len(), 1);
        assert_eq!(*campaign.asked.borrow(), 0);
    });
}

#[test]
fn pre_route_resumes_a_pending_checkpoint_on_a_recovery_intent() {
    run(async {
        let (world, _, gate, router) = front(false, true);
        assert!(
            router
                .pre_route(said_by_u("tekrar dene", "c"))
                .await
                .unwrap()
        );
        let probe = ("c", "tekrar dene", "u", "cli");
        assert_eq!(
            *gate.probes.borrow(),
            [(
                probe.0.to_owned(),
                probe.1.to_owned(),
                probe.2.to_owned(),
                probe.3.to_owned()
            )]
        );
        sleep(WINDOW_MS).await;
        assert!(world.prompts().is_empty());
    });
}

#[test]
fn pre_route_lets_an_ordinary_message_fall_through() {
    run(async {
        let (world, _, _, router) = front(false, false);
        let msg = said_by_u("add a CSV export to the invoice page", "c");
        assert!(!router.pre_route(msg).await.unwrap());
        sleep(WINDOW_MS).await;
        assert!(world.prompts().is_empty());
    });
}

#[test]
fn pre_route_never_probes_a_message_with_an_attachment() {
    run(async {
        let (_world, _, gate, router) = front(false, true);
        let mut msg = said_by_u("continue", "c");
        msg.attachments = Some(vec![Attachment {
            r#type: sb_contracts::channels::channel_messages_interface::AttachmentType::Image,
            name: "mock.png".to_owned(),
            url: None,
            data: None,
            mime_type: None,
            size: None,
        }]);
        assert!(!router.pre_route(msg).await.unwrap());
        assert!(gate.probes.borrow().is_empty());
    });
}

/// The same through the real router and command handler: nothing may be queued beside the
/// task it was meant to stop.
fn stops(text: &'static str) {
    run(async move {
        let world = World::new();
        let live = world
            .tasks
            .submit(
                "c",
                "cli",
                &js("running work"),
                SubmitOptions {
                    user_id: Some("u".to_owned()),
                    ..SubmitOptions::default()
                },
            )
            .unwrap();
        world.created.borrow_mut().clear();
        let handler = CommandHandler::new(CommandHandlerDeps {
            task_manager: world.tasks.clone(),
            channel: world.said.clone(),
            provider_manager: None,
            dm_policy: None,
            user_profile_store: None,
            soul_loader: None,
            runtime_artifact_manager: None,
            project_scope_fingerprint: None,
            heartbeat_loop: None,
            chat_work: world.chat_work(),
            options: CommandHandlerOptions::default(),
        });
        let router = world.router(handler, &[], None);
        routed(&router, &[said_by_u(text, "c")]).await;
        let stopped = world.tasks.get_status(&live.id).unwrap().unwrap();
        assert_eq!(stopped.status, TaskStatus::Cancelled);
        assert_eq!(stopped.cancel_reason, Some(TaskCancelReason::User));
        assert_eq!(world.executor.aborts.get(), 1);
        assert!(world.prompts().is_empty());
    });
}

#[test]
fn a_stop_request_cancels_it_and_submits_nothing_iptal_et_gorevi() {
    stops("iptal et görevi");
}

#[test]
fn a_stop_request_cancels_it_and_submits_nothing_iptal_et_bunu() {
    stops("iptal et bunu");
}

#[test]
fn a_stop_request_cancels_it_and_submits_nothing_cancel_it_thanks() {
    stops("cancel it thanks");
}

#[test]
fn a_stop_request_cancels_it_and_submits_nothing_cancel_it_thank_you() {
    stops("cancel it, thank you");
}
