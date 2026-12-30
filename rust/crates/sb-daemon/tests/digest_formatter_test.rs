//! `daemon/reporting/digest-formatter.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_daemon::daemon::reporting::digest_formatter::{
    DigestDeltas, DigestError, DigestSnapshot, DigestTrigger, GoalProgress, format_digest,
    truncate_for_channel,
};
use sb_js::JsString;

const URL: &str = "http://localhost:3100";

/// `makeSnapshot()`.
fn snapshot() -> DigestSnapshot {
    DigestSnapshot {
        dashboard_url: URL.to_owned(),
        ..DigestSnapshot::default()
    }
}

fn trigger(name: &str, fire_count: f64) -> DigestTrigger {
    DigestTrigger {
        name: name.into(),
        fire_count,
        last_result: "success".into(),
    }
}

fn error(message: &str) -> DigestError {
    DigestError {
        message: message.into(),
        timestamp: sb_rt::date_now(),
    }
}

fn format(snapshot: &DigestSnapshot, deltas: &DigestDeltas) -> String {
    format_digest(snapshot, deltas).to_string_lossy()
}

fn contains(md: &str, wanted: &[&str]) {
    for part in wanted {
        assert!(md.contains(part), "{part:?} is not in {md:?}");
    }
}

#[test]
fn produces_markdown_with_tl_dr_errors_triggers_tasks_learning_budget_and_dashboard_link() {
    let snapshot = DigestSnapshot {
        errors: vec![error("Task \"analyze Unity logs\" failed (timeout)")],
        triggers: vec![
            trigger("Watch Unity scripts", 4.0),
            trigger("Daily backup", 1.0),
        ],
        tasks_completed: 3.0,
        tasks_failed: 1.0,
        instincts_learned: 2.0,
        instincts_promoted: 1.0,
        total_active_instincts: 12.0,
        budget_used: Some(2.1),
        budget_limit: Some(5.0),
        goal_progress: Some(GoalProgress {
            active: 1.0,
            completed: 2.0,
            failed: 0.0,
        }),
        ..snapshot()
    };
    let deltas = DigestDeltas {
        task_delta: Some(2.0),
        instinct_delta: Some(3.0),
        budget_delta: Some(0.85),
        ..DigestDeltas::default()
    };

    contains(
        &format(&snapshot, &deltas),
        &[
            "3 tasks done",
            "1 error",
            "$2.10",
            "**Errors & Failures**",
            "analyze Unity logs",
            "**Trigger Activity**",
            "'Watch Unity scripts' fired 4 times",
            "'Daily backup' fired 1 time",
            "**Tasks**",
            "3 completed",
            "1 failed",
            "**Learning**",
            "2 new instincts",
            "**Budget**",
            "$2.10 / $5.00",
            "**Goals**",
            "Dashboard: http://localhost:3100",
        ],
    );
}

#[test]
fn skips_budget_section_when_budget_is_not_configured() {
    let snapshot = DigestSnapshot {
        tasks_completed: 1.0,
        ..snapshot()
    };
    let md = format(&snapshot, &DigestDeltas::default());
    assert!(!md.contains("**Budget**"));
    contains(&md, &["Dashboard: http://localhost:3100"]);
}

#[test]
fn skips_trigger_section_when_no_triggers_exist() {
    let snapshot = DigestSnapshot {
        tasks_completed: 1.0,
        triggers: Vec::new(),
        ..snapshot()
    };
    let md = format(&snapshot, &DigestDeltas::default());
    assert!(!md.contains("**Trigger Activity**"));
}

#[test]
fn produces_all_quiet_one_liner_when_no_activity() {
    let md = format(&snapshot(), &DigestDeltas::default());
    contains(&md, &["All quiet", "Dashboard: http://localhost:3100"]);
    for section in ["**Errors & Failures**", "**Trigger Activity**", "**Tasks**"] {
        assert!(!md.contains(section));
    }
}

#[test]
fn places_errors_section_before_other_sections() {
    let snapshot = DigestSnapshot {
        errors: vec![error("Something broke")],
        tasks_completed: 2.0,
        triggers: vec![trigger("Test trigger", 1.0)],
        ..snapshot()
    };
    let md = format(&snapshot, &DigestDeltas::default());
    let errors = md.find("**Errors & Failures**").unwrap();
    let triggers = md.find("**Trigger Activity**").unwrap();
    let tasks = md.find("**Tasks**").unwrap();
    assert!(errors < triggers);
    assert!(errors < tasks);
}

#[test]
fn uses_named_triggers_with_fire_counts() {
    let snapshot = DigestSnapshot {
        triggers: vec![trigger("Watch Unity scripts", 4.0)],
        ..snapshot()
    };
    contains(
        &format(&snapshot, &DigestDeltas::default()),
        &["'Watch Unity scripts' fired 4 times"],
    );
}

#[test]
fn shows_deltas_for_instincts_and_budget() {
    let snapshot = DigestSnapshot {
        tasks_completed: 5.0,
        instincts_learned: 2.0,
        total_active_instincts: 12.0,
        budget_used: Some(2.1),
        budget_limit: Some(5.0),
        ..snapshot()
    };
    let deltas = DigestDeltas {
        instinct_delta: Some(3.0),
        budget_delta: Some(0.85),
        task_delta: Some(2.0),
        ..DigestDeltas::default()
    };
    contains(&format(&snapshot, &deltas), &["+3", "+$0.85", "+2"]);
}

#[test]
fn respects_telegram_4096_limit_with_fallback_suffix() {
    let long = JsString::from("A".repeat(5000).as_str());
    let result = truncate_for_channel(&long, "telegram", URL);
    assert!(result.len() <= 4096);
    contains(
        &result.to_string_lossy(),
        &["... view full details on dashboard", URL],
    );
}

#[test]
fn does_not_truncate_for_web_unlimited() {
    let long = JsString::from("A".repeat(10_000).as_str());
    assert_eq!(truncate_for_channel(&long, "web", URL), long);
}

#[test]
fn does_not_truncate_for_cli_unlimited() {
    let long = JsString::from("A".repeat(10_000).as_str());
    assert_eq!(truncate_for_channel(&long, "cli", URL), long);
}

#[test]
fn returns_original_if_within_limit() {
    let short = JsString::from("Hello world");
    assert_eq!(truncate_for_channel(&short, "telegram", URL), short);
}
