//! `daemon/daemon-cli.delivery.test.ts` and `daemon-cli.manual-fire.test.ts`: the half that runs
//! from a shell. Then the case of `daemon/reporting/notification-router.test.ts` that needs the
//! command tree.

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::daemon::daemon_cli::DAEMON_COMMAND;
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::config::subsystem_config_types::{
    NotificationConfig, QuietHoursConfig, UrgencyLevel,
};
use sb_contracts::daemon::daemon_events::{BudgetWarningEvent, DaemonEvent, TriggerFailedEvent};
use sb_contracts::daemon::daemon_types::CircuitState;
use sb_daemon::daemon::reporting::notification_router::{
    NotificationRouter, NotificationRouterDeps,
};
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_js::json::{Object, Value};
use sb_js::{JsString, Regex};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::TempDir;
use sb_values::cli::Command;

use crate::w10_cli1_cases::*;

const SEND: &str = "POST /api/daemon/digest/send";
const NOTIFY: &str = "POST /api/daemon/notify";

#[test]
fn delivery_digest_with_no_chat_bound_says_why_and_exits_non_zero() {
    let why = "no chat is bound yet (the digest goes to the first chat that messages Strada after it starts)";
    let ran = daemon_ok(
        &["digest"],
        SEND,
        &format!(r#"{{"status":"not_delivered","reason":"{why}"}}"#),
    );
    ran.refused(&format!("Digest not delivered: {why}"));
}

#[test]
fn delivery_digest_says_sent_once_the_send_went_through() {
    let ran = daemon_ok(&["digest"], SEND, r#"{"status":"sent"}"#);
    ran.clean();
    assert_eq!(ran.stdout, "Digest sent to active channel");
}

#[test]
fn delivery_digest_names_a_failed_chat_send() {
    let why = "the chat send failed: Telegram 403: bot was blocked by the user";
    let ran = daemon_ok(
        &["digest"],
        SEND,
        &format!(r#"{{"status":"not_delivered","reason":"{why}"}}"#),
    );
    ran.refused(&format!("Digest not delivered: {why}"));
}

#[test]
fn delivery_notify_names_where_it_went_and_the_channel_it_missed() {
    let argv = ["notify", "--level", "high", "--message", "disk almost full"];
    let missed = "chat: no chat is bound yet (the first chat that messages Strada after it starts)";
    let partial = daemon_ok(
        &argv,
        NOTIFY,
        &format!(
            r#"{{"status":"sent","level":"high","deliveredTo":["dashboard"],"missed":"{missed}"}}"#
        ),
    );
    assert_eq!(
        partial.stdout,
        "Notification sent (level: high) to: dashboard"
    );
    assert_eq!(
        partial.stderr,
        format!("Not delivered everywhere this level is routed: {missed}")
    );
    assert_eq!(partial.code, 1.0);
    let everywhere = daemon_ok(
        &argv,
        NOTIFY,
        r#"{"status":"sent","level":"high","deliveredTo":["chat","dashboard"]}"#,
    );
    everywhere.clean();
    assert_eq!(
        everywhere.stdout,
        "Notification sent (level: high) to: chat, dashboard"
    );
}

#[test]
fn delivery_notify_dropped_over_the_limit_is_not_reported_as_sent() {
    let why = "over the limit of 1 low notification(s) per minute; dropped";
    let ran = daemon_ok(
        &["notify", "--level", "low", "--message", "two"],
        NOTIFY,
        &format!(r#"{{"status":"not_delivered","level":"low","deliveredTo":[],"missed":"{why}"}}"#),
    );
    ran.refused(&format!("Notification not delivered (level: low): {why}"));
}

const TRIGGER: &str = "POST /api/daemon/trigger";

#[test]
fn manual_fire_submits_the_triggers_task_and_names_it() {
    let ran = daemon_ok(
        &["trigger", "nightly"],
        TRIGGER,
        r#"{"trigger":"nightly","status":"submitted","taskId":"task_2"}"#,
    );
    ran.clean();
    assert_eq!(
        ran.stdout,
        "Trigger 'nightly' fired manually: task task_2 submitted"
    );
}

#[test]
fn manual_fire_is_refused_by_an_exhausted_budget() {
    let said = "Trigger 'nightly' did not fire: the daemon budget is exhausted ($12.00 of $10.00)";
    let reason = "the daemon budget is exhausted ($12.00 of $10.00)";
    let body = format!(
        r#"{{"trigger":"nightly","status":"refused","gate":"budget_exceeded","reason":"{reason}","error":"{said}"}}"#
    );
    daemon(&["trigger", "nightly"], &[(TRIGGER, &[answer(409, &body)])]).refused(said);
}

#[test]
fn manual_fire_queues_an_approval_only_triggers_action() {
    let ran = daemon_ok(
        &["trigger", "deploy-readiness"],
        TRIGGER,
        r#"{"trigger":"deploy-readiness","status":"approval"}"#,
    );
    ran.clean();
    assert_eq!(
        ran.stdout,
        "Trigger 'deploy-readiness' fired manually: its action is waiting for approval (pending approvals: strada daemon status)"
    );
}

#[test]
fn manual_fire_names_an_unknown_trigger() {
    let body = r#"{"trigger":"nope","status":"not_found","error":"Trigger 'nope' not found"}"#;
    daemon(&["trigger", "nope"], &[(TRIGGER, &[answer(404, body)])])
        .refused("Trigger 'nope' not found");
}

/// `deploy:check --execute --force` whose job ended with `result`.
fn checked(result: &str) -> Ran {
    let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let looked = format!("GET /api/daemon/jobs/{id}");
    let done = format!(
        r#"{{"id":"{id}","kind":"deploy:check","state":"done","startedAt":1,"finishedAt":2,"result":{{{result}}}}}"#
    );
    daemon(
        &["deploy:check", "--execute", "--force"],
        &[
            (
                "POST /api/deployment/check",
                &[answer(202, &format!(r#"{{"jobId":"{id}"}}"#))],
            ),
            (&looked, &[answer(200, &done)]),
        ],
    )
}

const READY: &str = r#""ready":true,"testPassed":true,"gitClean":true,"branchMatch":true,"timestamp":1,"cached":false"#;

#[test]
fn deploy_from_a_shell_the_job_reports_the_approval() {
    let ran = checked(&format!(r#"{READY},"proposed":true"#));
    assert!(
        ran.stdout
            .contains("Deployment proposed via approval queue.")
    );
    assert_eq!(ran.code, 0.0);
}

#[test]
fn deploy_says_why_it_was_not_proposed_when_the_trigger_cannot_fire() {
    let ran = checked(&format!(
        r#"{READY},"proposed":false,"proposalRefused":"the trigger is disabled""#
    ));
    assert!(ran.stdout.contains("Ready: YES") && !ran.stdout.contains("Deployment proposed"));
    assert_eq!(
        ran.stderr.lines().last(),
        Some("Deployment not proposed: the trigger is disabled")
    );
    assert_eq!(ran.code, 1.0);
}

/// `mockSender`: the markdown of every send.
#[derive(Default)]
struct Sender(RefCell<Vec<String>>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Sender {
    async fn send_text(&self, _chat_id: &str, _text: &JsString) -> Result<(), AppError> {
        Ok(())
    }

    async fn send_markdown(
        &self,
        _chat_id: &str,
        markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push(markdown.to_string_lossy());
        Ok(())
    }
}

/// What the approval, the failed trigger and the budget warning send to the chat.
async fn announced() -> Vec<String> {
    let dir = TempDir::new().unwrap();
    let storage = Rc::new(DaemonStorage::new(
        sb_sqlite::Db::spawn().unwrap(),
        dir.join("daemon.db"),
    ));
    storage.initialize().unwrap();
    let bus = sb_contracts::core::event_bus::typed_event_bus::<DaemonEvent>();
    let sender = Rc::new(Sender::default());
    let to = |channel: &str| vec![channel.to_owned()];
    let router = NotificationRouter::new(NotificationRouterDeps {
        config: NotificationConfig {
            min_level: UrgencyLevel::Low,
            routing: vec![
                (UrgencyLevel::Silent, to("dashboard")),
                (UrgencyLevel::Low, to("chat")),
                (UrgencyLevel::Medium, to("chat")),
                (UrgencyLevel::High, to("chat")),
                (UrgencyLevel::Critical, to("chat")),
            ],
            grouping_window_ms: 30_000.0,
        },
        quiet_hours_config: QuietHoursConfig {
            enabled: false,
            start_hour: 22.0,
            end_hour: 8.0,
            timezone: "UTC".to_owned(),
            buffer_max: 100.0,
        },
        event_bus: bus.clone(),
        storage: storage.clone(),
        channel_sender: Some(sender.clone()),
        channel_name: None,
        chat_id: Some("test-chat".to_owned()),
    })
    .unwrap();
    router.start();

    let mut params = Object::new();
    params.insert("proposalId", Value::from("proposal-1"));
    ApprovalQueue::new(storage.clone(), 30.0, Some(Rc::new(bus.clone())))
        .enqueue(
            "deployment",
            &params,
            Some("deploy-readiness"),
            Some(UrgencyLevel::Medium),
        )
        .unwrap();
    bus.emit(&DaemonEvent::DaemonTriggerFailed(TriggerFailedEvent {
        trigger_name: "nightly".to_owned(),
        error: "boom".into(),
        circuit_state: CircuitState::Open,
        timestamp: sb_rt::date_now(),
    }));
    bus.emit(&DaemonEvent::DaemonBudgetWarning(BudgetWarningEvent {
        used_usd: 4.0,
        limit_usd: 5.0,
        pct: 0.8,
        timestamp: sb_rt::date_now(),
    }));
    for _ in 0..1200 {
        if sender.0.borrow().len() >= 3 {
            break;
        }
        sb_rt::sleep(50.0).await;
    }
    router.stop();
    sender.0.borrow().clone()
}

#[test]
fn router_names_only_daemon_commands_that_exist_with_the_arguments_they_take() {
    let sent = sb_rt::run(announced()).unwrap();
    assert_eq!(sent.len(), 3, "{sent:?}");
    let mut named = Regex::new(r"strada (daemon [^,()\n]+)", "g").unwrap();
    let mut hints = Vec::new();
    for markdown in &sent {
        while let Some(found) = named.exec(markdown).unwrap() {
            hints.push(found.groups[1].clone().unwrap().trim().to_owned());
        }
    }
    let decisions = hints
        .iter()
        .filter(|h| h.starts_with("daemon approve ") || h.starts_with("daemon deny "))
        .count();
    assert_eq!(decisions, 2, "{hints:?}");

    for hint in &hints {
        // Walk the command tree as commander does; what is left are the arguments.
        let mut words = hint.split_whitespace();
        assert_eq!(words.next(), Some(DAEMON_COMMAND.name), "{hint}");
        let mut command: &Command = &DAEMON_COMMAND;
        let mut left: Vec<&str> = Vec::new();
        let mut depth = 0;
        for word in words {
            match command.commands.iter().find(|c| c.name == word) {
                Some(found) if left.is_empty() => {
                    command = found;
                    depth += 1;
                }
                _ => left.push(word),
            }
        }
        assert!(command.commands.is_empty() && depth > 0, "{hint}");
        assert_eq!(left.len(), command.arguments.len(), "{hint}");
    }
}
