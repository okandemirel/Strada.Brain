//! `daemon/reporting/quiet-hours.test.ts`.

#![allow(clippy::unwrap_used)]

mod units_dmn2;

use sb_contracts::config::subsystem_config_types::{QuietHoursConfig, UrgencyLevel};
use sb_contracts::daemon::reporting::notification_types::NotificationPayload;
use sb_daemon::daemon::reporting::quiet_hours::QuietHoursManager;
use sb_records::daemon::daemon_storage::DaemonStorage;
use std::rc::Rc;
use units_dmn2::{storage, test};

fn config() -> QuietHoursConfig {
    QuietHoursConfig {
        enabled: true,
        start_hour: 22.0,
        end_hour: 8.0,
        timezone: "UTC".to_owned(),
        buffer_max: 100.0,
    }
}

fn manager(config: QuietHoursConfig, storage: &Rc<DaemonStorage>) -> QuietHoursManager {
    QuietHoursManager::new(config, storage.clone())
}

/// `new Date(iso).getTime()`, for 2026-03-10.
fn march_10(hour: f64) -> f64 {
    // 2026-03-10T00:00:00Z.
    1_773_100_800_000.0 + hour * 3_600_000.0
}

fn quiet_at(config: QuietHoursConfig, hour: f64, expected: bool) {
    test(move |_log| async move {
        let (_dir, storage) = storage();
        let at = march_10(hour);
        assert_eq!(
            manager(config, &storage).is_quiet_hours(Some(at)).unwrap(),
            expected
        );
    });
}

fn bypasses(level: UrgencyLevel, expected: bool) {
    test(move |_log| async move {
        let (_dir, storage) = storage();
        assert_eq!(manager(config(), &storage).should_bypass(level), expected);
    });
}

fn note(level: UrgencyLevel, title: &str, timestamp: f64) -> NotificationPayload {
    NotificationPayload {
        level,
        title: title.into(),
        message: "m".into(),
        action_hint: None,
        source_event: None,
        timestamp,
        chat_id: None,
        channel_type: None,
    }
}

#[test]
fn returns_true_for_23_00_when_range_is_22_00_08_00_overnight() {
    quiet_at(config(), 23.0, true);
}

#[test]
fn returns_false_for_10_00_when_range_is_22_00_08_00() {
    quiet_at(config(), 10.0, false);
}

#[test]
fn returns_true_for_02_00_when_range_is_22_00_08_00_overnight_past_midnight() {
    quiet_at(config(), 2.0, true);
}

#[test]
fn returns_false_when_disabled_enabled_false() {
    let disabled = QuietHoursConfig {
        enabled: false,
        ..config()
    };
    quiet_at(disabled, 23.0, false);
}

#[test]
fn returns_true_for_critical_urgency() {
    bypasses(UrgencyLevel::Critical, true);
}

#[test]
fn returns_false_for_high_urgency() {
    bypasses(UrgencyLevel::High, false);
}

#[test]
fn returns_false_for_low_urgency() {
    bypasses(UrgencyLevel::Low, false);
}

#[test]
fn persists_to_sqlite_via_daemon_storage() {
    test(|_log| async {
        let (_dir, storage) = storage();
        manager(config(), &storage)
            .buffer_notification(&NotificationPayload {
                title: "Budget warning".into(),
                message: "Budget at 80%".into(),
                action_hint: Some("Run: strata daemon budget reset".into()),
                source_event: Some("daemon:budget_warning".to_owned()),
                ..note(UrgencyLevel::Medium, "", sb_rt::date_now())
            })
            .unwrap();
        let buffered = storage.get_buffered_notifications().unwrap();
        assert_eq!(buffered.len(), 1);
        assert_eq!(buffered[0].title.to_string_lossy(), "Budget warning");
    });
}

#[test]
fn prunes_buffer_when_full_protecting_high_critical() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let mgr = manager(
            QuietHoursConfig {
                buffer_max: 3.0,
                ..config()
            },
            &storage,
        );
        // Insert 2 low + 1 high, then a 4th that triggers the prune.
        for (level, title, at) in [
            (UrgencyLevel::Low, "L1", 1.0),
            (UrgencyLevel::Low, "L2", 2.0),
            (UrgencyLevel::High, "H1", 3.0),
            (UrgencyLevel::Low, "L3", 4.0),
        ] {
            mgr.buffer_notification(&note(level, title, at)).unwrap();
        }
        let buffered = storage.get_buffered_notifications().unwrap();
        assert_eq!(buffered.len(), 3);
        assert!(buffered.iter().any(|n| n.title.to_string_lossy() == "H1"));
    });
}

#[test]
fn returns_all_buffered_sorted_by_urgency_critical_first_then_timestamp() {
    test(|_log| async {
        let (_dir, storage) = storage();
        let mgr = manager(config(), &storage);
        for (level, title, at) in [
            (UrgencyLevel::Low, "L1", 100.0),
            (UrgencyLevel::High, "H1", 200.0),
            (UrgencyLevel::Low, "L2", 300.0),
            (UrgencyLevel::Critical, "C1", 150.0),
        ] {
            mgr.buffer_notification(&note(level, title, at)).unwrap();
        }
        let drained = mgr.drain_buffer().unwrap();
        let titles: Vec<String> = drained.iter().map(|n| n.title.to_string_lossy()).collect();
        assert_eq!(titles, ["C1", "H1", "L1", "L2"]);
        assert!(storage.get_buffered_notifications().unwrap().is_empty());
    });
}
