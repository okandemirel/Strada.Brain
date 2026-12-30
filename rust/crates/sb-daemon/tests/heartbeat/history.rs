//! What a fire writes into the history, and the history's pruning.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::daemon::reporting::notification_types::TriggerFireResult;
use sb_daemon::daemon::dedup::trigger_deduplicator::TriggerDeduplicator;
use sb_records::daemon::daemon_storage::TriggerFireInsert;

use super::support::*;
use crate::triggers_b::world;

fn old_fire(rig: &Rig, name: &str, timestamp: f64) {
    rig.storage
        .insert_trigger_fire_history(&TriggerFireInsert {
            trigger_name: name.to_owned(),
            result: TriggerFireResult::Success,
            duration_ms: None,
            task_id: None,
            timestamp,
        })
        .unwrap();
}

/// Well past the thirty days of the default retention at every tick of a case.
fn expired(rig: &Rig, rows: u32) {
    for _ in 0..rows {
        old_fire(rig, "old", sb_rt::date_now() - 31.0 * DAY_MS);
    }
}

#[test]
fn calls_insert_trigger_fire_history_with_success_after_trigger_fires() {
    world(async {
        let rig = Rig::new();
        rig.trigger("history-success", true);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        let history = rig.history();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].trigger_name, "history-success");
        assert_eq!(history[0].result, "success");
        assert_eq!(history[0].task_id.as_deref(), Some("task_1"));
        assert_eq!(history[0].duration_ms, None);
        assert!(history[0].timestamp > 0.0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn calls_insert_trigger_fire_history_with_failure_when_trigger_throws() {
    world(async {
        let rig = Rig::new();
        let mut stub = Stub::new("history-failure", true);
        stub.check_error = Some("trigger error");
        rig.register(stub);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        let history = rig.history();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].trigger_name, "history-failure");
        assert_eq!(history[0].result, "failure");
        assert_eq!(history[0].task_id, None);
        assert_eq!(history[0].duration_ms, None);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn calls_insert_trigger_fire_history_with_deduplicated_when_suppressed() {
    world(async {
        let mut rig = Rig::new();
        let mut stub = Stub::new("history-dedup", true);
        stub.cooldown_seconds = Some(600.0);
        rig.register(stub);
        // It fired just now, so its cooldown suppresses the next fire.
        let deduplicator = Rc::new(TriggerDeduplicator::default());
        deduplicator.record_fired(
            "history-dedup",
            &"Trigger: history-dedup".into(),
            sb_rt::date_now(),
            600_000.0,
        );
        rig.deduplicator = Some(deduplicator);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        let history = rig.history();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].trigger_name, "history-dedup");
        assert_eq!(history[0].result, "deduplicated");
        assert_eq!(history[0].task_id, None);
        assert_eq!(history[0].duration_ms, None);
        assert_eq!(rig.submitted(), 0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn tick_calls_prune_trigger_fire_history_by_age_before_trigger_evaluation() {
    world(async {
        let rig = Rc::new(Rig::new());
        let trigger = rig.trigger("prune-order", false);
        expired(&rig, 1);
        // `getActive` reads each trigger's state: were the old row gone by then?
        let pruned_first: Rc<Cell<Option<bool>>> = Rc::default();
        let (seen, storage) = (pruned_first.clone(), Rc::downgrade(&rig));
        *trigger.on_state.borrow_mut() = Some(Box::new(move || {
            if seen.get().is_none() {
                let rig = storage.upgrade().unwrap();
                seen.set(Some(rig.history().is_empty()));
            }
        }));

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert_eq!(pruned_first.get(), Some(true));
        heartbeat.stop().unwrap();
    });
}

#[test]
fn tick_uses_trigger_fire_retention_days_as_retention_ms() {
    world(async {
        let mut rig = Rig::new();
        rig.config.trigger_fire_retention_days = 7.0;
        let heartbeat = rig.started();
        let cutoff = sb_rt::date_now() + INTERVAL_MS - 7.0 * DAY_MS;
        old_fire(&rig, "older", cutoff - 1000.0);
        old_fire(&rig, "newer", cutoff + 1000.0);

        advance(INTERVAL_MS + 10.0).await;

        let left: Vec<String> = rig.history().into_iter().map(|r| r.trigger_name).collect();
        assert_eq!(left, ["newer"]);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn when_pruned_count_is_positive_emits_daemon_maintenance_event() {
    world(async {
        let rig = Rig::new();
        expired(&rig, 5);
        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert!(matches!(
            rig.events.named("daemon:maintenance").as_slice(),
            [DaemonEvent::DaemonMaintenance(e)]
                if e.r#type == "trigger_history_pruned" && e.count == 5.0
        ));
        heartbeat.stop().unwrap();
    });
}

#[test]
fn when_pruned_count_is_0_no_maintenance_event_is_emitted_and_no_log_output() {
    world(async {
        let rig = Rig::new();
        let heartbeat = rig.started();
        clear_log();
        advance(INTERVAL_MS + 10.0).await;

        assert_eq!(rig.events.named("daemon:tick").len(), 1);
        assert!(rig.events.named("daemon:maintenance").is_empty());
        let prune_logs: Vec<String> = logged("debug")
            .into_iter()
            .filter(|line| line.split(" {").next().unwrap().contains("prune"))
            .collect();
        assert_eq!(prune_logs, Vec::<String>::new());
        heartbeat.stop().unwrap();
    });
}

#[test]
fn when_pruning_throws_tick_logs_warn_and_continues_to_trigger_evaluation() {
    world(async {
        let rig = Rig::new();
        expired(&rig, 1);
        rig.sql(
            "CREATE TRIGGER no_prune BEFORE DELETE ON trigger_fire_history \
             BEGIN SELECT RAISE(ABORT, 'pruning failed'); END",
        );
        let trigger = rig.trigger("after-prune-fail", false);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert!(logged("warn").iter().any(|line| {
            line.starts_with("Failed to prune trigger fire history")
                && line.contains(r#""error":""#)
                && line.contains("pruning failed")
        }));
        assert!(trigger.asked.get() > 0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn emits_debug_level_log_when_entries_are_actually_pruned() {
    world(async {
        let rig = Rig::new();
        expired(&rig, 3);
        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert!(logged("debug").iter().any(|line| {
            line.starts_with("Trigger fire history pruned") && line.contains(r#""count":3"#)
        }));
        heartbeat.stop().unwrap();
    });
}
