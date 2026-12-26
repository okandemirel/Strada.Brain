//! The original digest formatter, quiet hours, notification router and digest reporter,
//! replayed: rendered text, routing, sends, events, log lines and daemon.db rows.

#![allow(clippy::unwrap_used)]

mod common;
mod w9dmn2;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::config::subsystem_config_types::{
    DigestConfig, NotificationConfig, QuietHoursConfig, UrgencyLevel,
};
use sb_contracts::daemon::daemon_events::{
    ApprovalDecidedEvent, ApprovalRequestedEvent, BudgetExceededEvent, BudgetWarningEvent,
    DaemonEvent, DaemonTickEvent, FileChangeEvent, GoalCompleteEvent, GoalFailedEvent,
    TriggerFailedEvent, TriggerFiredEvent,
};
use sb_contracts::daemon::daemon_types::{ApprovalStatus, CircuitState};
use sb_contracts::daemon::reporting::notification_types::{
    NotificationOutcome, NotificationPayload,
};
use sb_daemon::daemon::reporting::digest_formatter::{
    DigestDeltas, DigestError, DigestSnapshot, DigestTrigger, GoalProgress, format_digest,
    truncate_for_channel,
};
use sb_daemon::daemon::reporting::digest_reporter::{
    DigestAggregation, DigestBudgetUsage, DigestDelivery, DigestLearningStats, DigestLogger,
    DigestReporter, DigestReporterDeps, DigestSource,
};
use sb_daemon::daemon::reporting::notification_router::{
    NotificationRouter, NotificationRouterDeps,
};
use sb_daemon::daemon::reporting::quiet_hours::QuietHoursManager;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::Meta;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::{Case, Outcome, TempDir, number, object};
use sb_rt::{Bus, BusListener, Handled};
use w9dmn2::{
    BASE, advance, array, fixture, flag, logged, member, num, one, pair, some, string, strings,
    text,
};

fn js(value: &Value, key: &str) -> JsString {
    member(value, key).as_str().cloned().unwrap_or_default()
}

fn optional_js(value: &Value, key: &str) -> Option<JsString> {
    member(value, key).as_str().cloned()
}

fn level(name: &str) -> UrgencyLevel {
    UrgencyLevel::parse(name).unwrap()
}

fn snapshot(v: &Value) -> DigestSnapshot {
    let goals = member(v, "goalProgress");
    DigestSnapshot {
        errors: array(v, "errors")
            .iter()
            .map(|e| DigestError {
                message: js(e, "message"),
                timestamp: num(e, "timestamp").unwrap(),
            })
            .collect(),
        triggers: array(v, "triggers")
            .iter()
            .map(|t| DigestTrigger {
                name: js(t, "name"),
                fire_count: num(t, "fireCount").unwrap(),
                last_result: js(t, "lastResult"),
            })
            .collect(),
        tasks_completed: num(v, "tasksCompleted").unwrap(),
        tasks_failed: num(v, "tasksFailed").unwrap(),
        instincts_learned: num(v, "instinctsLearned").unwrap(),
        instincts_promoted: num(v, "instinctsPromoted").unwrap(),
        total_active_instincts: num(v, "totalActiveInstincts").unwrap(),
        budget_used: num(v, "budgetUsed"),
        budget_limit: num(v, "budgetLimit"),
        goal_progress: matches!(goals, Value::Object(_)).then(|| GoalProgress {
            active: num(goals, "active").unwrap(),
            completed: num(goals, "completed").unwrap(),
            failed: num(goals, "failed").unwrap(),
        }),
        dashboard_url: string(v, "dashboardUrl").unwrap(),
    }
}

fn deltas(v: &Value) -> DigestDeltas {
    DigestDeltas {
        trigger_delta: num(v, "triggerDelta"),
        task_delta: num(v, "taskDelta"),
        instinct_delta: num(v, "instinctDelta"),
        budget_delta: num(v, "budgetDelta"),
        last_digest_time: num(v, "lastDigestTime"),
    }
}

fn quiet_config(v: &Value) -> QuietHoursConfig {
    QuietHoursConfig {
        enabled: flag(v, "enabled").unwrap(),
        start_hour: num(v, "startHour").unwrap(),
        end_hour: num(v, "endHour").unwrap(),
        timezone: string(v, "timezone").unwrap(),
        buffer_max: num(v, "bufferMax").unwrap(),
    }
}

struct Sender {
    sends: Rc<RefCell<Vec<Value>>>,
    fails: Rc<Cell<bool>>,
    /// Set where the script's sender waits, be it for nothing.
    delay: Option<Rc<Cell<f64>>>,
    bind: Option<String>,
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Sender {
    async fn send_text(&self, _chat_id: &str, _text: &JsString) -> Result<(), AppError> {
        Ok(())
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.sends.borrow_mut().push(one(
            "send",
            pair(text(chat_id), Value::String(markdown.clone())),
        ));
        let fails = self.fails.get();
        if let Some(delay) = &self.delay {
            sb_rt::start(wait(delay.get())).await;
        }
        if fails {
            return Err(AppError::new("403: blocked"));
        }
        Ok(())
    }

    fn bind_owner(&self, chat_id: &str, channel_type: &str) -> Option<Option<bool>> {
        let answer = self.bind.as_deref()?;
        self.sends
            .borrow_mut()
            .push(one("bind", pair(text(chat_id), text(channel_type))));
        Some((answer != "undefined").then(|| answer == "true"))
    }
}

/// How late an answer comes: below 0 that many turns of the microtask queue, above 0 that many
/// milliseconds.
async fn wait(delay: f64) {
    if delay > 0.0 {
        sb_rt::sleep(delay).await;
    }
    for _ in 0..(-delay).max(0.0) as usize {
        sb_rt::yield_now().await;
    }
}

struct Run {
    /// The script keeps one list of everything that happened, sends among it.
    late: bool,
    log: Rc<(String, Cell<usize>)>,
    storage: Rc<DaemonStorage>,
    trace: Rc<RefCell<Vec<Value>>>,
    sends: Rc<RefCell<Vec<Value>>>,
    fails: Rc<Cell<bool>>,
    delay: Rc<Cell<f64>>,
    bus: Bus<DaemonEvent>,
    _dir: TempDir,
}

impl Run {
    fn new(log: &Rc<(String, Cell<usize>)>, name: &str, late: bool) -> Run {
        let dir = TempDir::new().unwrap();
        let storage = Rc::new(DaemonStorage::new(
            sb_sqlite::Db::spawn().unwrap(),
            dir.join(name),
        ));
        storage.initialize().unwrap();
        let trace = Rc::new(RefCell::new(Vec::new()));
        let bus = sb_contracts::core::event_bus::typed_event_bus::<DaemonEvent>();
        for (event, key) in [
            ("daemon:notification_routed", "routed"),
            ("daemon:digest_sent", "sent"),
        ] {
            let trace = trace.clone();
            let listener: BusListener<DaemonEvent> = Rc::new(move |e: &DaemonEvent| {
                let payload = match e {
                    DaemonEvent::DaemonNotificationRouted(e) => object([
                        ("urgency", text(&e.urgency)),
                        ("title", Value::String(e.title.clone())),
                        ("deliveredTo", strings(&e.delivered_to)),
                        ("buffered", e.buffered.into()),
                        ("timestamp", number(e.timestamp)),
                    ]),
                    DaemonEvent::DaemonDigestSent(e) => object([
                        ("channelType", text(&e.channel_type)),
                        ("sectionCount", number(e.section_count)),
                        ("truncated", e.truncated.into()),
                        ("delivered", e.delivered.into()),
                        ("timestamp", number(e.timestamp)),
                    ]),
                    _ => return Handled::Done(Ok(())),
                };
                trace.borrow_mut().push(one(key, payload));
                Handled::Done(Ok(()))
            });
            bus.on(event, &listener);
        }
        Run {
            log: log.clone(),
            storage,
            sends: if late { trace.clone() } else { Rc::default() },
            trace,
            late,
            fails: Rc::default(),
            delay: Rc::default(),
            bus,
            _dir: dir,
        }
    }

    fn sender(&self, spec: &Value) -> Rc<dyn IChannelSender> {
        Rc::new(Sender {
            sends: self.sends.clone(),
            fails: self.fails.clone(),
            delay: self.late.then(|| self.delay.clone()),
            bind: string(spec, "bindOwner"),
        })
    }

    fn clear(&self) {
        self.trace.borrow_mut().clear();
        self.sends.borrow_mut().clear();
        logged(&self.log.0, &self.log.1);
    }

    fn lines(&self) -> Value {
        let all = logged(&self.log.0, &self.log.1);
        let Value::Array(lines) = &all else {
            unreachable!()
        };
        Value::Array(
            lines
                .iter()
                .filter(|&line| string(line, "level").as_deref() != Some("debug"))
                .cloned()
                .collect(),
        )
    }

    fn seen(&self) -> Vec<(&'static str, Value)> {
        let mut seen = vec![("trace", Value::Array(self.trace.borrow().clone()))];
        if !self.late {
            seen.push(("sends", Value::Array(self.sends.borrow().clone())));
        }
        seen.push(("logs", self.lines()));
        seen
    }

    /// Counts the microtask turns, beside calls that overlap.
    fn turns(&self) {
        let trace = self.trace.clone();
        sb_rt::start(async move {
            for turn in 0..16 {
                sb_rt::yield_now().await;
                let entry = one("turn", number(f64::from(turn)));
                trace.borrow_mut().push(entry);
            }
        });
    }

    /// Starts a call nobody waits for and notes how it ends.
    fn watch(&self, k: usize, call: impl Future<Output = Result<Option<Value>, String>> + 'static) {
        let trace = self.trace.clone();
        let call = sb_rt::start(call);
        sb_rt::start(async move {
            let (value, error) = match call.await {
                Ok(value) => (value, None),
                Err(error) => (None, Some(text(error))),
            };
            trace.borrow_mut().push(some([
                ("settled", Some(number(k as f64))),
                ("value", value),
                ("error", error),
            ]));
        });
    }
}

fn delivery(delivery: DigestDelivery) -> Value {
    some([
        ("markdown", Some(Value::String(delivery.markdown))),
        ("delivered", Some(delivery.delivered.into())),
        ("reason", delivery.reason.map(text)),
    ])
}

fn step_value(mut got: Vec<(&'static str, Value)>, seen: Vec<(&'static str, Value)>) -> Value {
    got.extend(seen);
    let mut out = sb_js::json::Object::new();
    for (key, value) in got {
        out.insert(key, value);
    }
    Value::Object(out)
}

async fn flush() {
    for _ in 0..60 {
        sb_rt::yield_now().await;
    }
}

fn payload(v: &Value) -> NotificationPayload {
    NotificationPayload {
        level: level(&string(v, "level").unwrap()),
        title: js(v, "title"),
        message: js(v, "message"),
        action_hint: optional_js(v, "actionHint"),
        source_event: string(v, "sourceEvent"),
        timestamp: sb_rt::date_now() + num(v, "offset").unwrap(),
        chat_id: string(v, "chatId"),
        channel_type: string(v, "channelType"),
    }
}

fn event(v: &Value) -> DaemonEvent {
    let name = string(v, "name").unwrap();
    let b = member(v, "body");
    let at = num(b, "timestamp").unwrap();
    let s = |key: &str| string(b, key).unwrap();
    let n = |key: &str| num(b, key).unwrap();
    match name.as_str() {
        "daemon:tick" => DaemonEvent::DaemonTick(DaemonTickEvent {
            timestamp: at,
            trigger_count: n("triggerCount"),
        }),
        "daemon:trigger_fired" => DaemonEvent::DaemonTriggerFired(TriggerFiredEvent {
            trigger_name: s("triggerName"),
            task_id: string(b, "taskId"),
            timestamp: at,
        }),
        "daemon:trigger_failed" => DaemonEvent::DaemonTriggerFailed(TriggerFailedEvent {
            trigger_name: s("triggerName"),
            error: js(b, "error"),
            circuit_state: CircuitState::parse(&s("circuitState")).unwrap(),
            timestamp: at,
        }),
        "daemon:budget_warning" => DaemonEvent::DaemonBudgetWarning(BudgetWarningEvent {
            used_usd: n("usedUsd"),
            limit_usd: n("limitUsd"),
            pct: n("pct"),
            timestamp: at,
        }),
        "daemon:budget_exceeded" => DaemonEvent::DaemonBudgetExceeded(BudgetExceededEvent {
            source: None,
            used_usd: n("usedUsd"),
            limit_usd: n("limitUsd"),
            timestamp: at,
        }),
        "daemon:approval_requested" => {
            DaemonEvent::DaemonApprovalRequested(ApprovalRequestedEvent {
                approval_id: s("approvalId"),
                tool_name: s("toolName"),
                trigger_name: None,
                urgency: string(b, "urgency").map(|u| level(&u)),
                timestamp: at,
            })
        }
        "daemon:approval_decided" => DaemonEvent::DaemonApprovalDecided(ApprovalDecidedEvent {
            approval_id: s("approvalId"),
            decision: ApprovalStatus::parse(&s("decision")).unwrap(),
            decided_by: None,
            timestamp: at,
        }),
        "goal:failed" => DaemonEvent::GoalFailed(GoalFailedEvent {
            root_id: s("rootId"),
            error: js(b, "error"),
            failure_count: n("failureCount"),
            timestamp: at,
            chat_id: string(b, "chatId"),
            channel_type: string(b, "channelType"),
        }),
        "goal:complete" => DaemonEvent::GoalComplete(GoalCompleteEvent {
            root_id: s("rootId"),
            task_description: js(b, "taskDescription"),
            duration_ms: n("durationMs"),
            success_count: n("successCount"),
            failure_count: n("failureCount"),
            timestamp: at,
            chat_id: string(b, "chatId"),
            channel_type: string(b, "channelType"),
        }),
        "daemon:file_change" => DaemonEvent::DaemonFileChange(FileChangeEvent {
            trigger_name: s("triggerName"),
            paths: Vec::new(),
            event_types: Vec::new(),
            timestamp: at,
        }),
        other => panic!("unknown event {other}"),
    }
}

fn outcome(o: &NotificationOutcome) -> Value {
    some([
        ("deliveredTo", Some(strings(&o.delivered_to))),
        ("missed", o.missed.clone().map(Value::String)),
    ])
}

fn history(run: &Run, limit: f64, filter: Option<UrgencyLevel>) -> Value {
    let rows = run.storage.get_notification_history(limit, filter).unwrap();
    Value::Array(
        rows.into_iter()
            .map(|row| {
                object([
                    ("urgency", text(row.urgency.as_str())),
                    ("title", Value::String(row.title)),
                    ("message", Value::String(row.message)),
                    ("deliveredTo", strings(&row.delivered_to)),
                    ("createdAt", number(row.created_at)),
                ])
            })
            .collect(),
    )
}

async fn router_world(spec: Value, run: Run) -> Value {
    logged(&run.log.0, &run.log.1);
    let options = member(&spec, "options");
    let config = member(options, "config");
    let routing: Vec<(UrgencyLevel, Vec<String>)> = match member(config, "routing") {
        Value::Object(o) => o
            .iter()
            .map(|(key, channels)| {
                let Value::Array(channels) = channels else {
                    panic!("channels")
                };
                (
                    level(&key.to_string_lossy()),
                    channels
                        .iter()
                        .map(|c| c.as_str().unwrap().to_string_lossy())
                        .collect(),
                )
            })
            .collect(),
        _ => panic!("routing"),
    };
    let sender = member(options, "sender");
    let has_sender = matches!(sender, Value::Object(_));
    let make = || {
        NotificationRouter::new(NotificationRouterDeps {
            config: NotificationConfig {
                min_level: level(&string(config, "minLevel").unwrap()),
                routing: routing.clone(),
                grouping_window_ms: num(config, "groupingWindowMs").unwrap(),
            },
            quiet_hours_config: quiet_config(member(options, "quiet")),
            event_bus: run.bus.clone(),
            storage: run.storage.clone(),
            channel_sender: has_sender.then(|| run.sender(sender)),
            channel_name: has_sender.then(|| string(sender, "name")).flatten(),
            chat_id: string(options, "chatId"),
        })
    };
    let mut router = match make() {
        Ok(router) => router,
        Err(error) => return one("error", text(error.to_string())),
    };
    let mut out = Vec::new();
    for step in array(&spec, "steps") {
        run.clear();
        let mut got: Vec<(&'static str, Value)> = Vec::new();
        match string(step, "op").unwrap().as_str() {
            "start" => router.start(),
            "stop" => router.stop(),
            "restart" => {
                router.stop();
                router = make().unwrap();
                router.start();
            }
            "overlap" => {
                run.turns();
                for (k, call) in array(step, "calls").iter().enumerate() {
                    let router = router.clone();
                    let now = sb_rt::date_now();
                    let at = |key| num(call, key).map(|ahead| now + ahead);
                    let kind = (at("maintenance"), at("flush"), at("drain"));
                    if let notified @ Value::Object(_) = member(call, "notify") {
                        let payload = payload(notified);
                        run.watch(k, async move {
                            let sent = router.notify(payload).await;
                            sent.map(|o| Some(outcome(&o))).map_err(|e| e.to_string())
                        });
                        continue;
                    }
                    run.watch(k, async move {
                        match kind {
                            (Some(at), _, _) => router.run_maintenance(Some(at)).await,
                            (_, Some(at), _) => router.flush_expired_groups(Some(at)).await,
                            (_, _, at) => router.drain_buffered_notifications(at).await,
                        }
                        .map(|()| None)
                        .map_err(|e| e.to_string())
                    });
                }
            }
            "sendDelay" => run.delay.set(num(step, "value").unwrap()),
            "notify" => {
                let router = router.clone();
                let payload = payload(member(step, "payload"));
                let task =
                    sb_rt::start(
                        async move { router.notify(payload).await.map_err(|e| e.to_string()) },
                    );
                match task.await {
                    Ok(o) => got.push(("outcome", outcome(&o))),
                    Err(e) => got.push(("error", text(e))),
                }
            }
            "burst" => {
                let tasks: Vec<_> = array(step, "payloads")
                    .iter()
                    .map(|p| {
                        let router = router.clone();
                        let payload = payload(p);
                        sb_rt::start(async move {
                            router.notify(payload).await.map_err(|e| e.to_string())
                        })
                    })
                    .collect();
                let mut outcomes = Vec::new();
                let mut failed = None;
                for task in tasks {
                    match task.await {
                        Ok(o) => outcomes.push(outcome(&o)),
                        Err(e) => failed = failed.or(Some(e)),
                    }
                }
                match failed {
                    Some(e) => got.push(("error", text(e))),
                    None => got.push(("outcome", Value::Array(outcomes))),
                }
            }
            "emit" => run.bus.emit(&event(member(step, "event"))),
            "advance" => advance(num(step, "ms").unwrap()).await,
            "setChatId" => router.set_chat_id(&string(step, "id").unwrap()),
            "maintenance" => {
                let router = router.clone();
                let at = sb_rt::date_now() + num(step, "ahead").unwrap();
                let task = sb_rt::start(async move {
                    router
                        .run_maintenance(Some(at))
                        .await
                        .map_err(|e| e.to_string())
                });
                if let Err(e) = task.await {
                    got.push(("error", text(e)));
                }
            }
            "drain" => {
                let router = router.clone();
                let task = sb_rt::start(async move {
                    router
                        .drain_buffered_notifications(None)
                        .await
                        .map_err(|e| e.to_string())
                });
                if let Err(e) = task.await {
                    got.push(("error", text(e)));
                }
            }
            "history" => {
                let filter = string(step, "level").map(|l| level(&l));
                got.push((
                    "history",
                    history(&run, num(step, "limit").unwrap(), filter),
                ));
            }
            "senderFails" => run.fails.set(flag(step, "value").unwrap()),
            other => panic!("unknown step {other}"),
        }
        flush().await;
        out.push(step_value(got, run.seen()));
    }
    router.stop();
    let buffer = run.storage.get_buffered_notifications().unwrap();
    let buffer = Value::Array(
        buffer
            .into_iter()
            .map(|row| {
                some([
                    ("urgency", Some(text(row.urgency.as_str()))),
                    ("title", Some(Value::String(row.title))),
                    ("message", Some(Value::String(row.message))),
                    ("actionHint", row.action_hint.map(Value::String)),
                    ("sourceEvent", row.source_event.map(text)),
                    ("createdAt", Some(number(row.created_at))),
                    ("chatId", row.chat_id.map(text)),
                    ("channelType", row.channel_type.map(text)),
                ])
            })
            .collect(),
    );
    let end = object([
        ("history", history(&run, 10_000.0, None)),
        ("buffer", buffer),
    ]);
    object([("steps", Value::Array(out)), ("end", end)])
}

/// The script's logger is the process's.
struct ProcessLogger;

impl DigestLogger for ProcessLogger {
    fn warn(&self, message: &str, meta: Option<Meta>) {
        let _ = sb_log::get_logger_safe().warn(message, meta);
    }

    fn error(&self, message: &str, meta: Option<Meta>) {
        let _ = sb_log::get_logger_safe().error(message, meta);
    }
}

const KEYS: [&str; 4] = [
    "digest_last_timestamp",
    "digest_last_tasks_completed",
    "digest_last_active_instincts",
    "digest_last_budget_used",
];

fn source<T: 'static>(
    data: &Rc<RefCell<Value>>,
    name: &'static str,
    read: fn(&Value) -> T,
) -> DigestSource<T> {
    let data = data.clone();
    Rc::new(move || {
        let value = member(&data.borrow(), name).clone();
        match value {
            Value::Object(_) => Ok(read(&value)),
            _ => Err(AppError::new(format!("{name} unavailable"))),
        }
    })
}

async fn reporter_world(spec: Value, run: Run) -> Value {
    logged(&run.log.0, &run.log.1);
    let options = member(&spec, "options");
    let config = member(options, "config");
    let data = Rc::new(RefCell::new(Value::Null));
    let has = |key| flag(options, key) == Some(true);
    let make = || {
        DigestReporter::new(DigestReporterDeps {
            config: DigestConfig {
                enabled: flag(config, "enabled").unwrap(),
                schedule: string(config, "schedule").unwrap(),
                timezone: string(config, "timezone").unwrap(),
                dashboard_history_depth: 10.0,
            },
            daemon_timezone: string(options, "daemonTimezone").unwrap(),
            storage: run.storage.clone(),
            channel_sender: has("sender").then(|| run.sender(&Value::Null)),
            chat_id: string(options, "chatId"),
            channel_type: string(options, "channelType"),
            event_bus: Rc::new(run.bus.clone()),
            metrics_storage: has("metrics").then(|| {
                source(&data, "metrics", |v| DigestAggregation {
                    success_count: num(v, "successCount").unwrap(),
                    failure_count: num(v, "failureCount").unwrap(),
                })
            }),
            learning_storage: has("learning").then(|| {
                source(&data, "learning", |v| DigestLearningStats {
                    instinct_count: num(v, "instinctCount").unwrap(),
                    active_instinct_count: num(v, "activeInstinctCount").unwrap(),
                })
            }),
            budget_tracker: has("budget").then(|| {
                source(&data, "budget", |v| DigestBudgetUsage {
                    used_usd: num(v, "usedUsd").unwrap(),
                    limit_usd: num(v, "limitUsd"),
                })
            }),
            dashboard_port: num(options, "dashboardPort"),
            logger: Rc::new(ProcessLogger),
        })
    };
    let mut reporter = make();
    let mut out = Vec::new();
    for step in array(&spec, "steps") {
        run.clear();
        let mut got: Vec<(&'static str, Value)> = Vec::new();
        match string(step, "op").unwrap().as_str() {
            "data" => *data.borrow_mut() = step.clone(),
            "send" => {
                let reporter = reporter.clone();
                let task =
                    sb_rt::start(
                        async move { reporter.send_digest().await.map_err(|e| e.to_string()) },
                    );
                match task.await {
                    Ok(sent) => got.push(("delivery", delivery(sent))),
                    Err(e) => got.push(("error", text(e))),
                }
            }
            "preview" => match reporter.preview_digest() {
                Ok(preview) => got.push(("preview", Value::String(preview))),
                Err(e) => got.push(("error", text(e.to_string()))),
            },
            "setChatId" => reporter.set_chat_id(&string(step, "id").unwrap()),
            "senderFails" => run.fails.set(flag(step, "value").unwrap()),
            "start" => {
                if let Err(e) = reporter.start() {
                    got.push(("error", text(e.to_string())));
                }
            }
            "stop" => reporter.stop(),
            "restart" => {
                reporter.stop();
                reporter = make();
                reporter.start().unwrap();
            }
            "overlap" => {
                run.turns();
                for k in 0..array(step, "calls").len() {
                    let reporter = reporter.clone();
                    run.watch(k, async move {
                        let sent = reporter.send_digest().await;
                        sent.map(|sent| Some(delivery(sent)))
                            .map_err(|e| e.to_string())
                    });
                }
            }
            "sendDelay" => run.delay.set(num(step, "value").unwrap()),
            "state" => run
                .storage
                .set_daemon_state(
                    &string(step, "key").unwrap(),
                    &string(step, "value").unwrap(),
                )
                .unwrap(),
            "advance" => advance(num(step, "ms").unwrap()).await,
            other => panic!("unknown step {other}"),
        }
        flush().await;
        let mut value = step_value(got, run.seen());
        let state = KEYS
            .iter()
            .map(|key| {
                run.storage
                    .get_daemon_state(key)
                    .unwrap()
                    .map_or(Value::Null, text)
            })
            .collect();
        if let Value::Object(o) = &mut value {
            o.insert("state", Value::Array(state));
        }
        out.push(value);
    }
    reporter.stop();
    object([("steps", Value::Array(out))])
}

#[test]
fn the_recorded_digests_and_notifications() {
    replay(&["reporting.json", "reporting-late.json"]);
}

#[test]
fn the_digests_of_a_process_in_new_york() {
    let name = "the_digests_of_a_process_in_new_york";
    if common::in_zone("America/New_York", name) {
        replay(&["digest-new-york.json"]);
    }
}

#[test]
fn the_digests_of_a_process_on_lord_howe() {
    let name = "the_digests_of_a_process_on_lord_howe";
    if common::in_zone("Australia/Lord_Howe", name) {
        replay(&["digest-lord-howe.json"]);
    }
}

fn replay(files: &[&str]) {
    let logs = TempDir::new().unwrap();
    let file = logs.join("daemon.log");
    sb_log::logger::create_logger_with_console("debug", &file, Box::new(std::io::sink())).unwrap();
    let log = Rc::new((file, Cell::new(0)));
    let empty = Rc::new(DaemonStorage::new(
        sb_sqlite::Db::spawn().unwrap(),
        logs.join("quiet.db"),
    ));

    let answer = |case: &Case| {
        let v = &case.input;
        match case.op.as_str() {
            "format" => Outcome::Ok(Value::String(format_digest(
                &snapshot(member(v, "snapshot")),
                &deltas(member(v, "deltas")),
            ))),
            "truncate" => Outcome::Ok(Value::String(truncate_for_channel(
                &js(v, "markdown"),
                &string(v, "channel").unwrap(),
                &string(v, "url").unwrap(),
            ))),
            "quiet" => {
                let manager =
                    QuietHoursManager::new(quiet_config(member(v, "config")), empty.clone());
                match manager.is_quiet_hours(Some(num(v, "at").unwrap())) {
                    Ok(quiet) => Outcome::Ok(quiet.into()),
                    Err(error) => Outcome::error("RangeError", error.to_string()),
                }
            }
            "router" | "reporter" => {
                let (spec, log) = (v.clone(), log.clone());
                let router = case.op == "router";
                let base = num(v, "base").unwrap_or(BASE);
                let late = flag(v, "late") == Some(true);
                Outcome::Ok(
                    sb_rt::run(async move {
                        sb_rt::use_virtual_time();
                        sb_records::host::test_hooks::set_now(Some(base));
                        sb_rt::pass_virtual_time((base - sb_rt::date_now()) as u64);
                        let run = Run::new(&log, "daemon.db", late);
                        if router {
                            router_world(spec, run).await
                        } else {
                            reporter_world(spec, run).await
                        }
                    })
                    .unwrap(),
                )
            }
            other => panic!("unknown op {other}"),
        }
    };
    for file in files {
        sb_replay::assert_replay(&fixture(file), answer);
    }
}
