//! `agents/multi/delegation/delegation-log.test.ts`, case for case. The `getByParent` and
//! `getActiveByParent` cases are not here: those queries are left out of the port (W8-08).
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_orchestrate::agents::multi::delegation::delegation_log::{
    DelegationCompletion, DelegationLog, DelegationLogEntry, DelegationStart,
};

/// The `beforeEach` and `afterEach` around one case.
fn with_log(case: impl FnOnce(&Rc<DelegationLog>) + 'static) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let db = sb_sqlite::Db::spawn().unwrap();
        let handle = db.open(":memory:").unwrap();
        let log = DelegationLog::new(db.clone(), handle.clone()).unwrap();
        case(&log);
        db.close(&handle).unwrap();
    })
    .unwrap();
}

fn entry(sub: &str, r#type: &str, model: &str, tier: &str) -> DelegationStart {
    DelegationStart {
        parent_agent_id: "agent-1".to_owned(),
        sub_agent_id: sub.to_owned(),
        r#type: r#type.to_owned(),
        model: model.to_owned(),
        tier: tier.to_owned(),
        depth: 0.0,
    }
}

fn review(sub: &str) -> DelegationStart {
    entry(sub, "code_review", "deepseek-chat", "cheap")
}

fn analysis(sub: &str) -> DelegationStart {
    entry(sub, "analysis", "claude-sonnet-4-6-20250514", "standard")
}

fn done(duration_ms: f64, cost_usd: f64, summary: &str) -> DelegationCompletion {
    DelegationCompletion {
        duration_ms,
        cost_usd,
        result_summary: summary.into(),
        ..DelegationCompletion::default()
    }
}

fn newest(log: &DelegationLog) -> DelegationLogEntry {
    log.get_history(Some(1.0)).unwrap().remove(0)
}

fn summary(e: &DelegationLogEntry) -> Option<String> {
    e.result_summary.as_ref().map(|s| s.to_string_lossy())
}

#[test]
fn inserts_a_running_delegation_record_and_returns_id() {
    with_log(|log| {
        let id = log.start(&review("sub-1")).unwrap();
        assert!(id > 0.0);

        let history = log.get_history(Some(1.0)).unwrap();
        assert_eq!(history.len(), 1);
        let row = &history[0];
        assert_eq!(row.status, "running");
        assert_eq!(row.parent_agent_id, "agent-1");
        assert_eq!(row.sub_agent_id, "sub-1");
        assert_eq!(row.r#type, "code_review");
        assert_eq!(row.model, "deepseek-chat");
        assert_eq!(row.tier, "cheap");
        assert_eq!(row.depth, 0.0);
    });
}

#[test]
fn updates_status_to_completed_with_duration_cost_and_result_summary() {
    with_log(|log| {
        let id = log.start(&review("sub-1")).unwrap();
        log.complete(id, &done(5000.0, 0.003, "Review passed"))
            .unwrap();
        let row = newest(log);
        assert_eq!(row.status, "completed");
        assert_eq!(row.duration_ms, Some(5000.0));
        assert_eq!(row.cost_usd, Some(0.003));
        assert_eq!(summary(&row).as_deref(), Some("Review passed"));
        assert!(row.completed_at.unwrap() > 0.0);
    });
}

#[test]
fn records_escalated_from_when_escalation_occurred() {
    with_log(|log| {
        let id = log.start(&analysis("sub-2")).unwrap();
        let result = DelegationCompletion {
            escalated_from: Some("cheap".to_owned()),
            ..done(15000.0, 0.05, "Analysis complete")
        };
        log.complete(id, &result).unwrap();
        assert_eq!(newest(log).escalated_from.as_deref(), Some("cheap"));
    });
}

#[test]
fn updates_status_to_failed_with_reason() {
    with_log(|log| {
        let id = log.start(&review("sub-1")).unwrap();
        log.fail(id, "Model returned error", None).unwrap();
        let row = newest(log);
        assert_eq!(row.status, "failed");
        assert_eq!(summary(&row).as_deref(), Some("Model returned error"));
        assert!(row.completed_at.unwrap() > 0.0);
    });
}

#[test]
fn records_optional_escalated_from_on_failure() {
    with_log(|log| {
        let id = log
            .start(&entry("sub-1", "analysis", "deepseek-chat", "cheap"))
            .unwrap();
        log.fail(id, "Timeout after escalation", Some("cheap"))
            .unwrap();
        assert_eq!(newest(log).escalated_from.as_deref(), Some("cheap"));
    });
}

#[test]
fn updates_status_to_timeout() {
    with_log(|log| {
        let id = log.start(&review("sub-1")).unwrap();
        log.timeout(id, None, None).unwrap();
        let row = newest(log);
        assert_eq!(row.status, "timeout");
        assert!(row.completed_at.unwrap() > 0.0);
    });
}

#[test]
fn updates_status_to_cancelled() {
    with_log(|log| {
        let id = log.start(&review("sub-1")).unwrap();
        log.cancel(id).unwrap();
        let row = newest(log);
        assert_eq!(row.status, "cancelled");
        assert!(row.completed_at.unwrap() > 0.0);
    });
}

#[test]
fn keeps_a_cancelled_row_cancelled_when_timeout_complete_fail_arrive_later() {
    with_log(|log| {
        let id = log.start(&review("sub-1")).unwrap();
        log.cancel(id).unwrap();
        log.timeout(id, Some(55.0), Some(0.01)).unwrap();
        assert_eq!(newest(log).status, "cancelled");

        log.complete(id, &done(1.0, 0.0, "late")).unwrap();
        assert_eq!(newest(log).status, "cancelled");

        log.fail(id, "late failure", None).unwrap();
        assert_eq!(newest(log).status, "cancelled");
        assert_eq!(summary(&newest(log)), None);
    });
}

#[test]
fn returns_records_ordered_by_started_at_desc() {
    with_log(|log| {
        let first = log.start(&review("sub-1")).unwrap();
        log.complete(first, &done(1000.0, 0.001, "ok")).unwrap();
        let second = log.start(&analysis("sub-2")).unwrap();
        log.complete(second, &done(2000.0, 0.002, "ok")).unwrap();

        let history = log.get_history(None).unwrap();
        assert_eq!(history.len(), 2);
        assert!(history[0].started_at >= history[1].started_at);
    });
}

#[test]
fn respects_limit_parameter() {
    with_log(|log| {
        for i in 0..5 {
            log.start(&review(&format!("sub-{i}"))).unwrap();
        }
        assert_eq!(log.get_history(Some(3.0)).unwrap().len(), 3);
    });
}

#[test]
fn returns_aggregate_stats_per_type() {
    with_log(|log| {
        let first = log.start(&review("sub-1")).unwrap();
        log.complete(first, &done(5000.0, 0.003, "pass")).unwrap();
        let second = log.start(&review("sub-2")).unwrap();
        log.fail(second, "error", None).unwrap();
        let third = log.start(&analysis("sub-3")).unwrap();
        log.complete(third, &done(15000.0, 0.05, "done")).unwrap();

        let stats = log.get_stats().unwrap();
        assert!(stats.len() >= 2);

        let cr = stats.iter().find(|s| s.r#type == "code_review").unwrap();
        assert_eq!(cr.count, 2.0);
        assert_eq!(cr.success_rate, 0.5);

        let an = stats.iter().find(|s| s.r#type == "analysis").unwrap();
        assert_eq!(an.count, 1.0);
        assert_eq!(an.success_rate, 1.0);
    });
}
