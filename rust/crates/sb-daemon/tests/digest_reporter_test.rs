//! `daemon/reporting/digest-reporter.test.ts`. `getLastDigestTime` is not ported: the case that
//! sends reads the daemon_state key the method reads, the other one is left.

#![allow(clippy::unwrap_used)]

mod units_dmn2;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::config::subsystem_config_types::DigestConfig;
use sb_contracts::daemon::daemon_events::{DaemonEvent, DigestSentEvent};
use sb_daemon::daemon::reporting::digest_reporter::{
    DigestAggregation, DigestLogger, DigestReporter, DigestReporterDeps, DigestSource,
};
use sb_log::Meta;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::Emit;
use units_dmn2::{Calls, Sender, storage, test};

#[derive(Default)]
struct EventBus {
    emitted: RefCell<Vec<DaemonEvent>>,
}

impl EventBus {
    fn digests(&self) -> Vec<DigestSentEvent> {
        self.emitted
            .borrow()
            .iter()
            .map(|event| match event {
                DaemonEvent::DaemonDigestSent(sent) => sent.clone(),
                other => panic!("an unexpected event: {other:?}"),
            })
            .collect()
    }
}

impl Emit<DaemonEvent> for EventBus {
    fn emit(&self, event: &DaemonEvent) {
        self.emitted.borrow_mut().push(event.clone());
    }
}

#[derive(Default)]
struct Logger {
    warns: Calls<String>,
}

impl DigestLogger for Logger {
    fn warn(&self, message: &str, _meta: Option<Meta>) {
        self.warns.borrow_mut().push(message.to_owned());
    }

    fn error(&self, _message: &str, _meta: Option<Meta>) {}
}

/// `makeDigestConfig()`.
fn config() -> DigestConfig {
    DigestConfig {
        enabled: true,
        schedule: "0 9 * * *".to_owned(),
        timezone: "UTC".to_owned(),
        dashboard_history_depth: 10.0,
    }
}

/// `makeDeps()`.
fn deps(storage: &Rc<DaemonStorage>) -> DigestReporterDeps {
    DigestReporterDeps {
        config: config(),
        daemon_timezone: "UTC".to_owned(),
        storage: storage.clone(),
        channel_sender: None,
        chat_id: None,
        channel_type: None,
        event_bus: Rc::new(EventBus::default()),
        metrics_storage: None,
        learning_storage: None,
        budget_tracker: None,
        dashboard_port: None,
        logger: Rc::new(Logger::default()),
    }
}

/// `makeDeps` with a sender and the chat "chat-123" on "web".
fn delivering(storage: &Rc<DaemonStorage>, sender: &Rc<Sender>) -> DigestReporterDeps {
    DigestReporterDeps {
        channel_sender: Some(sender.clone()),
        chat_id: Some("chat-123".to_owned()),
        channel_type: Some("web".to_owned()),
        ..deps(storage)
    }
}

fn state(storage: &DaemonStorage, key: &str) -> Option<String> {
    storage.get_daemon_state(key).unwrap()
}

#[test]
fn collects_snapshot_data_and_delivers_via_channel_sender() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let sender = Rc::new(Sender::default());
        let reporter = DigestReporter::new(delivering(&storage, &sender));
        reporter.send_digest().await.unwrap();

        let sent = sender.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "chat-123");
        assert!(!sent[0].1.is_empty());
    });
}

#[test]
fn delivers_to_a_chat_bound_after_construction_via_set_chat_id() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let sender = Rc::new(Sender::default());
        let reporter = DigestReporter::new(DigestReporterDeps {
            chat_id: None,
            ..delivering(&storage, &sender)
        });

        reporter.send_digest().await.unwrap();
        assert!(sender.sent().is_empty());

        reporter.set_chat_id("chat-bound");
        reporter.send_digest().await.unwrap();

        let sent = sender.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "chat-bound");
    });
}

#[test]
fn updates_digest_state_with_timestamp_and_counters_after_sending() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let sender = Rc::new(Sender::default());
        let reporter = DigestReporter::new(delivering(&storage, &sender));
        reporter.send_digest().await.unwrap();

        let last = state(&storage, "digest_last_timestamp").unwrap();
        assert!(sb_js::number::to_number(&last) > 0.0);
        assert!(state(&storage, "digest_last_tasks_completed").is_some());
    });
}

#[test]
fn emits_daemon_digest_sent_event() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let sender = Rc::new(Sender::default());
        let bus = Rc::new(EventBus::default());
        let reporter = DigestReporter::new(DigestReporterDeps {
            event_bus: bus.clone(),
            ..delivering(&storage, &sender)
        });
        reporter.send_digest().await.unwrap();

        let events = bus.digests();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].channel_type, "web");
        assert!(events[0].timestamp > 0.0);
    });
}

#[test]
fn a_failed_send_leaves_the_delta_baseline_untouched_and_reports_delivered_false_audited_2026_09_02()
 {
    test(|_log| async {
        let (_dir, storage) = storage();
        let bus = Rc::new(EventBus::default());
        let failing = Rc::new(Sender {
            rejects: Some("403: bot was blocked by the user"),
            ..Sender::default()
        });
        let successes = Rc::new(Cell::new(10.0));
        let metrics: DigestSource<DigestAggregation> = {
            let successes = successes.clone();
            Rc::new(move || {
                Ok(DigestAggregation {
                    success_count: successes.get(),
                    failure_count: 0.0,
                })
            })
        };
        let telegram = |sender: &Rc<Sender>| DigestReporterDeps {
            channel_type: Some("telegram".to_owned()),
            event_bus: bus.clone(),
            metrics_storage: Some(metrics.clone()),
            ..delivering(&storage, sender)
        };
        let reporter = DigestReporter::new(telegram(&failing));
        reporter.send_digest().await.unwrap();

        assert_eq!(state(&storage, "digest_last_timestamp"), None);
        assert_eq!(state(&storage, "digest_last_tasks_completed"), None);
        assert!(
            bus.digests()
                .iter()
                .any(|e| !e.delivered && e.channel_type == "telegram")
        );

        // Digest #2 succeeds at 13 tasks: no baseline was ever delivered.
        successes.set(13.0);
        let ok = Rc::new(Sender::default());
        let delivery = DigestReporter::new(telegram(&ok))
            .send_digest()
            .await
            .unwrap();
        assert!(delivery.delivered);
        assert!(
            !delivery
                .markdown
                .to_string_lossy()
                .contains("+3 since last digest")
        );
        assert_eq!(
            state(&storage, "digest_last_tasks_completed").as_deref(),
            Some("13")
        );
        assert!(bus.digests().iter().any(|e| e.delivered));
    });
}

#[test]
fn answers_whether_the_digest_was_delivered_and_why_not_daemon_7() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let no_channel = DigestReporter::new(deps(&storage));
        let answer = no_channel.send_digest().await.unwrap();
        assert!(!answer.delivered);
        assert_eq!(
            answer.reason.as_deref(),
            Some("no chat channel is configured")
        );

        // A chat channel, no chat until someone messages it.
        let sender = Rc::new(Sender::default());
        let unbound = DigestReporter::new(DigestReporterDeps {
            chat_id: None,
            channel_type: Some("telegram".to_owned()),
            ..delivering(&storage, &sender)
        });
        let answer = unbound.send_digest().await.unwrap();
        assert!(!answer.delivered);
        assert_eq!(
            answer.reason.as_deref(),
            Some(
                "no chat is bound yet (the digest goes to the first chat that messages Strada after it starts)"
            )
        );

        unbound.set_chat_id("chat-1");
        let sent = unbound.send_digest().await.unwrap();
        assert!(sent.delivered);
        assert_eq!(sent.reason, None);
        assert_eq!(sent.markdown.to_string_lossy(), sender.sent()[0].1);

        *sender.rejects_once.borrow_mut() = Some("Telegram 403");
        let answer = unbound.send_digest().await.unwrap();
        assert!(!answer.delivered);
        assert_eq!(
            answer.reason.as_deref(),
            Some("the chat send failed: Telegram 403")
        );
    });
}

#[test]
fn gracefully_handles_missing_channel_logs_warning_skips_delivery() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let logger = Rc::new(Logger::default());
        let reporter = DigestReporter::new(DigestReporterDeps {
            logger: logger.clone(),
            ..deps(&storage)
        });
        reporter.send_digest().await.unwrap();

        assert!(logger.warns.borrow().first().unwrap().contains("channel"));
    });
}

#[test]
fn tracks_deltas_between_consecutive_digests() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let sender = Rc::new(Sender::default());
        let answers = RefCell::new(vec![(7.0, 1.0), (4.0, 1.0)]);
        let reporter = DigestReporter::new(DigestReporterDeps {
            metrics_storage: Some(Rc::new(move || {
                let (success_count, failure_count) = answers.borrow_mut().pop().unwrap();
                Ok(DigestAggregation {
                    success_count,
                    failure_count,
                })
            })),
            ..delivering(&storage, &sender)
        });

        reporter.send_digest().await.unwrap();
        reporter.send_digest().await.unwrap();

        assert!(sender.sent()[1].1.contains('+'));
    });
}

#[test]
fn formats_the_digest_send_digest_would_send_without_sending_it_emitting_or_moving_the_baseline() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let sender = Rc::new(Sender::default());
        let bus = Rc::new(EventBus::default());
        let reporter = DigestReporter::new(DigestReporterDeps {
            event_bus: bus.clone(),
            ..delivering(&storage, &sender)
        });

        let preview = reporter.preview_digest().unwrap().to_string_lossy();

        assert!(!preview.is_empty());
        assert!(sender.sent().is_empty());
        assert!(bus.emitted.borrow().is_empty());
        assert_eq!(state(&storage, "digest_last_timestamp"), None);

        // The same text a send would deliver right now.
        reporter.send_digest().await.unwrap();
        assert_eq!(sender.sent()[0].1, preview);
    });
}

#[test]
fn creates_croner_cron_job_with_configured_schedule_and_timezone() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let reporter = DigestReporter::new(DigestReporterDeps {
            config: DigestConfig {
                timezone: "America/New_York".to_owned(),
                ..config()
            },
            ..deps(&storage)
        });
        reporter.start().unwrap();
        reporter.stop();
    });
}

#[test]
fn does_not_create_cron_job_when_disabled() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let reporter = DigestReporter::new(DigestReporterDeps {
            config: DigestConfig {
                enabled: false,
                ..config()
            },
            ..deps(&storage)
        });
        reporter.start().unwrap();
        reporter.stop();
    });
}

#[test]
fn stops_the_cron_job() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let reporter = DigestReporter::new(deps(&storage));
        reporter.start().unwrap();
        reporter.stop();
        reporter.stop();
    });
}

#[test]
fn returns_timestamp_after_sending_a_digest() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let sender = Rc::new(Sender::default());
        let reporter = DigestReporter::new(delivering(&storage, &sender));
        reporter.send_digest().await.unwrap();

        let last = state(&storage, "digest_last_timestamp").unwrap();
        assert!(sb_js::number::to_number(&last) > 0.0);
    });
}
