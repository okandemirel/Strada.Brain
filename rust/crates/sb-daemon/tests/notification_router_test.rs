//! `daemon/reporting/notification-router.test.ts`.
//!
//! `fallbackChatId` is not ported: the chat of the owner-less send is read instead.
//! `DeployTrigger` is not ported: its two cases make the `enqueue` call it makes.

#![allow(clippy::unwrap_used)]

mod units_dmn2;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use sb_channels::channels::hub::hub_channel::{HubChannel, HubMember, OwnerStoreOption};
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::config::subsystem_config_types::{
    NotificationConfig, QuietHoursConfig, UrgencyLevel,
};
use sb_contracts::daemon::daemon_events::{
    BudgetExceededEvent, DaemonEvent, GoalCompleteEvent, GoalFailedEvent, NotificationRoutedEvent,
    TriggerFailedEvent, TriggerFiredEvent,
};
use sb_contracts::daemon::daemon_types::CircuitState;
use sb_contracts::daemon::reporting::notification_types::{
    NotificationHistoryEntry, NotificationPayload,
};
use sb_daemon::daemon::reporting::notification_router::{
    NotificationRouter, NotificationRouterDeps,
};
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::TempDir;
use sb_rt::{Bus, BusListener, Handled, date_now, sleep};
use units_dmn2::{Calls, Log, Sender, matches, storage, string, test};

use UrgencyLevel::{Critical, High, Low, Medium, Silent};

/// What `beforeEach` makes.
struct World {
    _dir: TempDir,
    storage: Rc<DaemonStorage>,
    bus: Bus<DaemonEvent>,
    sender: Rc<Sender>,
}

impl World {
    fn new() -> World {
        let (dir, storage) = storage();
        World {
            _dir: dir,
            storage,
            bus: sb_contracts::core::event_bus::typed_event_bus::<DaemonEvent>(),
            sender: Rc::default(),
        }
    }

    fn deps(&self) -> NotificationRouterDeps {
        NotificationRouterDeps {
            config: config(),
            quiet_hours_config: quiet(),
            event_bus: self.bus.clone(),
            storage: self.storage.clone(),
            channel_sender: Some(self.sender.clone()),
            channel_name: None,
            chat_id: Some("test-chat".to_owned()),
        }
    }

    /// `createRouter()`.
    fn router(&self) -> NotificationRouter {
        router(self.deps())
    }

    fn router_with(&self, config: NotificationConfig) -> NotificationRouter {
        router(NotificationRouterDeps {
            config,
            ..self.deps()
        })
    }

    fn router_quiet(&self, start_hour: f64, end_hour: f64) -> NotificationRouter {
        router(NotificationRouterDeps {
            quiet_hours_config: quiet_between(start_hour, end_hour),
            ..self.deps()
        })
    }

    fn history(&self, limit: f64) -> Vec<NotificationHistoryEntry> {
        self.storage.get_notification_history(limit, None).unwrap()
    }

    fn history_of(&self, limit: f64, level: UrgencyLevel) -> Vec<NotificationHistoryEntry> {
        self.storage
            .get_notification_history(limit, Some(level))
            .unwrap()
    }

    fn routed(&self) -> Calls<NotificationRoutedEvent> {
        let routed: Calls<NotificationRoutedEvent> = Rc::default();
        let kept = routed.clone();
        let listener: BusListener<DaemonEvent> = Rc::new(move |event: &DaemonEvent| {
            if let DaemonEvent::DaemonNotificationRouted(event) = event {
                kept.borrow_mut().push(event.clone());
            }
            Handled::Done(Ok(()))
        });
        self.bus.on("daemon:notification_routed", &listener);
        routed
    }
}

fn router(deps: NotificationRouterDeps) -> NotificationRouter {
    NotificationRouter::new(deps).unwrap()
}

/// `defaultNotifConfig`.
fn config() -> NotificationConfig {
    let to = |channels: &[&str]| channels.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>();
    NotificationConfig {
        min_level: Low,
        routing: vec![
            (Silent, to(&["dashboard"])),
            (Low, to(&["dashboard"])),
            (Medium, to(&["dashboard"])),
            (High, to(&["chat", "dashboard"])),
            (Critical, to(&["chat", "dashboard"])),
        ],
        grouping_window_ms: 30_000.0,
    }
}

fn min_level(level: UrgencyLevel) -> NotificationConfig {
    NotificationConfig {
        min_level: level,
        ..config()
    }
}

fn window(ms: f64) -> NotificationConfig {
    NotificationConfig {
        grouping_window_ms: ms,
        ..config()
    }
}

/// `defaultQuietConfig`.
fn quiet() -> QuietHoursConfig {
    QuietHoursConfig {
        enabled: false,
        start_hour: 22.0,
        end_hour: 8.0,
        timezone: "UTC".to_owned(),
        buffer_max: 100.0,
    }
}

fn quiet_between(start_hour: f64, end_hour: f64) -> QuietHoursConfig {
    QuietHoursConfig {
        enabled: true,
        start_hour,
        end_hour,
        ..quiet()
    }
}

/// `vi.setSystemTime(noon)`: only the hour of the day matters to the cases that pin it, and
/// the virtual clock only goes forward, so this is the next UTC noon.
fn pin_to_utc_noon() {
    const DAY: f64 = 86_400_000.0;
    let now = date_now();
    let mut noon = (now / DAY).floor() * DAY + DAY / 2.0;
    if noon < now {
        noon += DAY;
    }
    sb_rt::pass_virtual_time((noon - now) as u64);
}

fn note(level: UrgencyLevel, title: &str, message: &str, timestamp: f64) -> NotificationPayload {
    NotificationPayload {
        level,
        title: title.into(),
        message: message.into(),
        action_hint: None,
        source_event: None,
        timestamp,
        chat_id: None,
        channel_type: None,
    }
}

fn from(source: &str, payload: NotificationPayload) -> NotificationPayload {
    NotificationPayload {
        source_event: Some(source.to_owned()),
        ..payload
    }
}

fn owned(chat_id: &str, channel_type: &str, payload: NotificationPayload) -> NotificationPayload {
    NotificationPayload {
        chat_id: Some(chat_id.to_owned()),
        channel_type: Some(channel_type.to_owned()),
        ..payload
    }
}

async fn notify(router: &NotificationRouter, payload: NotificationPayload) {
    router.notify(payload).await.unwrap();
}

/// What `notify` answered: `deliveredTo` and `missed`.
async fn outcome(
    router: &NotificationRouter,
    payload: NotificationPayload,
) -> (Vec<String>, Option<String>) {
    let outcome = router.notify(payload).await.unwrap();
    (
        outcome.delivered_to,
        outcome.missed.map(|m| m.to_string_lossy()),
    )
}

fn title(entry: &NotificationHistoryEntry) -> String {
    entry.title.to_string_lossy()
}

/// `vi.waitFor`: asks every 50 ms for up to a second.
async fn wait_for(holds: impl Fn() -> bool) {
    for _ in 0..20 {
        if holds() {
            return;
        }
        sleep(50.0).await;
    }
    assert!(holds(), "what was waited for did not happen");
}

fn trigger_fired(name: &str, task: &str) -> DaemonEvent {
    DaemonEvent::DaemonTriggerFired(TriggerFiredEvent {
        trigger_name: name.to_owned(),
        task_id: Some(task.to_owned()),
        timestamp: date_now(),
    })
}

fn trigger_failed(name: &str, error: &str) -> DaemonEvent {
    DaemonEvent::DaemonTriggerFailed(TriggerFailedEvent {
        trigger_name: name.to_owned(),
        error: error.into(),
        circuit_state: CircuitState::parse("OPEN").unwrap(),
        timestamp: date_now(),
    })
}

/// Emits one event to a started router and returns the history 50 ms later.
async fn routed_history(world: &World, event: DaemonEvent) -> Vec<NotificationHistoryEntry> {
    let router = world.router();
    router.start();
    world.bus.emit(&event);
    sleep(50.0).await;
    let history = world.history(10.0);
    router.stop();
    history
}

#[test]
fn with_urgency_low_routes_to_configured_channels() {
    test(|_log| async {
        let world = World::new();
        let router = world.router();
        notify(
            &router,
            note(Low, "Task complete", "Goal finished", date_now()),
        )
        .await;

        let history = world.history(10.0);
        assert_eq!(history.len(), 1);
        assert_eq!(title(&history[0]), "Task complete");
        assert!(history[0].delivered_to.iter().any(|c| c == "dashboard"));
    });
}

#[test]
fn keeps_medium_urgency_out_of_chat_by_default() {
    test(|_log| async {
        let world = World::new();
        let router = world.router();
        notify(&router, note(Medium, "Budget warning", "80%", date_now())).await;

        assert!(world.sender.sent().is_empty());
        assert_eq!(world.history(10.0)[0].delivered_to, ["dashboard"]);
    });
}

#[test]
fn with_urgency_below_min_level_is_suppressed_not_delivered() {
    test(|_log| async {
        let world = World::new();
        let router = world.router_with(min_level(Medium));
        notify(
            &router,
            note(Low, "Suppressed", "Should not appear", date_now()),
        )
        .await;

        assert!(world.history(10.0).is_empty());
    });
}

#[test]
fn with_silent_urgency_logs_to_history_but_never_delivers_to_channels() {
    test(|_log| async {
        let world = World::new();
        let router = world.router_with(min_level(Silent));
        notify(
            &router,
            note(Silent, "Heartbeat tick", "Daemon ticked", date_now()),
        )
        .await;

        let history = world.history(10.0);
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].delivered_to, ["dashboard"]);
        assert!(world.sender.sent().is_empty());
    });
}

#[test]
fn auto_routes_daemon_trigger_fired_as_low() {
    test(|_log| async {
        let world = World::new();
        let history = routed_history(&world, trigger_fired("daily-check", "task-1")).await;
        assert!(!history.is_empty());
        assert_eq!(history[0].urgency, Low);
        assert!(title(&history[0]).contains("daily-check"));
    });
}

#[test]
fn auto_routes_daemon_budget_exceeded_as_high() {
    test(|_log| async {
        let world = World::new();
        let event = DaemonEvent::DaemonBudgetExceeded(BudgetExceededEvent {
            source: None,
            used_usd: 5.5,
            limit_usd: 5.0,
            timestamp: date_now(),
        });
        let history = routed_history(&world, event).await;
        assert!(!history.is_empty());
        assert_eq!(history[0].urgency, High);
    });
}

#[test]
fn auto_routes_daemon_trigger_failed_as_medium() {
    test(|_log| async {
        let world = World::new();
        let history = routed_history(&world, trigger_failed("morning-scan", "timeout")).await;
        assert!(!history.is_empty());
        assert_eq!(history[0].urgency, Medium);
    });
}

#[test]
fn stop_unsubscribes_daemon_event_listeners() {
    test(|_log| async {
        let world = World::new();
        let router = world.router();
        router.start();
        router.stop();

        world.bus.emit(&trigger_fired("after-stop", "task-2"));
        sleep(50.0).await;

        assert!(world.history(10.0).is_empty());
    });
}

#[test]
fn collapses_5_same_type_events_within_grouping_window_ms_into_single_notification_with_count() {
    test(|_log| async {
        let world = World::new();
        let router = world.router_with(window(30_000.0));
        let now = date_now();
        for i in 0..5 {
            let payload = note(
                Low,
                "Trigger fired",
                "Daily check",
                now + f64::from(i) * 100.0,
            );
            notify(&router, from("daemon:trigger_fired", payload)).await;
        }

        // The first goes through, then the rest are collapsed.
        assert!(world.history(10.0).len() < 5);
    });
}

#[test]
fn limits_low_urgency_to_1_per_minute() {
    test(|_log| async {
        let world = World::new();
        let router = world.router();
        let now = date_now();
        // Distinct titles, to avoid grouping.
        for i in 0..3 {
            let (t, m) = (format!("Task {i}"), format!("Message {i}"));
            notify(&router, note(Low, &t, &m, now + f64::from(i))).await;
        }

        assert_eq!(world.history(10.0).len(), 1);
    });
}

#[test]
fn critical_urgency_is_unlimited() {
    test(|_log| async {
        let world = World::new();
        let router = world.router();
        let now = date_now();
        for i in 0..5 {
            let (t, m) = (format!("Critical {i}"), format!("Emergency {i}"));
            notify(&router, note(Critical, &t, &m, now + f64::from(i))).await;
        }

        assert_eq!(world.history_of(10.0, Critical).len(), 5);
    });
}

#[test]
fn during_quiet_hours_non_critical_notifications_buffered_instead_of_delivered() {
    test(|_log| async {
        pin_to_utc_noon();
        let world = World::new();
        let router = world.router_quiet(0.0, 23.0);

        notify(&router, note(Medium, "Budget warning", "80%", date_now())).await;

        assert!(
            !world
                .storage
                .get_buffered_notifications()
                .unwrap()
                .is_empty()
        );
    });
}

#[test]
fn critical_urgency_bypasses_quiet_hours_and_delivers_immediately() {
    test(|_log| async {
        let world = World::new();
        let router = world.router_quiet(0.0, 23.0);

        notify(
            &router,
            note(
                Critical,
                "Security breach",
                "Unauthorized access",
                date_now(),
            ),
        )
        .await;

        assert_eq!(world.history_of(10.0, Critical).len(), 1);
    });
}

#[test]
fn delegates_to_storage_get_notification_history() {
    test(|_log| async {
        let world = World::new();
        let router = world.router();
        notify(&router, note(Medium, "Test", "msg", date_now())).await;

        let history = router.get_history(10.0, None).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(title(&history[0]), "Test");
    });
}

#[test]
fn filters_by_urgency_level_when_provided() {
    test(|_log| async {
        let world = World::new();
        let router = world.router();
        let now = date_now();
        notify(&router, note(Medium, "Medium 1", "msg", now)).await;
        notify(&router, note(High, "High 1", "msg", now + 1.0)).await;

        let high_only = router.get_history(10.0, Some(High)).unwrap();
        assert!(high_only.iter().all(|h| h.urgency == High));
    });
}

#[test]
fn sends_markdown_to_chat_channel_for_high_urgency() {
    test(|_log| async {
        let world = World::new();
        let router = world.router();
        let payload = NotificationPayload {
            action_hint: Some("Run: strada daemon budget reset".into()),
            ..note(
                High,
                "Budget exceeded",
                "Budget exhausted: $15.00 / $10.00",
                date_now(),
            )
        };
        notify(&router, payload).await;

        assert_eq!(world.sender.with_options.get(), 0);
        assert!(
            world
                .sender
                .sent()
                .iter()
                .any(|(chat, md)| chat == "test-chat" && md.contains("Budget exceeded"))
        );
    });
}

#[test]
fn formats_notification_with_action_hint() {
    test(|_log| async {
        let world = World::new();
        let router = world.router();
        let payload = NotificationPayload {
            action_hint: Some("Do something".into()),
            ..note(High, "Alert", "Something happened", date_now())
        };
        notify(&router, payload).await;

        let markdown = world.sender.sent()[0].1.clone();
        assert!(markdown.contains("[HIGH]"));
        assert!(markdown.contains("Alert"));
        assert!(markdown.contains("> Do something"));
    });
}

#[test]
fn works_when_no_channel_sender_is_provided() {
    test(|_log| async {
        let world = World::new();
        let router = router(NotificationRouterDeps {
            channel_sender: None,
            chat_id: None,
            ..world.deps()
        });

        notify(
            &router,
            note(High, "No sender", "Should not crash", date_now()),
        )
        .await;

        assert_eq!(world.history(10.0).len(), 1);
    });
}

#[test]
fn emits_daemon_notification_routed_after_delivery() {
    test(|_log| async {
        let world = World::new();
        let routed = world.routed();

        let router = world.router();
        notify(
            &router,
            note(Medium, "Test event", "Check emission", date_now()),
        )
        .await;

        let routed = routed.borrow();
        assert_eq!(routed.len(), 1);
        assert_eq!(routed[0].urgency, "medium");
        assert_eq!(routed[0].title.to_string_lossy(), "Test event");
        assert!(!routed[0].buffered);
    });
}

#[test]
fn emits_buffered_true_when_notification_is_buffered_during_quiet_hours() {
    test(|_log| async {
        pin_to_utc_noon();
        let world = World::new();
        let routed = world.routed();
        let router = world.router_quiet(0.0, 23.0);

        notify(
            &router,
            note(Medium, "Quiet notification", "buffered", date_now()),
        )
        .await;

        let routed = routed.borrow();
        assert_eq!(routed.len(), 1);
        assert!(routed[0].buffered);
    });
}

#[test]
fn groups_rapid_fire_same_source_events_within_the_window() {
    test(|_log| async {
        let world = World::new();
        let router = world.router_with(window(5_000.0));
        let now = date_now();
        for (message, at) in [("First", 0.0), ("Second", 100.0), ("Third", 200.0)] {
            let payload = note(Medium, "Trigger fired", message, now + at);
            notify(&router, from("daemon:trigger_fired", payload)).await;
        }

        let entries = world
            .history(10.0)
            .iter()
            .filter(|h| title(h).contains("Trigger fired"))
            .count();
        assert_eq!(entries, 1);
    });
}

#[test]
fn allows_up_to_5_medium_notifications_per_minute() {
    test(|_log| async {
        let world = World::new();
        let router = world.router();
        let now = date_now();
        for i in 0..7 {
            let (t, m) = (format!("Medium {i}"), format!("Msg {i}"));
            notify(&router, note(Medium, &t, &m, now + f64::from(i))).await;
        }

        assert!(world.history_of(20.0, Medium).len() <= 5);
    });
}

#[test]
fn auto_routes_goal_failed_as_high_urgency() {
    test(|_log| async {
        let world = World::new();
        let event = DaemonEvent::GoalFailed(GoalFailedEvent {
            root_id: "goal-1".to_owned(),
            error: "timeout".into(),
            failure_count: 3.0,
            timestamp: date_now(),
            chat_id: None,
            channel_type: None,
        });
        let history = routed_history(&world, event).await;
        assert!(!history.is_empty());
        assert_eq!(history[0].urgency, High);
    });
}

fn goal_complete(description: &str, duration_ms: f64, owner: Option<(&str, &str)>) -> DaemonEvent {
    DaemonEvent::GoalComplete(GoalCompleteEvent {
        root_id: "goal-2".to_owned(),
        task_description: description.into(),
        duration_ms,
        success_count: 1.0,
        failure_count: 0.0,
        timestamp: date_now(),
        chat_id: owner.map(|(chat, _)| chat.to_owned()),
        channel_type: owner.map(|(_, channel)| channel.to_owned()),
    })
}

#[test]
fn auto_routes_goal_complete_as_low_urgency() {
    test(|_log| async {
        let world = World::new();
        let history = routed_history(&world, goal_complete("Fix bug", 5_000.0, None)).await;
        assert!(!history.is_empty());
        assert_eq!(history[0].urgency, Low);
    });
}

/// A member channel of the hub.
struct Member {
    name: &'static str,
    handler: RefCell<Option<MessageHandler>>,
    sent: RefCell<Vec<(String, String)>>,
}

impl Member {
    fn new(name: &'static str) -> Rc<Member> {
        Rc::new(Member {
            name,
            handler: RefCell::default(),
            sent: RefCell::default(),
        })
    }

    fn sent(&self) -> Vec<(String, String)> {
        self.sent.borrow().clone()
    }

    fn record(&self, chat_id: &str, text: &JsString) {
        self.sent
            .borrow_mut()
            .push((chat_id.to_owned(), text.to_string_lossy()));
    }

    async fn inbound(&self, chat_id: &str) {
        let message = IncomingMessage {
            channel_type: ChannelType::from(self.name),
            chat_id: chat_id.to_owned(),
            conversation_id: None,
            monitor_scope: None,
            user_id: "u".to_owned(),
            text: "hi".into(),
            attachments: None,
            reply_to: None,
            reply_token: None,
            timestamp: date_now(),
        };
        let handler = self.handler.borrow().clone().unwrap();
        handler(message).await.unwrap();
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for Member {
    fn name(&self) -> String {
        self.name.to_owned()
    }
    async fn connect(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn disconnect(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn is_healthy(&self) -> bool {
        true
    }
}

impl IChannelReceiver for Member {
    fn on_message(&self, handler: MessageHandler) {
        self.handler.replace(Some(handler));
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Member {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.record(chat_id, text);
        Ok(())
    }
    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.record(chat_id, markdown);
        Ok(())
    }
}

impl Channel for Member {}
impl IChannelAdapter for Member {}
impl HubMember for Member {}

#[test]
fn delivers_chat_a_s_goal_notification_to_a_s_channel_after_chat_b_spoke_last_and_never_falls_back_to_the_last_inbound()
 {
    test(|_log| async {
        let world = World::new();
        let (slack, tg) = (Member::new("slack"), Member::new("telegram"));
        let hub = HubChannel::new(vec![slack.clone(), tg.clone()], OwnerStoreOption::None).unwrap();
        let mut config = config();
        config.routing[1].1 = vec!["chat".to_owned(), "dashboard".to_owned()];
        let router = router(NotificationRouterDeps {
            config,
            channel_sender: Some(Rc::new(hub.clone())),
            channel_name: Some(hub.name()),
            chat_id: None,
            ..world.deps()
        });
        // Bootstrap wiring: every inbound message offers its chat id.
        let bound = router.clone();
        hub.on_message(Rc::new(move |msg: IncomingMessage| {
            bound.set_chat_id(&msg.chat_id);
            Box::pin(async { Ok(()) })
        }));
        slack.inbound("C1:1700000000.000001").await; // chat A
        tg.inbound("777").await; // chat B spoke last

        router.start();
        world.bus.emit(&goal_complete(
            "ship it",
            1_000.0,
            Some(("C1:1700000000.000001", "slack")),
        ));
        sleep(0.0).await;
        assert_eq!(slack.sent().len(), 1);
        assert_eq!(slack.sent()[0].0, "C1:1700000000.000001");
        assert!(slack.sent()[0].1.contains("ship it"));
        assert!(tg.sent().is_empty());

        // A chat the hub never saw since boot: the owner row alone routes it.
        let payload = note(High, "Goal failed: x", "m", date_now() + 1.0);
        notify(&router, owned("C9:1700000000.000009", "slack", payload)).await;
        assert_eq!(slack.sent().len(), 2);
        assert_eq!(slack.sent()[1].0, "C9:1700000000.000009");
        assert!(tg.sent().is_empty());

        // Owner-less (daemon-wide) notification: the first-bound chat, not B.
        notify(
            &router,
            note(Critical, "Budget exceeded", "m", date_now() + 2.0),
        )
        .await;
        assert_eq!(slack.sent().len(), 3);
        assert_eq!(slack.sent()[2].0, "C1:1700000000.000001");
        assert!(tg.sent().is_empty());
        router.stop();
    });
}

#[test]
fn keeps_a_configured_admin_chat_as_the_fallback_over_any_inbound() {
    test(|_log| async {
        let world = World::new();
        let router = world.router(); // chat "test-chat"
        router.set_chat_id("someone-else");
        notify(&router, note(High, "t", "m", date_now())).await;
        assert_eq!(world.sender.with_options.get(), 0);
        assert!(
            world
                .sender
                .sent()
                .iter()
                .any(|(chat, _)| chat == "test-chat")
        );
    });
}

#[test]
fn is_not_delivered_elsewhere_when_the_owning_channel_is_not_configured_6() {
    test(|_log| async {
        let world = World::new();
        world.sender.bind.set(Some(Some(false)));
        let router = world.router();
        let payload = note(High, "Slack-owned goal finished", "done", date_now());
        notify(&router, owned("C123:1700.1", "slack", payload)).await;
        assert!(
            world
                .sender
                .bound
                .borrow()
                .contains(&("C123:1700.1".to_owned(), "slack".to_owned()))
        );
        assert!(world.sender.sent().is_empty());
    });
}

#[test]
fn groups_per_owner_so_each_chat_hears_about_its_own_work_8() {
    test(|_log| async {
        let world = World::new();
        world.sender.bind.set(Some(Some(true)));
        let router = world.router_with(window(60_000.0));
        let at = date_now();
        let payload = |chat: &str, at: f64| {
            let finished = note(High, &format!("Goal finished in {chat}"), "done", at);
            owned(chat, "web", from("goal:complete", finished))
        };
        for chat in ["chat-a", "chat-b", "chat-c"] {
            notify(&router, payload(chat, at)).await;
        }
        let targets: BTreeSet<String> = world.sender.sent().into_iter().map(|s| s.0).collect();
        assert_eq!(
            targets,
            BTreeSet::from(["chat-a", "chat-b", "chat-c"].map(str::to_owned))
        );
        // A repeat within one owner's window still groups rather than repeating.
        world.sender.sent.borrow_mut().clear();
        notify(&router, payload("chat-a", at + 1_000.0)).await;
        assert!(world.sender.sent().is_empty());
    });
}

#[test]
fn drains_quiet_hours_buffers_to_their_own_chats_9() {
    test(|_log| async {
        let world = World::new();
        world.sender.bind.set(Some(Some(true)));
        // Quiet hours for the whole day: nothing below critical is delivered now.
        let router = world.router_quiet(0.0, 24.0);
        let at = date_now();
        let a = note(High, "A's private goal", "a", at);
        notify(&router, owned("chat-a", "web", a)).await;
        let b = note(High, "B's private goal", "b", at + 1.0);
        notify(&router, owned("chat-b", "web", b)).await;
        assert!(world.sender.sent().is_empty());

        router
            .drain_buffered_notifications(Some(at + 2.0))
            .await
            .unwrap();
        let by_chat: BTreeMap<String, String> = world.sender.sent().into_iter().collect();
        assert_eq!(by_chat.keys().collect::<Vec<_>>(), ["chat-a", "chat-b"]);
        assert!(by_chat["chat-a"].contains("A's private goal"));
        assert!(!by_chat["chat-a"].contains("B's private goal"));
        assert!(by_chat["chat-b"].contains("B's private goal"));
        assert!(!by_chat["chat-b"].contains("A's private goal"));
    });
}

/// A single-channel runtime: a raw adapter, no hub, so no `bindOwner`.
fn single_channel(world: &World, name: Option<&str>, is_quiet: bool) -> NotificationRouter {
    router(NotificationRouterDeps {
        quiet_hours_config: if is_quiet {
            quiet_between(0.0, 24.0)
        } else {
            quiet()
        },
        channel_name: name.map(str::to_owned),
        chat_id: Some("cli-local".to_owned()),
        ..world.deps()
    })
}

/// The `reason` of every warning.
fn reasons(log: &Log) -> Vec<String> {
    log.at("warn")
        .iter()
        .filter_map(|line| string(line, "reason"))
        .collect()
}

fn names_both_channels(log: &Log) -> bool {
    matches(
        &reasons(log).join(" | "),
        r#""cli".*"slack"|"slack".*"cli""#,
        "",
    )
}

#[test]
fn refuses_a_slack_owned_notification_when_the_only_configured_channel_is_the_cli_naming_the_reason()
 {
    test(|log| async move {
        let world = World::new();
        let router = single_channel(&world, Some("cli"), false);

        let payload = note(High, "Slack-owned goal finished", "done", date_now());
        notify(&router, owned("C123:1700.1", "slack", payload)).await;

        assert!(world.sender.sent().is_empty());
        assert!(names_both_channels(&log));
        assert_eq!(world.history(10.0)[0].delivered_to, ["dashboard"]);
    });
}

/// `toHaveBeenCalledWith("cli-local", stringContaining("CLI-owned goal finished"))`.
fn reached_the_cli(world: &World) -> bool {
    assert_eq!(world.sender.with_options.get(), 0);
    world
        .sender
        .sent()
        .iter()
        .any(|(chat, md)| chat == "cli-local" && md.contains("CLI-owned goal finished"))
}

#[test]
fn still_delivers_when_the_single_configured_channel_is_the_owner() {
    test(|log| async move {
        let world = World::new();
        let router = single_channel(&world, Some("cli"), false);

        let payload = note(High, "CLI-owned goal finished", "done", date_now());
        notify(&router, owned("cli-local", "cli", payload)).await;

        assert!(reached_the_cli(&world));
        assert!(reasons(&log).is_empty());
    });
}

#[test]
fn refuses_when_the_channel_answers_nothing_about_ownership_instead_of_reading_that_as_a_match() {
    test(|log| async move {
        let world = World::new();
        world.sender.bind.set(Some(None));
        let router = single_channel(&world, Some("hub-like"), false);

        let payload = note(High, "Slack-owned goal finished", "done", date_now());
        notify(&router, owned("C123:1700.2", "slack", payload)).await;

        assert!(world.sender.sent().is_empty());
        assert!(matches(&reasons(&log).join(" | "), "did not answer", "i"));
    });
}

#[test]
fn refuses_when_the_configured_channel_cannot_be_identified_at_all() {
    test(|log| async move {
        let world = World::new();
        let router = single_channel(&world, None, false);

        let payload = note(High, "Slack-owned goal finished", "done", date_now());
        notify(&router, owned("C123:1700.3", "slack", payload)).await;

        assert!(world.sender.sent().is_empty());
        assert!(matches(
            &reasons(&log).join(" | "),
            "cannot say which channel",
            "i"
        ));
    });
}

#[test]
fn refuses_the_same_delivery_on_the_quiet_hours_drain_as_on_the_immediate_path() {
    test(|log| async move {
        let world = World::new();
        let router = single_channel(&world, Some("cli"), true);
        let at = date_now();

        let payload = note(High, "Slack-owned goal finished", "done", at);
        notify(&router, owned("C123:1700.4", "slack", payload)).await;
        assert!(world.sender.sent().is_empty()); // buffered, not delivered

        router
            .drain_buffered_notifications(Some(at + 1.0))
            .await
            .unwrap();
        assert!(world.sender.sent().is_empty());
        assert!(names_both_channels(&log));
    });
}

#[test]
fn drains_a_buffered_notification_the_single_channel_does_own() {
    test(|log| async move {
        let world = World::new();
        let router = single_channel(&world, Some("cli"), true);
        let at = date_now();

        let payload = note(High, "CLI-owned goal finished", "done", at);
        notify(&router, owned("cli-local", "cli", payload)).await;
        assert!(world.sender.sent().is_empty());

        router
            .drain_buffered_notifications(Some(at + 1.0))
            .await
            .unwrap();
        assert!(reached_the_cli(&world));
        assert!(reasons(&log).is_empty());
    });
}

/// `Date.parse("2026-06-21T12:00:00Z")`.
const AT: f64 = 1_782_043_200_000.0;

fn manual(level: UrgencyLevel, title: &str) -> NotificationPayload {
    note(level, title, "m", AT)
}

fn answered(delivered_to: &[&str], missed: Option<&str>) -> (Vec<String>, Option<String>) {
    (
        delivered_to.iter().map(|c| (*c).to_owned()).collect(),
        missed.map(str::to_owned),
    )
}

#[test]
fn names_every_channel_it_reached() {
    test(|_log| async {
        let world = World::new();
        assert_eq!(
            outcome(&world.router(), manual(High, "Manual test")).await,
            answered(&["chat", "dashboard"], None)
        );
        assert_eq!(
            outcome(
                &world.router_with(min_level(Silent)),
                manual(Silent, "Manual test")
            )
            .await,
            answered(&["dashboard"], None)
        );
    });
}

#[test]
fn says_why_when_it_delivered_nothing_now() {
    test(|_log| async {
        let world = World::new();
        assert_eq!(
            outcome(
                &world.router_with(min_level(High)),
                manual(Low, "Manual test")
            )
            .await,
            answered(&[], Some("below the minimum notification level (high)"))
        );

        let grouping = world.router();
        notify(&grouping, manual(Medium, "Manual test")).await;
        let repeat = NotificationPayload {
            timestamp: AT + 2_000.0,
            ..manual(Medium, "Manual test")
        };
        assert_eq!(
            outcome(&grouping, repeat).await,
            answered(
                &[],
                Some(
                    "grouped with the same notification from 2s ago; one summary goes out when its 30s window ends"
                )
            )
        );

        let limited = world.router();
        notify(&limited, manual(Low, "first")).await;
        assert_eq!(
            outcome(&limited, manual(Low, "second")).await,
            answered(
                &[],
                Some("over the limit of 1 low notification(s) per minute; dropped")
            )
        );

        pin_to_utc_noon();
        assert_eq!(
            outcome(&world.router_quiet(0.0, 23.0), manual(High, "Manual test")).await,
            answered(
                &[],
                Some("buffered for quiet hours; it goes out when they end")
            )
        );
    });
}

#[test]
fn names_the_routed_chat_it_missed_not_bound_yet_or_a_send_that_failed() {
    test(|_log| async {
        let world = World::new();
        let unbound = router(NotificationRouterDeps {
            chat_id: None,
            ..world.deps()
        });
        assert_eq!(
            outcome(&unbound, manual(High, "Manual test")).await,
            answered(
                &["dashboard"],
                Some(
                    "chat: no chat is bound yet (the first chat that messages Strada after it starts)"
                )
            )
        );

        *world.sender.rejects_once.borrow_mut() = Some("Slack 429");
        assert_eq!(
            outcome(&world.router(), manual(Critical, "Manual test")).await,
            answered(&["dashboard"], Some("chat: the send failed: Slack 429"))
        );
    });
}

fn queue(world: &World) -> ApprovalQueue {
    ApprovalQueue::new(
        world.storage.clone(),
        30.0,
        Some(Rc::new(world.bus.clone())),
    )
}

/// What `DeployTrigger.onFired` enqueues, its readiness never checked.
fn propose_deployment(world: &World, urgency: UrgencyLevel) {
    let mut params = Object::new();
    params.insert("proposalId", "proposal-1");
    for check in ["testPassed", "gitClean", "branchMatch"] {
        params.insert(check, Value::Bool(false));
    }
    params.insert("readinessTimestamp", 0.0);
    queue(world)
        .enqueue(
            "deployment",
            &params,
            Some("deploy-readiness"),
            Some(urgency),
        )
        .unwrap();
}

#[test]
fn announces_a_deployment_proposal_at_deploy_notification_urgency_so_its_default_high_reaches_chat()
{
    test(|_log| async {
        let world = World::new();
        let router = world.router();
        router.start();

        propose_deployment(&world, High);

        wait_for(|| world.sender.sent().len() == 1).await;
        assert!(
            world.sender.sent()[0]
                .1
                .contains("**[HIGH]** Approval needed: deployment")
        );
        let history = world.history(10.0);
        assert_eq!(history[0].urgency, High);
        assert_eq!(history[0].delivered_to, ["chat", "dashboard"]);
        router.stop();
    });
}

#[test]
fn lets_a_deployment_proposal_set_to_critical_through_quiet_hours() {
    test(|_log| async {
        pin_to_utc_noon();
        let world = World::new();
        let router = world.router_quiet(0.0, 23.0);
        router.start();

        propose_deployment(&world, Critical);

        wait_for(|| world.sender.sent().len() == 1).await;
        assert!(
            world
                .storage
                .get_buffered_notifications()
                .unwrap()
                .is_empty()
        );
        router.stop();
    });
}

#[test]
fn keeps_an_approval_whose_producer_names_no_urgency_at_medium() {
    test(|_log| async {
        let world = World::new();
        let router = world.router();
        router.start();

        let mut params = Object::new();
        params.insert("path", "a.txt");
        queue(&world)
            .enqueue("file_write", &params, None, None)
            .unwrap();

        wait_for(|| world.history(10.0).len() == 1).await;
        let history = world.history(10.0);
        assert_eq!(history[0].urgency, Medium);
        assert_eq!(history[0].delivered_to, ["dashboard"]);
        router.stop();
    });
}
