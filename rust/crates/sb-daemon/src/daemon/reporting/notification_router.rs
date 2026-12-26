//! `daemon/reporting/notification-router.ts`: daemon events to channels by urgency, with
//! grouping, rate limits, quiet hours and a history.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::channels::channel_core_interface::IChannelSender;
use sb_contracts::config::subsystem_config_types::{
    NotificationConfig, QuietHoursConfig, UrgencyLevel,
};
use sb_contracts::daemon::daemon_events::{DaemonEvent, NotificationRoutedEvent};
use sb_contracts::daemon::reporting::notification_types::{
    BufferedNotification, NotificationHistoryEntry, NotificationOutcome, NotificationPayload,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::number::{number_to_string, to_fixed};
use sb_js::{JsString, js_concat, js_join};
use sb_log::{Meta, get_logger_safe};
use sb_records::daemon::daemon_storage::{DaemonStorage, NotificationInsert};
use sb_rt::{
    Bus, BusListener, Handled, Thrown, TimerHandle, date_now, detach, set_interval, start,
    yield_now,
};

use super::digest_formatter::math_round;
use super::quiet_hours::{QuietHoursManager, urgency_order};
use crate::daemon::error::DaemonError;

/// `RATE_LIMITS`: notifications a minute for each level.
fn rate_limit(level: UrgencyLevel) -> f64 {
    match level {
        // Silent is never delivered to channels.
        UrgencyLevel::Silent => 0.0,
        UrgencyLevel::Low => 1.0,
        UrgencyLevel::Medium => 5.0,
        UrgencyLevel::High => 10.0,
        UrgencyLevel::Critical => f64::INFINITY,
    }
}

/// How often the timer flushes stale groups and looks for the end of the quiet hours.
const MAINTENANCE_INTERVAL_MS: f64 = 30_000.0;

pub struct NotificationRouterDeps {
    pub config: NotificationConfig,
    pub quiet_hours_config: QuietHoursConfig,
    pub event_bus: Bus<DaemonEvent>,
    pub storage: Rc<DaemonStorage>,
    pub channel_sender: Option<Rc<dyn IChannelSender>>,
    /// The sender's own `name`, where it has one: what proves ownership on a runtime with one
    /// channel.
    pub channel_name: Option<String>,
    pub chat_id: Option<String>,
}

#[derive(Clone)]
struct GroupEntry {
    /// Where the key stands in the map's order.
    seq: u64,
    key: JsString,
    count: u64,
    last_payload: NotificationPayload,
    window_start: f64,
}

/// A `Map` that is added to and deleted from while it is walked.
#[derive(Default)]
struct Groups {
    entries: Vec<GroupEntry>,
    next_seq: u64,
}

impl Groups {
    fn set(&mut self, key: JsString, payload: NotificationPayload, window_start: f64) {
        match self.entries.iter_mut().find(|entry| entry.key == key) {
            Some(entry) => {
                entry.count = 1;
                entry.last_payload = payload;
                entry.window_start = window_start;
            }
            None => {
                self.next_seq += 1;
                self.entries.push(GroupEntry {
                    seq: self.next_seq,
                    key,
                    count: 1,
                    last_payload: payload,
                    window_start,
                });
            }
        }
    }
}

struct Inner {
    config: NotificationConfig,
    event_bus: Bus<DaemonEvent>,
    storage: Rc<DaemonStorage>,
    channel_sender: Option<Rc<dyn IChannelSender>>,
    channel_name: Option<String>,
    /// The chat of notifications that carry no owner: the configured one, else the first bound.
    chat_id: RefCell<Option<String>>,
    quiet_hours: QuietHoursManager,
    groups: RefCell<Groups>,
    /// Delivery times of the last minute, for each level.
    rate_limits: RefCell<Vec<(UrgencyLevel, Vec<f64>)>>,
    listeners: RefCell<Vec<(&'static str, BusListener<DaemonEvent>)>>,
    timer: RefCell<Option<TimerHandle>>,
    was_quiet: Cell<bool>,
}

#[derive(Clone)]
pub struct NotificationRouter(Rc<Inner>);

fn text(s: impl AsRef<str>) -> JsString {
    JsString::from(s.as_ref())
}

fn concat(parts: &[&JsString]) -> JsString {
    js_concat(parts)
}

/// A string that is there and not empty, as a condition reads it.
fn truthy(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|value| !value.is_empty())
}

fn upper(level: UrgencyLevel) -> String {
    level.as_str().to_ascii_uppercase()
}

/// `Math.round(ms / 1000)` as text.
fn seconds(ms: f64) -> String {
    number_to_string(math_round(ms / 1000.0))
}

/// `value.toFixed(2)`.
fn money(value: f64) -> String {
    to_fixed(value, 2).unwrap_or_default()
}

fn owner_key(channel_type: Option<&str>, chat_id: Option<&str>) -> String {
    format!(
        "{}\u{0}{}",
        channel_type.unwrap_or(""),
        chat_id.unwrap_or("")
    )
}

impl NotificationRouter {
    /// Fails as the first look at the quiet hours does: an unknown zone.
    pub fn new(deps: NotificationRouterDeps) -> Result<Self, DaemonError> {
        let quiet_hours = QuietHoursManager::new(deps.quiet_hours_config, deps.storage.clone());
        let was_quiet = quiet_hours.is_quiet_hours(None)?;
        Ok(NotificationRouter(Rc::new(Inner {
            config: deps.config,
            event_bus: deps.event_bus,
            storage: deps.storage,
            channel_sender: deps.channel_sender,
            channel_name: deps.channel_name,
            chat_id: RefCell::new(deps.chat_id),
            quiet_hours,
            groups: RefCell::default(),
            rate_limits: RefCell::default(),
            listeners: RefCell::default(),
            timer: RefCell::default(),
            was_quiet: Cell::new(was_quiet),
        })))
    }

    /// Binds the chat of owner-less notifications: the first binding stays, a configured chat
    /// is never replaced.
    pub fn set_chat_id(&self, id: &str) {
        let mut chat_id = self.0.chat_id.borrow_mut();
        if chat_id.is_none() {
            *chat_id = Some(id.to_owned());
        }
    }

    /// Where a notification goes now and what it missed.
    pub async fn notify(
        &self,
        payload: NotificationPayload,
    ) -> Result<NotificationOutcome, DaemonError> {
        let config = &self.0.config;
        if urgency_order(payload.level) < urgency_order(config.min_level) {
            return Ok(NotificationOutcome {
                delivered_to: Vec::new(),
                missed: Some(text(format!(
                    "below the minimum notification level ({})",
                    config.min_level.as_str()
                ))),
            });
        }

        // An expired group goes out as its summary first, so that the event that ended the
        // window is delivered on its own.
        let flush = {
            let this = self.clone();
            let now = payload.timestamp;
            async move {
                this.flush_expired_groups(Some(now))
                    .await
                    .map_err(AppError::from)
            }
        };
        start(flush).await?;

        // The owner is part of the key.
        let owner = owner_key(payload.channel_type.as_deref(), payload.chat_id.as_deref());
        let event = payload
            .source_event
            .as_deref()
            .filter(|event| !event.is_empty())
            .map_or_else(|| payload.title.clone(), text);
        let key = concat(&[&text(format!("{owner}\u{0}")), &event]);
        let now = payload.timestamp;
        {
            let mut groups = self.0.groups.borrow_mut();
            let existing = groups
                .entries
                .iter_mut()
                .find(|entry| entry.key == key)
                .filter(|entry| now - entry.window_start < config.grouping_window_ms);
            if let Some(entry) = existing {
                entry.count += 1;
                let age = now - entry.window_start;
                entry.last_payload = payload;
                return Ok(NotificationOutcome {
                    delivered_to: Vec::new(),
                    missed: Some(text(format!(
                        "grouped with the same notification from {}s ago; one summary goes out when its {}s window ends",
                        seconds(age),
                        seconds(config.grouping_window_ms)
                    ))),
                });
            }
            groups.set(key, payload.clone(), now);
        }
        // `return this.deliver(payload)`: the returned promise is adopted, a step later than an
        // awaited one.
        let delivery = start(self.deliver_task(payload));
        if delivery.is_settled() {
            yield_now().await;
        }
        Ok(delivery.await?)
    }

    fn deliver_task(
        &self,
        payload: NotificationPayload,
    ) -> impl Future<Output = Result<NotificationOutcome, AppError>> + 'static {
        let this = self.clone();
        async move { this.deliver(payload).await.map_err(AppError::from) }
    }

    /// Silent handling, rate limit, quiet hours, channels, history and the event.
    async fn deliver(
        &self,
        payload: NotificationPayload,
    ) -> Result<NotificationOutcome, DaemonError> {
        let now = payload.timestamp;
        let level = payload.level;

        if level == UrgencyLevel::Silent {
            let delivered_to = vec!["dashboard".to_owned()];
            self.log_to_history(&payload, &delivered_to)?;
            self.emit_routed(&payload, &delivered_to, false);
            return Ok(NotificationOutcome {
                delivered_to,
                missed: None,
            });
        }

        if level != UrgencyLevel::Critical {
            let limit = rate_limit(level);
            let mut limits = self.0.rate_limits.borrow_mut();
            // A sliding window of one minute.
            let window_start = now - 60_000.0;
            let mut recent: Vec<f64> = limits
                .iter()
                .find(|(known, _)| *known == level)
                .map(|(_, times)| {
                    times
                        .iter()
                        .copied()
                        .filter(|t| *t > window_start)
                        .collect()
                })
                .unwrap_or_default();
            if recent.len() as f64 >= limit {
                return Ok(NotificationOutcome {
                    delivered_to: Vec::new(),
                    missed: Some(text(format!(
                        "over the limit of {} {} notification(s) per minute; dropped",
                        number_to_string(limit),
                        level.as_str()
                    ))),
                });
            }
            recent.push(now);
            match limits.iter_mut().find(|(known, _)| *known == level) {
                Some((_, times)) => *times = recent,
                None => limits.push((level, recent)),
            }
        }

        if self.0.quiet_hours.is_quiet_hours(None)? && !self.0.quiet_hours.should_bypass(level) {
            self.0.quiet_hours.buffer_notification(&payload)?;
            self.emit_routed(&payload, &[], true);
            return Ok(NotificationOutcome {
                delivered_to: Vec::new(),
                missed: Some(text("buffered for quiet hours; it goes out when they end")),
            });
        }

        let channels: &[String] = self
            .0
            .config
            .routing
            .iter()
            .find(|(known, _)| *known == level)
            .map_or(&[], |(_, channels)| channels);
        let mut delivered_to: Vec<String> = Vec::new();
        let mut missed: Vec<String> = Vec::new();
        if channels.is_empty() {
            missed.push(format!(
                "no channel is routed for {} notifications",
                level.as_str()
            ));
        }

        // The owner's chat wins; else the configured or first bound one, never the latest.
        let target = payload
            .chat_id
            .clone()
            .or_else(|| self.0.chat_id.borrow().clone());
        for channel in channels {
            if channel == "dashboard" {
                delivered_to.push("dashboard".to_owned());
                continue;
            }
            if channel != "chat" {
                continue;
            }
            let Some(sender) = self.0.channel_sender.clone() else {
                missed.push("chat: no chat channel is configured".to_owned());
                continue;
            };
            let Some(target) = truthy(&target).map(str::to_owned) else {
                missed.push(
                    "chat: no chat is bound yet (the first chat that messages Strada after it starts)"
                        .to_owned(),
                );
                continue;
            };
            let markdown = format_notification(&payload);
            // An owned notification needs a positive match of its owner's channel.
            if let (Some(chat_id), Some(channel_type)) =
                (truthy(&payload.chat_id), truthy(&payload.channel_type))
                && let Err(reason) = self.ownership_of(chat_id, channel_type)
            {
                let mut meta = Meta::new();
                meta.insert("chatId", chat_id);
                meta.insert("channelType", channel_type);
                meta.insert("title", payload.title.clone());
                meta.insert("reason", reason.as_str());
                let _ = get_logger_safe().warn(
                    "A notification's owning channel is not confirmed — not delivering it elsewhere",
                    Some(meta),
                );
                missed.push(format!("chat: {reason}"));
                continue;
            }
            match send(sender, target.clone(), markdown).await {
                Ok(()) => delivered_to.push("chat".to_owned()),
                Err(error) => {
                    let mut meta = Meta::new();
                    meta.insert("chatId", target.as_str());
                    if let Some(channel_type) = &payload.channel_type {
                        meta.insert("channelType", channel_type.as_str());
                    }
                    meta.insert("urgency", level.as_str());
                    meta.insert("title", payload.title.clone());
                    meta.insert("error", error.message.as_str());
                    let _ = get_logger_safe().warn("Notification channel send failed", Some(meta));
                    missed.push(format!("chat: the send failed: {}", error.message));
                }
            }
        }

        self.log_to_history(&payload, &delivered_to)?;
        self.emit_routed(&payload, &delivered_to, false);
        Ok(NotificationOutcome {
            delivered_to,
            missed: (!missed.is_empty()).then(|| text(missed.join("; "))),
        })
    }

    /// Subscribes to the daemon events and arms the maintenance timer.
    pub fn start(&self) {
        self.subscribe_to_events();
        let mut timer = self.0.timer.borrow_mut();
        if timer.is_none() {
            let this = self.clone();
            let handle = set_interval(MAINTENANCE_INTERVAL_MS, move || {
                let this = this.clone();
                let tick =
                    start(
                        async move { this.run_maintenance(None).await.map_err(|e| e.to_string()) },
                    );
                detach("notification maintenance", async move {
                    if let Err(error) = tick.await {
                        let mut meta = Meta::new();
                        meta.insert("error", error.as_str());
                        let _ = get_logger_safe()
                            .warn("Notification maintenance tick failed", Some(meta));
                    }
                    Ok(())
                });
            });
            handle.unref();
            *timer = Some(handle);
        }
    }

    pub fn stop(&self) {
        let listeners = std::mem::take(&mut *self.0.listeners.borrow_mut());
        for (event, listener) in &listeners {
            self.0.event_bus.off(event, listener);
        }
        if let Some(timer) = self.0.timer.borrow_mut().take() {
            timer.clear();
        }
    }

    /// Flushes expired groups, then drains the buffer if the quiet hours have just ended.
    pub async fn run_maintenance(&self, now: Option<f64>) -> Result<(), DaemonError> {
        let now = now.unwrap_or_else(date_now);
        let this = self.clone();
        start(async move {
            this.flush_expired_groups(Some(now))
                .await
                .map_err(AppError::from)
        })
        .await?;
        let this = self.clone();
        start(async move {
            this.check_quiet_hours_transition(now)
                .await
                .map_err(AppError::from)
        })
        .await?;
        Ok(())
    }

    /// Delivers the summary of each group whose window has expired; a group of one was
    /// delivered when it was made.
    pub async fn flush_expired_groups(&self, now: Option<f64>) -> Result<(), DaemonError> {
        let now = now.unwrap_or_else(date_now);
        let window = self.0.config.grouping_window_ms;
        let mut visited = 0;
        loop {
            // The map as it is now: what was added during a delivery is walked too.
            let entry = {
                let mut groups = self.0.groups.borrow_mut();
                let at = groups.entries.iter().position(|entry| entry.seq > visited);
                let Some(at) = at else { break };
                let Some(entry) = groups.entries.get(at) else {
                    break;
                };
                visited = entry.seq;
                if now - entry.window_start >= window {
                    groups.entries.remove(at)
                } else {
                    continue;
                }
            };
            if entry.count > 1 {
                let mut summary = entry.last_payload;
                summary.title = concat(&[&text(format!("{}x: ", entry.count)), &summary.title]);
                start(self.deliver_task(summary)).await?;
            }
        }
        Ok(())
    }

    async fn check_quiet_hours_transition(&self, now: f64) -> Result<(), DaemonError> {
        let quiet = self.0.quiet_hours.is_quiet_hours(Some(now))?;
        if self.0.was_quiet.get() && !quiet {
            let this = self.clone();
            start(async move {
                this.drain_buffered_notifications(Some(now))
                    .await
                    .map_err(AppError::from)
            })
            .await?;
        }
        self.0.was_quiet.set(quiet);
        Ok(())
    }

    /// Empties the buffer and sends it, one message for each owner.
    pub async fn drain_buffered_notifications(&self, now: Option<f64>) -> Result<(), DaemonError> {
        let now = now.unwrap_or_else(date_now);
        let buffered = self.0.quiet_hours.drain_buffer()?;
        if buffered.is_empty() {
            return Ok(());
        }

        let mut by_owner: Vec<(String, Vec<&BufferedNotification>)> = Vec::new();
        for item in &buffered {
            let key = owner_key(item.channel_type.as_deref(), item.chat_id.as_deref());
            match by_owner.iter_mut().find(|(known, _)| *known == key) {
                Some((_, items)) => items.push(item),
                None => by_owner.push((key, vec![item])),
            }
        }

        let mut delivered_to: Vec<String> = Vec::new();
        for (_, items) in &by_owner {
            let Some(first) = items.first() else { continue };
            let target = first
                .chat_id
                .clone()
                .or_else(|| self.0.chat_id.borrow().clone());
            let lines: Vec<JsString> = items.iter().map(|item| buffered_line(item)).collect();
            let markdown = concat(&[
                &text(format!(
                    "**Buffered during quiet hours ({})**\n\n",
                    items.len()
                )),
                &js_join(&lines, "\n\n"),
            ]);
            let (Some(sender), Some(target)) = (
                self.0.channel_sender.clone(),
                truthy(&target).map(str::to_owned),
            ) else {
                continue;
            };
            // The rule of the immediate path: a drain delivers nothing it would refuse.
            if let (Some(chat_id), Some(channel_type)) =
                (truthy(&first.chat_id), truthy(&first.channel_type))
                && let Err(reason) = self.ownership_of(chat_id, channel_type)
            {
                let mut meta = Meta::new();
                meta.insert("chatId", chat_id);
                meta.insert("channelType", channel_type);
                meta.insert("count", items.len() as f64);
                meta.insert("reason", reason.as_str());
                let _ = get_logger_safe().warn(
                    "Buffered notifications' owning channel is not confirmed — not delivering them elsewhere",
                    Some(meta),
                );
                continue;
            }
            match send(sender, target.clone(), markdown).await {
                Ok(()) => {
                    if delivered_to.is_empty() {
                        delivered_to.push("chat".to_owned());
                    }
                }
                Err(error) => {
                    let mut meta = Meta::new();
                    meta.insert("chatId", target.as_str());
                    meta.insert("count", items.len() as f64);
                    meta.insert("error", error.message.as_str());
                    let _ =
                        get_logger_safe().warn("Quiet-hours buffer drain send failed", Some(meta));
                }
            }
        }

        let message: Vec<JsString> = buffered
            .iter()
            .map(|item| concat(&[&text(format!("[{}] ", upper(item.urgency))), &item.title]))
            .collect();
        self.log_to_history(
            &NotificationPayload {
                level: UrgencyLevel::Low,
                title: text(format!("Buffered during quiet hours ({})", buffered.len())),
                message: js_join(&message, "\n"),
                action_hint: None,
                source_event: None,
                timestamp: now,
                chat_id: None,
                channel_type: None,
            },
            &delivered_to,
        )
    }

    pub fn get_history(
        &self,
        limit: f64,
        level_filter: Option<UrgencyLevel>,
    ) -> Result<Vec<NotificationHistoryEntry>, DaemonError> {
        Ok(self
            .0
            .storage
            .get_notification_history(limit, level_filter)?)
    }

    fn subscribe_to_events(&self) {
        for name in [
            "daemon:tick",
            "daemon:trigger_fired",
            "daemon:trigger_failed",
            "daemon:budget_warning",
            "daemon:budget_exceeded",
            "daemon:approval_requested",
            "daemon:approval_decided",
            "goal:failed",
            "goal:complete",
        ] {
            let this = self.clone();
            let listener: BusListener<DaemonEvent> = Rc::new(move |event: &DaemonEvent| {
                this.on_event(name, event);
                Handled::Done(Ok(()))
            });
            self.0.event_bus.on(name, &listener);
            self.0.listeners.borrow_mut().push((name, listener));
        }
    }

    /// Notifies of one event. The handler returns nothing, so a rejection of `notify` is
    /// nobody's.
    fn on_event(&self, name: &'static str, event: &DaemonEvent) {
        let payload = match notification_of(event) {
            Ok(Some(payload)) => payload,
            Ok(None) => return,
            Err(message) => {
                let mut meta = Meta::new();
                meta.insert("event", name);
                meta.insert("error", message.as_str());
                let _ = get_logger_safe().warn("Notification handler sync error", Some(meta));
                return;
            }
        };
        let this = self.clone();
        let task = start(async move { this.notify(payload).await.map_err(|e| e.to_string()) });
        detach("notification", async move {
            task.await.map(drop).map_err(Thrown)
        });
    }

    /// Whether this runtime can prove that `chat_id` of `channel_type` is deliverable here.
    fn ownership_of(&self, chat_id: &str, channel_type: &str) -> Result<(), String> {
        let Some(sender) = &self.0.channel_sender else {
            return Err("no channel is configured".to_owned());
        };
        let name = self
            .0
            .channel_name
            .as_deref()
            .map(sb_js::trim)
            .filter(|name| !name.is_empty());

        if let Some(bound) = sender.bind_owner(chat_id, channel_type) {
            return match bound {
                Some(true) => Ok(()),
                Some(false) => Err(format!("no configured channel is \"{channel_type}\"")),
                None => Err(format!(
                    "channel \"{}\" did not answer whether it owns \"{channel_type}\"",
                    name.unwrap_or("unnamed")
                )),
            };
        }

        let Some(name) = name else {
            return Err(format!(
                "the configured channel cannot say which channel a chat belongs to (no bindOwner, no name), so \"{channel_type}\" ownership is unprovable"
            ));
        };
        if sb_js::to_lower_case(name) == sb_js::to_lower_case(sb_js::trim(channel_type)) {
            return Ok(());
        }
        Err(format!(
            "the only configured channel is \"{name}\", not the owner \"{channel_type}\""
        ))
    }

    fn log_to_history(
        &self,
        payload: &NotificationPayload,
        delivered_to: &[String],
    ) -> Result<(), DaemonError> {
        self.0
            .storage
            .insert_notification_history(&NotificationInsert {
                urgency: payload.level,
                title: payload.title.clone(),
                message: payload.message.clone(),
                delivered_to: delivered_to.to_vec(),
                created_at: payload.timestamp,
            })?;
        Ok(())
    }

    fn emit_routed(&self, payload: &NotificationPayload, delivered_to: &[String], buffered: bool) {
        self.0
            .event_bus
            .emit(&DaemonEvent::DaemonNotificationRouted(
                NotificationRoutedEvent {
                    urgency: payload.level.as_str().to_owned(),
                    title: payload.title.clone(),
                    delivered_to: delivered_to.to_vec(),
                    buffered,
                    timestamp: payload.timestamp,
                },
            ));
    }
}

/// `await this.channelSender.sendMarkdown(target, markdown)`.
async fn send(
    sender: Rc<dyn IChannelSender>,
    target: String,
    markdown: JsString,
) -> Result<(), AppError> {
    let sent: LocalFuture<'static, Result<(), AppError>> =
        Box::pin(async move { sender.send_markdown(&target, &markdown, None).await });
    start(sent).await
}

fn format_notification(payload: &NotificationPayload) -> JsString {
    let mut markdown = concat(&[
        &text(format!("**[{}]** ", upper(payload.level))),
        &payload.title,
        &text("\n\n"),
        &payload.message,
    ]);
    if let Some(hint) = payload.action_hint.as_ref().filter(|hint| !hint.is_empty()) {
        markdown.push_str("\n\n> ");
        markdown.push(hint);
    }
    markdown
}

fn buffered_line(item: &BufferedNotification) -> JsString {
    let mut line = concat(&[
        &text(format!("**[{}]** ", upper(item.urgency))),
        &item.title,
    ]);
    if let Some(hint) = item.action_hint.as_ref().filter(|hint| !hint.is_empty()) {
        line.push_str("\n> ");
        line.push(hint);
    }
    line
}

/// The notification of a daemon event; `Err` is what the handler threw.
fn notification_of(event: &DaemonEvent) -> Result<Option<NotificationPayload>, String> {
    let made = |level: UrgencyLevel, title: JsString, message: JsString, source: &str, at: f64| {
        NotificationPayload {
            level,
            title,
            message,
            action_hint: None,
            source_event: Some(source.to_owned()),
            timestamp: at,
            chat_id: None,
            channel_type: None,
        }
    };
    use DaemonEvent as E;
    use UrgencyLevel as U;
    let name = sb_rt::Event::name(event);
    Ok(Some(match event {
        E::DaemonTick(e) => {
            let at = sb_js::date::to_iso_string(e.timestamp)
                .ok_or_else(|| "Invalid time value".to_owned())?;
            made(
                U::Silent,
                text("Heartbeat tick"),
                text(format!("Daemon tick at {at}")),
                name,
                e.timestamp,
            )
        }
        E::DaemonTriggerFired(e) => made(
            U::Low,
            text(format!("Trigger fired: {}", e.trigger_name)),
            // An approval-only trigger submits no task.
            text(match truthy(&e.task_id) {
                Some(task) => format!("Trigger '{}' fired, task {task}", e.trigger_name),
                None => format!(
                    "Trigger '{}' fired; no task submitted (approval-only)",
                    e.trigger_name
                ),
            }),
            name,
            e.timestamp,
        ),
        E::DaemonTriggerFailed(e) => NotificationPayload {
            action_hint: Some(text(format!("Run: strada daemon reset {}", e.trigger_name))),
            ..made(
                U::Medium,
                text(format!("Trigger failed: {}", e.trigger_name)),
                concat(&[
                    &text(format!("Trigger '{}' failed: ", e.trigger_name)),
                    &e.error,
                ]),
                name,
                e.timestamp,
            )
        },
        E::DaemonBudgetWarning(e) => NotificationPayload {
            action_hint: Some(text("Run: strada daemon budget reset")),
            ..made(
                U::Medium,
                text(format!(
                    "Budget at {}%",
                    number_to_string(math_round(e.pct * 100.0))
                )),
                text(format!(
                    "Budget usage: ${} / ${}",
                    money(e.used_usd),
                    money(e.limit_usd)
                )),
                name,
                e.timestamp,
            )
        },
        E::DaemonBudgetExceeded(e) => NotificationPayload {
            action_hint: Some(text("Run: strada daemon budget reset")),
            ..made(
                U::High,
                text("Budget exceeded"),
                text(format!(
                    "Budget exhausted: ${} / ${}",
                    money(e.used_usd),
                    money(e.limit_usd)
                )),
                name,
                e.timestamp,
            )
        },
        E::DaemonApprovalRequested(e) => NotificationPayload {
            action_hint: Some(text(format!(
                "Run: strada daemon approve {0} (or strada daemon deny {0})",
                e.approval_id
            ))),
            ..made(
                e.urgency.unwrap_or(U::Medium),
                text(format!("Approval needed: {}", e.tool_name)),
                text(format!(
                    "Write operation '{}' requires approval (ID: {})",
                    e.tool_name, e.approval_id
                )),
                name,
                e.timestamp,
            )
        },
        E::DaemonApprovalDecided(e) => made(
            U::Low,
            text(format!(
                "Approval {}: {}",
                e.decision.as_str(),
                e.approval_id
            )),
            text(format!(
                "Approval {} was {}",
                e.approval_id,
                e.decision.as_str()
            )),
            name,
            e.timestamp,
        ),
        E::GoalFailed(e) => NotificationPayload {
            chat_id: e.chat_id.clone(),
            channel_type: e.channel_type.clone(),
            ..made(
                U::High,
                concat(&[&text("Goal failed: "), &e.error]),
                concat(&[
                    &text(format!(
                        "Goal {} failed after {} failures: ",
                        e.root_id,
                        number_to_string(e.failure_count)
                    )),
                    &e.error,
                ]),
                name,
                e.timestamp,
            )
        },
        E::GoalComplete(e) => NotificationPayload {
            chat_id: e.chat_id.clone(),
            channel_type: e.channel_type.clone(),
            ..made(
                U::Low,
                concat(&[&text("Goal complete: "), &e.task_description]),
                concat(&[
                    &text("Goal '"),
                    &e.task_description,
                    &text(format!("' completed in {}s", seconds(e.duration_ms))),
                ]),
                name,
                e.timestamp,
            )
        },
        _ => return Ok(None),
    }))
}
