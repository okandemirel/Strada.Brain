//! `agents/multi/delegation/delegation-budget.test.ts`, case for case.
#![allow(clippy::unwrap_used)]

use sb_orchestrate::agents::multi::delegation::delegation_budget::{
    DELEGATION_TIMEOUT_CAP_MS, DelegationBudget, DelegationOutcomeLike, resolve_delegation_budget,
};

fn outcome(status: &str, duration_ms: f64) -> DelegationOutcomeLike {
    DelegationOutcomeLike {
        status: status.to_owned(),
        duration_ms: Some(duration_ms),
        started_at: None,
    }
}

fn t(duration_ms: f64) -> DelegationOutcomeLike {
    outcome("timeout", duration_ms)
}

fn ok() -> DelegationOutcomeLike {
    outcome("completed", 12_000.0)
}

/// `resolveDelegationBudget(type, 60_000, recent[, now])`.
fn resolve(r#type: &str, recent: &[DelegationOutcomeLike], now: Option<f64>) -> DelegationBudget {
    resolve_delegation_budget(r#type, 60_000.0, recent, now)
}

/// The clock that `now = Date.now()` reads.
fn on_the_loop(case: impl FnOnce() + 'static) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        case();
    })
    .unwrap();
}

#[test]
fn keeps_the_configured_budget_with_no_history_or_after_a_completion() {
    on_the_loop(|| {
        assert_eq!(
            resolve("code_review", &[], None),
            DelegationBudget {
                timeout_ms: 60_000.0,
                consecutive_timeouts: 0,
                refusal: None,
            }
        );
        let recent = [ok(), t(60_000.0), t(60_000.0)];
        assert_eq!(resolve("code_review", &recent, None).timeout_ms, 60_000.0);
    });
}

#[test]
fn doubles_the_budget_per_consecutive_timeout_capped() {
    on_the_loop(|| {
        let one = resolve("code_review", &[t(60_000.0)], None);
        assert_eq!(one.timeout_ms, 120_000.0);
        let two = resolve("code_review", &[t(120_000.0), t(60_000.0)], None);
        assert_eq!(two.timeout_ms, 240_000.0);
        let recent = [t(480_000.0), t(240_000.0), t(120_000.0), t(60_000.0)];
        let capped = resolve("code_review", &recent, None);
        assert_eq!(capped.timeout_ms, DELEGATION_TIMEOUT_CAP_MS);
        assert_eq!(capped.refusal, None);
    });
}

#[test]
fn refuses_the_type_after_repeated_timeouts_at_the_cap_and_a_completion_clears_it() {
    on_the_loop(|| {
        let wall = [t(600_010.0), t(600_005.0), t(600_020.0), t(480_000.0)];
        let refusal = resolve("code_review", &wall, None).refusal.unwrap();
        assert!(
            refusal.contains("Delegation \"code_review\" refused"),
            "{refusal}"
        );
        assert!(refusal.contains("600 s cap"), "{refusal}");
        let mut cleared = vec![ok()];
        cleared.extend(wall);
        assert_eq!(resolve("code_review", &cleared, None).refusal, None);
    });
}

#[test]
fn a_blocked_run_does_not_end_a_timeout_streak_it_is_not_a_success() {
    on_the_loop(|| {
        let recent = [outcome("blocked", 30_000.0), t(60_000.0)];
        assert_eq!(resolve("code_review", &recent, None).timeout_ms, 120_000.0);
    });
}

#[test]
fn a_refusal_expires_cap_timeouts_older_than_the_window_are_not_evidence() {
    on_the_loop(|| {
        // Date.UTC(2026, 8, 24, 12)
        let now = 1_790_251_200_000.0;
        let at = |hours_ago: f64| DelegationOutcomeLike {
            started_at: Some(now - hours_ago * 3_600_000.0),
            ..t(600_010.0)
        };
        let stale = resolve("analysis", &[at(7.0), at(7.2), at(7.5)], Some(now));
        assert_eq!(stale.refusal, None);
        assert_eq!(stale.timeout_ms, 60_000.0);
        let fresh = resolve("analysis", &[at(1.0), at(1.2), at(1.5)], Some(now));
        assert!(fresh.refusal.is_some());
        // The streak stops at the first stale row: two fresh cap timeouts are not a refusal.
        let two = resolve("analysis", &[at(1.0), at(2.0), at(7.0)], Some(now));
        assert_eq!(two.refusal, None);
    });
}
