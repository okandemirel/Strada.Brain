//! `daemon/triggers/checklist-trigger.test.ts`.

#![allow(clippy::unwrap_used)]

mod triggers_b;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::{
    BaseTriggerDef, ChecklistItem, ChecklistPriority, ChecklistTriggerDef, ITrigger, TriggerState,
    TriggerStateStore, TriggerType,
};
use sb_daemon::daemon::triggers::checklist_trigger::ChecklistTrigger;
use sb_rt::date_now;
use triggers_b::{at, set_time, world};

fn def_with(items: Vec<ChecklistItem>, cooldown: Option<f64>) -> ChecklistTriggerDef {
    ChecklistTriggerDef {
        base: BaseTriggerDef {
            name: "test-checklist".to_owned(),
            action: "Review due items".into(),
            timeout: None,
            enabled: None,
            cooldown,
        },
        items,
    }
}

fn item(text: &str, checked: bool, priority: ChecklistPriority, schedule: &str) -> ChecklistItem {
    ChecklistItem {
        text: text.into(),
        checked,
        priority,
        schedule: (!schedule.is_empty()).then(|| schedule.to_owned()),
        multiline_description: None,
    }
}

/// An unchecked medium item.
fn plain(text: &str) -> ChecklistItem {
    item(text, false, ChecklistPriority::Medium, "")
}

fn timed(text: &str, schedule: &str) -> ChecklistItem {
    item(text, false, ChecklistPriority::Medium, schedule)
}

fn done(text: &str, schedule: &str) -> ChecklistItem {
    item(text, true, ChecklistPriority::Medium, schedule)
}

fn trigger(items: Vec<ChecklistItem>, zone: Option<&str>) -> ChecklistTrigger {
    ChecklistTrigger::new(&def_with(items, None), zone).unwrap()
}

fn utc(items: Vec<ChecklistItem>) -> ChecklistTrigger {
    trigger(items, Some("UTC"))
}

fn fires(trigger: &ChecklistTrigger, now: f64) -> bool {
    trigger.should_fire(now).unwrap()
}

fn fired(trigger: &ChecklistTrigger, now: f64) {
    trigger.on_fired(now).unwrap();
}

fn texts(trigger: &ChecklistTrigger) -> Vec<String> {
    let due = trigger.due_items().unwrap();
    due.iter().map(|i| i.text.to_string_lossy()).collect()
}

fn description(trigger: &ChecklistTrigger) -> String {
    trigger.metadata().description.to_string_lossy()
}

fn next_hour(trigger: &ChecklistTrigger) -> f64 {
    let next = trigger.get_next_run().unwrap().unwrap();
    (next / 3_600_000.0).floor() % 24.0
}

#[test]
fn checklist_trigger_preview_fire_description_returns_exactly_what_on_fired_will_publish_without_recording_the_fire_audited_2026_09_02()
 {
    world(async {
        set_time(3.0, 8.0, 10.0, 0.0, 0.0);
        let t = utc(vec![item(
            "Rotate keys",
            false,
            ChecklistPriority::High,
            "",
        )]);
        let now = date_now();
        assert!(fires(&t, now));

        let preview = t.preview_fire_description(now).unwrap().unwrap();
        assert_eq!(description(&t), "Review due items");
        assert!(fires(&t, now));

        fired(&t, now);
        assert_eq!(t.metadata().description, preview);
        assert!(preview.to_string_lossy().contains("[high] Rotate keys"));
    });
}

#[test]
fn checklist_trigger_carries_the_heartbeat_md_cooldown_into_metadata_and_keeps_it_across_on_fired_audited_2026_09_02()
 {
    world(async {
        set_time(3.0, 8.0, 10.0, 0.0, 0.0);
        let def = def_with(vec![plain("Rotate keys")], Some(3600.0));
        let t = ChecklistTrigger::new(&def, Some("UTC")).unwrap();
        assert_eq!(t.metadata().cooldown_seconds, Some(3600.0));

        let now = date_now();
        assert!(fires(&t, now));
        fired(&t, now);

        assert_eq!(t.metadata().cooldown_seconds, Some(3600.0));
    });
}

#[test]
fn checklist_trigger_metadata_has_correct_name_type_and_initial_description() {
    world(async {
        let t = trigger(vec![plain("Task A")], None);
        assert_eq!(t.metadata().name, "test-checklist");
        assert_eq!(t.metadata().r#type, TriggerType::Checklist);
        assert_eq!(description(&t), "Review due items");
    });
}

#[test]
fn checklist_trigger_should_fire_returns_true_when_unchecked_item_with_matching_cron_is_due() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![timed("Daily standup", "0 9 * * *")]);
        assert!(fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_should_fire_returns_false_when_unchecked_item_cron_does_not_match() {
    world(async {
        set_time(3.0, 9.0, 10.0, 0.0, 0.0);
        let t = utc(vec![timed("Daily standup", "0 9 * * *")]);
        assert!(!fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_fires_a_scheduled_item_on_a_drifting_heartbeat_once_per_occurrence() {
    world(async {
        set_time(3.0, 9.0, 8.0, 57.0, 17.0);
        let t = utc(vec![timed("Daily standup notes", "0 9 * * *")]);
        let mut fired_at = Vec::new();
        for (hour, minute) in [(8.0, 58.0), (8.0, 59.0), (9.0, 0.0), (9.0, 1.0), (9.0, 2.0)] {
            let now = at(3.0, 9.0, hour, minute, 17.0);
            if fires(&t, now) {
                fired_at.push((hour, minute));
                fired(&t, now);
            }
        }
        assert_eq!(fired_at, vec![(9.0, 0.0)]);
    });
}

#[test]
fn checklist_trigger_gives_a_scheduled_item_s_occurrence_back_when_the_fire_never_became_work() {
    world(async {
        set_time(3.0, 9.0, 8.0, 59.0, 17.0);
        let t = utc(vec![timed("Daily standup notes", "0 9 * * *")]);
        let now = at(3.0, 9.0, 9.0, 0.0, 17.0);
        assert!(fires(&t, now));
        fired(&t, now);
        t.on_submit_failed(now).unwrap();
        assert!(fires(&t, at(3.0, 9.0, 9.0, 1.0, 17.0)));
    });
}

#[test]
fn checklist_trigger_should_fire_returns_false_for_checked_items_regardless_of_schedule() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![done("Done task", "0 9 * * *")]);
        assert!(!fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_items_without_schedule_fire_on_every_evaluation_with_minute_dedup() {
    world(async {
        set_time(3.0, 9.0, 10.0, 0.0, 0.0);
        let t = utc(vec![plain("Unscheduled task")]);
        assert!(fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_should_fire_returns_false_after_on_fired_in_the_same_minute() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![timed("Daily standup", "0 9 * * *")]);
        assert!(fires(&t, date_now()));
        fired(&t, date_now());

        set_time(3.0, 9.0, 9.0, 0.0, 30.0);
        assert!(!fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_should_fire_returns_true_again_in_the_next_matching_minute() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![timed("Every minute task", "* * * * *")]);
        assert!(fires(&t, date_now()));
        fired(&t, date_now());

        set_time(3.0, 9.0, 9.0, 1.0, 0.0);
        assert!(fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_multiple_unchecked_due_items_all_included_in_due_items() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![
            timed("Task A", "0 9 * * *"),
            timed("Task B", "0 9 * * *"),
            timed("Task C", "0 10 * * *"),
        ]);
        assert!(fires(&t, date_now()));
        let due = texts(&t);
        assert_eq!(due.len(), 2);
        assert!(due.contains(&"Task A".to_owned()));
        assert!(due.contains(&"Task B".to_owned()));
    });
}

#[test]
fn checklist_trigger_priority_is_preserved_in_due_items_high_medium_low() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![
            item("Critical bug", false, ChecklistPriority::High, "0 9 * * *"),
            item("Review PR", false, ChecklistPriority::Low, "0 9 * * *"),
        ]);
        fires(&t, date_now());
        let due = t.due_items().unwrap();
        assert_eq!(due[0].priority, ChecklistPriority::High);
        assert_eq!(due[1].priority, ChecklistPriority::Low);
    });
}

#[test]
fn checklist_trigger_on_fired_updates_description_with_due_item_list_and_priorities() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![
            item("Fix login bug", false, ChecklistPriority::High, "0 9 * * *"),
            timed("Review PR queue", "0 9 * * *"),
        ]);
        fires(&t, date_now());
        fired(&t, date_now());

        let desc = description(&t);
        assert!(desc.contains("Checklist items due"));
        assert!(desc.contains("[high] Fix login bug"));
        assert!(desc.contains("[medium] Review PR queue"));
    });
}

#[test]
fn checklist_trigger_get_next_run_returns_earliest_scheduled_time_across_unchecked_items() {
    world(async {
        set_time(3.0, 9.0, 8.0, 30.0, 0.0);
        let t = utc(vec![
            timed("First", "0 10 * * *"),
            timed("Second", "0 9 * * *"),
        ]);
        assert_eq!(next_hour(&t), 9.0);
    });
}

#[test]
fn checklist_trigger_get_next_run_returns_null_when_no_items_have_schedules() {
    world(async {
        set_time(3.0, 9.0, 8.0, 30.0, 0.0);
        let t = utc(vec![plain("Unscheduled")]);
        assert_eq!(t.get_next_run().unwrap(), None);
    });
}

#[test]
fn checklist_trigger_get_next_run_skips_checked_items() {
    world(async {
        set_time(3.0, 9.0, 8.0, 30.0, 0.0);
        let t = utc(vec![
            done("Done", "0 9 * * *"),
            timed("Active", "0 10 * * *"),
        ]);
        assert_eq!(next_hour(&t), 10.0);
    });
}

#[test]
fn checklist_trigger_get_state_returns_active() {
    world(async {
        let t = trigger(vec![], None);
        assert_eq!(t.get_state(), TriggerState::Active);
    });
}

#[test]
fn checklist_trigger_dispose_is_a_no_op_and_does_not_throw() {
    world(async {
        let t = trigger(vec![], None);
        t.dispose().unwrap().await.unwrap();
    });
}

#[test]
fn checklist_trigger_empty_items_list_should_fire_always_returns_false() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![]);
        assert!(!fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_all_items_checked_should_fire_always_returns_false() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![done("A", "0 9 * * *"), done("B", "")]);
        assert!(!fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_mixed_items_fires_for_unchecked_items_only() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![
            done("Checked with schedule", "0 9 * * *"),
            timed("Unchecked with schedule", "0 9 * * *"),
            done("Checked no schedule", ""),
            plain("Unchecked no schedule"),
        ]);
        assert!(fires(&t, date_now()));
        assert_eq!(
            texts(&t),
            vec!["Unchecked with schedule", "Unchecked no schedule"]
        );
    });
}

#[test]
fn checklist_trigger_update_items_replaces_items_and_rebuilds_cron_map() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![timed("Old task", "0 10 * * *")]);
        assert!(!fires(&t, date_now()));

        t.update_items(vec![timed("New task", "0 9 * * *")])
            .unwrap();
        assert!(fires(&t, date_now()));
        assert_eq!(texts(&t)[0], "New task");
    });
}

#[test]
fn checklist_trigger_update_items_clears_last_fired_tracking() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![timed("Task", "0 9 * * *")]);
        fires(&t, date_now());
        fired(&t, date_now());
        assert!(!fires(&t, date_now()));

        t.update_items(vec![timed("Task", "0 9 * * *")]).unwrap();
        assert!(fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_timezone_support_items_fire_at_correct_local_time() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = trigger(
            vec![timed("Istanbul noon task", "0 12 * * *")],
            Some("Europe/Istanbul"),
        );
        assert!(fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_timezone_item_does_not_fire_at_wrong_local_time() {
    world(async {
        set_time(3.0, 9.0, 8.0, 0.0, 0.0);
        let t = trigger(
            vec![timed("Istanbul noon task", "0 12 * * *")],
            Some("Europe/Istanbul"),
        );
        assert!(!fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_get_due_items_returns_empty_array_when_no_items_are_due() {
    world(async {
        set_time(3.0, 9.0, 10.0, 0.0, 0.0);
        let t = utc(vec![timed("Not due", "0 9 * * *")]);
        fires(&t, date_now());
        assert!(texts(&t).is_empty());
    });
}

#[test]
fn checklist_trigger_unscheduled_items_fire_only_once_even_across_different_minutes() {
    world(async {
        set_time(3.0, 9.0, 10.0, 0.0, 0.0);
        let t = utc(vec![plain("One-shot task")]);
        assert!(fires(&t, date_now()));
        fired(&t, date_now());

        set_time(3.0, 9.0, 10.0, 1.0, 0.0);
        assert!(!fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_unscheduled_items_fire_again_after_update_items_resets_tracking() {
    world(async {
        set_time(3.0, 9.0, 10.0, 0.0, 0.0);
        let t = utc(vec![plain("Repeatable after update")]);
        assert!(fires(&t, date_now()));
        fired(&t, date_now());

        set_time(3.0, 9.0, 10.0, 1.0, 0.0);
        assert!(!fires(&t, date_now()));

        t.update_items(vec![plain("Repeatable after update")])
            .unwrap();
        assert!(fires(&t, date_now()));
    });
}

#[test]
fn checklist_trigger_on_fired_with_no_due_items_does_not_change_description() {
    world(async {
        set_time(3.0, 9.0, 10.0, 0.0, 0.0);
        let t = utc(vec![timed("Not due", "0 9 * * *")]);
        let before = description(&t);
        fires(&t, date_now());
        fired(&t, date_now());
        assert_eq!(description(&t), before);
    });
}

#[test]
fn checklist_trigger_update_items_resets_due_items_to_empty() {
    world(async {
        set_time(3.0, 9.0, 9.0, 0.0, 0.0);
        let t = utc(vec![timed("Task", "0 9 * * *")]);
        fires(&t, date_now());
        assert_eq!(texts(&t).len(), 1);

        t.update_items(vec![]).unwrap();
        assert!(texts(&t).is_empty());
    });
}

#[test]
fn checklist_trigger_get_next_run_returns_null_when_all_scheduled_items_are_checked() {
    world(async {
        set_time(3.0, 9.0, 8.0, 30.0, 0.0);
        let t = utc(vec![
            done("Done A", "0 9 * * *"),
            done("Done B", "0 10 * * *"),
        ]);
        assert_eq!(t.get_next_run().unwrap(), None);
    });
}

#[test]
fn checklist_trigger_gives_an_unscheduled_item_back_when_the_fire_never_became_work_codex_2026_09_13_ag_12()
 {
    world(async {
        let t = utc(vec![plain("Rotate keys")]);
        let now = date_now();
        assert!(fires(&t, now));
        fired(&t, now);
        assert!(!fires(&t, now + 60_000.0));

        t.on_submit_failed(now).unwrap();
        assert!(fires(&t, now + 120_000.0));
        fired(&t, now + 120_000.0);
        assert!(!fires(&t, now + 180_000.0));
    });
}

#[derive(Default)]
struct Store(RefCell<HashMap<String, String>>);

impl TriggerStateStore for Store {
    fn get(&self, key: &str) -> Result<Option<String>, AppError> {
        Ok(self.0.borrow().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.0.borrow_mut().insert(key.to_owned(), value.to_owned());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), AppError> {
        self.0.borrow_mut().remove(key);
        Ok(())
    }
}

#[test]
fn checklist_trigger_persists_an_unscheduled_item_s_fire_and_gives_the_mark_back_when_the_fire_never_became_work_tsk_11()
 {
    world(async {
        let store = Rc::new(Store::default());
        let now = date_now();
        let attached = || {
            let t = utc(vec![plain("Rotate keys")]);
            t.attach_state_store(store.clone()).unwrap();
            t
        };

        let first = attached();
        assert!(fires(&first, now));
        fired(&first, now);
        first.on_submit_failed(now).unwrap();
        // Not consumed: a new process still owes it.
        let second = attached();
        assert!(fires(&second, now));
        fired(&second, now);

        let third = attached();
        assert!(!fires(&third, now + 60_000.0));
    });
}
