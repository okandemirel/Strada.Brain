//! `daemon/triggers/cron-trigger.test.ts`, case by case. The dates are those of the original
//! moved to 2093, where 9 March is a Monday again: the test clock only goes forward.

#![allow(clippy::unwrap_used)]

mod common;
mod support_a;

use common::world::set_clock;
use sb_contracts::daemon::daemon_types::{ITrigger, TriggerMetadata, TriggerState, TriggerType};
use sb_daemon::daemon::triggers::cron_trigger::CronTrigger;
use sb_rt::date_now;
use support_a::frozen;

fn at(rest: &str) -> f64 {
    let ms = sb_js::date::parse(&format!("2093-{rest}Z"));
    assert!(ms.is_finite(), "{rest}");
    ms
}

fn new_trigger(expression: &str, zone: &str) -> Result<CronTrigger, sb_contracts::AppError> {
    let metadata = TriggerMetadata {
        name: "test-trigger".to_owned(),
        description: "Test trigger".into(),
        r#type: TriggerType::Cron,
        cooldown_seconds: None,
    };
    CronTrigger::new(metadata, expression, Some(zone))
}

fn trigger(expression: &str) -> CronTrigger {
    new_trigger(expression, "UTC").unwrap()
}

fn fires(t: &CronTrigger, now: f64) -> bool {
    t.should_fire(now).unwrap()
}

#[test]
fn should_fire_returns_true_when_croner_matches_the_current_minute() {
    frozen(|| {
        set_clock(at("03-09T09:00:00"));
        let t = trigger("0 9 * * *");
        assert!(fires(&t, date_now()));
    });
}

#[test]
fn fires_for_an_occurrence_that_fell_between_two_looks() {
    frozen(|| {
        set_clock(at("03-09T02:59:00"));
        let t = trigger("0 3 * * *");
        assert!(!fires(&t, at("03-09T02:59:50")));
        assert!(fires(&t, at("03-09T03:01:10")));
    });
}

#[test]
fn does_not_fire_for_an_occurrence_that_has_not_happened_nor_twice_for_one() {
    frozen(|| {
        set_clock(at("03-09T01:00:00"));
        let t = trigger("0 3 * * *");
        assert!(!fires(&t, at("03-09T02:00:00")));
        assert!(!fires(&t, at("03-09T02:30:00")));
        assert!(fires(&t, at("03-09T03:01:10")));
        t.on_fired(at("03-09T03:01:10")).unwrap();
        assert!(!fires(&t, at("03-09T03:02:10")));
    });
}

#[test]
fn a_daemon_that_was_down_for_a_week_runs_the_last_occurrence_not_every_one() {
    frozen(|| {
        set_clock(at("03-01T02:50:00"));
        let t = trigger("0 3 * * *");
        assert!(fires(&t, at("03-01T03:00:30")));
        t.on_fired(at("03-01T03:00:30")).unwrap();
        assert!(!fires(&t, at("03-09T09:00:00")));
        assert!(fires(&t, at("03-10T03:00:20")));
    });
}

#[test]
fn fires_once_for_an_occurrence_it_matched_not_again_on_the_next_look() {
    frozen(|| {
        set_clock(at("03-09T02:59:00"));
        let t = trigger("0 * * * *");
        assert!(fires(&t, at("03-09T03:00:00.300")));
        t.on_fired(at("03-09T03:00:00.300")).unwrap();
        assert!(!fires(&t, at("03-09T03:01:00.300")));
    });
}

#[test]
fn fires_on_a_drifting_heartbeat_whose_ticks_never_land_on_second_00() {
    frozen(|| {
        set_clock(at("03-09T08:57:17"));
        let t = trigger("0 9 * * *");
        let mut fired = Vec::new();
        for tick in ["08:58:17", "08:59:17", "09:00:17", "09:01:17", "09:02:17"] {
            let now = at(&format!("03-09T{tick}"));
            if fires(&t, now) {
                fired.push(tick);
                t.on_fired(now).unwrap();
            }
        }
        assert_eq!(fired, ["09:00:17"]);
    });
}

#[test]
fn gives_the_occurrence_back_when_the_fire_never_became_work() {
    frozen(|| {
        set_clock(at("03-09T08:59:17"));
        let t = trigger("0 9 * * *");
        let first = at("03-09T09:00:17");
        assert!(fires(&t, first));
        t.on_fired(first).unwrap();
        t.on_submit_failed(first).unwrap();
        assert!(fires(&t, at("03-09T09:01:17")));
    });
}

#[test]
fn should_fire_returns_false_when_croner_does_not_match() {
    frozen(|| {
        set_clock(at("03-09T10:30:00"));
        let t = trigger("0 9 * * *");
        assert!(!fires(&t, date_now()));
    });
}

#[test]
fn should_fire_returns_false_if_already_fired_in_the_same_minute() {
    frozen(|| {
        set_clock(at("03-09T09:00:00"));
        let t = trigger("0 9 * * *");
        assert!(fires(&t, date_now()));
        t.on_fired(date_now()).unwrap();
        set_clock(at("03-09T09:00:30"));
        assert!(!fires(&t, date_now()));
    });
}

#[test]
fn on_fired_updates_last_fired_subsequent_should_fire_for_same_minute_returns_false() {
    frozen(|| {
        set_clock(at("03-09T09:00:00"));
        let t = trigger("0 9 * * *");
        t.on_fired(date_now()).unwrap();
        set_clock(at("03-09T09:00:45"));
        assert!(!fires(&t, date_now()));
        set_clock(at("03-10T09:00:00"));
        assert!(fires(&t, date_now()));
    });
}

#[test]
fn get_next_run_returns_the_next_scheduled_time_from_croner() {
    frozen(|| {
        set_clock(at("03-09T08:30:00"));
        let t = trigger("0 9 * * *");
        assert_eq!(t.get_next_run().unwrap(), Some(at("03-09T09:00:00")));
    });
}

#[test]
fn get_state_returns_active_by_default() {
    frozen(|| {
        set_clock(at("03-09T09:00:00"));
        assert_eq!(trigger("0 9 * * *").get_state(), TriggerState::Active);
    });
}

#[test]
fn timezone_parameter_is_passed_to_croner() {
    frozen(|| {
        set_clock(at("03-09T09:00:00"));
        let utc = trigger("0 9 * * *");
        let istanbul = new_trigger("0 12 * * *", "Europe/Istanbul").unwrap();
        assert!(fires(&utc, date_now()));
        assert!(fires(&istanbul, date_now()));
    });
}

#[test]
fn constructor_with_invalid_cron_expression_throws() {
    frozen(|| {
        assert!(new_trigger("not-valid-cron", "UTC").is_err());
    });
}
