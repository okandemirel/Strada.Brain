//! `daemon/security/approval-queue.test.ts`, case by case, and the guard's case of
//! `history/project-history-producers.test.ts`.

#![allow(clippy::unwrap_used)]

mod support_a;

use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::daemon::daemon_types::{ApprovalEntry, ApprovalStatus};
use sb_daemon::daemon::security::approval_queue::ApprovalDecisionResult;
use sb_records::history::project_history::{ReadProjectHistoryQuery, get_project_history_store};
use sb_records::history::project_history_recorder::create_project_history_recorder;
use sb_rt::{date_now, pass_virtual_time};
use support_a::{TIMEOUT_MS, World, frozen, params};

fn enqueue(w: &World, tool: &str) -> ApprovalEntry {
    w.queue.enqueue(tool, &params(&[]), None, None).unwrap()
}

fn status(w: &World, id: &str) -> ApprovalStatus {
    w.queue.get_by_id(id).unwrap().unwrap().status
}

fn result(applied: bool, status: Option<ApprovalStatus>) -> ApprovalDecisionResult {
    ApprovalDecisionResult { applied, status }
}

fn decisions(w: &World) -> Vec<String> {
    let log = w.queue.get_audit_log(None).unwrap();
    log.into_iter().map(|a| a.decision).collect()
}

fn decided_events(w: &World) -> Vec<String> {
    let events = w.events.0.borrow();
    let decided = events.iter().filter_map(|e| match e {
        DaemonEvent::DaemonApprovalDecided(d) => Some(d.decision.as_str().to_owned()),
        _ => None,
    });
    decided.collect()
}

#[test]
fn enqueue_creates_pending_entry_with_correct_expires_at() {
    frozen(|| {
        let w = World::new();
        let now = date_now();
        let sent = params(&[("path", "/tmp/test.txt")]);
        let entry = w
            .queue
            .enqueue("file_write", &sent, Some("my-trigger"), None)
            .unwrap();
        assert_eq!(entry.status, ApprovalStatus::Pending);
        assert_eq!(entry.tool_name, "file_write");
        assert_eq!(entry.params, sent);
        assert_eq!(entry.trigger_name.as_deref(), Some("my-trigger"));
        assert_eq!(entry.created_at, now);
        assert_eq!(entry.expires_at, now + 30.0 * 60.0 * 1000.0);
        assert!(!entry.id.is_empty());
    });
}

#[test]
fn enqueue_emits_daemon_approval_requested_event() {
    frozen(|| {
        let w = World::new();
        w.queue
            .enqueue("shell_exec", &params(&[("command", "rm -rf")]), None, None)
            .unwrap();
        let events = w.events.0.borrow();
        let requested: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                DaemonEvent::DaemonApprovalRequested(r) => Some(r.tool_name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(requested, ["shell_exec"]);
    });
}

#[test]
fn get_pending_returns_only_pending_entries() {
    frozen(|| {
        let w = World::new();
        let first = enqueue(&w, "tool_a");
        let second = enqueue(&w, "tool_b");
        w.queue.approve(&first.id, Some("admin")).unwrap();
        let pending = w.queue.get_pending().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, second.id);
    });
}

#[test]
fn approve_changes_status_to_approved_sets_decided_at_and_decided_by() {
    frozen(|| {
        let w = World::new();
        let entry = enqueue(&w, "tool_x");
        pass_virtual_time(5000);
        w.queue.approve(&entry.id, Some("admin-user")).unwrap();
        let updated = w.queue.get_by_id(&entry.id).unwrap().unwrap();
        assert_eq!(updated.status, ApprovalStatus::Approved);
        assert_eq!(updated.decided_by.as_deref(), Some("admin-user"));
        assert!(updated.decided_at.is_some());
    });
}

#[test]
fn approve_inserts_audit_log_entry_on_approve() {
    frozen(|| {
        let w = World::new();
        let entry = enqueue(&w, "tool_x");
        w.queue.approve(&entry.id, Some("admin")).unwrap();
        let log = w.queue.get_audit_log(None).unwrap();
        assert!(!log.is_empty());
        assert_eq!(log[0].tool_name, "tool_x");
        assert_eq!(log[0].decision, "approved");
        assert_eq!(log[0].decided_by.as_deref(), Some("admin"));
    });
}

#[test]
fn approve_emits_daemon_approval_decided_event_on_approve() {
    frozen(|| {
        let w = World::new();
        let entry = enqueue(&w, "tool_x");
        w.queue.approve(&entry.id, Some("admin")).unwrap();
        assert_eq!(decided_events(&w), ["approved"]);
    });
}

#[test]
fn deny_changes_status_to_denied_sets_decided_at_and_decided_by() {
    frozen(|| {
        let w = World::new();
        let entry = enqueue(&w, "tool_y");
        w.queue.deny(&entry.id, Some("security-bot")).unwrap();
        let updated = w.queue.get_by_id(&entry.id).unwrap().unwrap();
        assert_eq!(updated.status, ApprovalStatus::Denied);
        assert_eq!(updated.decided_by.as_deref(), Some("security-bot"));
    });
}

#[test]
fn deny_inserts_audit_log_entry_on_deny() {
    frozen(|| {
        let w = World::new();
        let entry = enqueue(&w, "tool_y");
        w.queue.deny(&entry.id, Some("security-bot")).unwrap();
        assert_eq!(decisions(&w)[0], "denied");
    });
}

#[test]
fn deny_emits_daemon_approval_decided_event_on_deny() {
    frozen(|| {
        let w = World::new();
        let entry = enqueue(&w, "tool_y");
        w.queue.deny(&entry.id, Some("security-bot")).unwrap();
        assert_eq!(decided_events(&w), ["denied"]);
    });
}

#[test]
fn expire_stale_marks_expired_pending_entries_as_expired_and_inserts_audit_log() {
    frozen(|| {
        let w = World::new();
        let entry = enqueue(&w, "tool_z");
        pass_virtual_time(TIMEOUT_MS + 1);
        w.queue.expire_stale().unwrap();
        assert_eq!(status(&w, &entry.id), ApprovalStatus::Expired);
        let log = w.queue.get_audit_log(None).unwrap();
        let expired = log.iter().find(|a| a.decision == "expired").unwrap();
        assert_eq!(expired.tool_name, "tool_z");
    });
}

#[test]
fn expire_stale_does_not_expire_entries_that_have_not_reached_timeout() {
    frozen(|| {
        let w = World::new();
        let entry = enqueue(&w, "tool_w");
        pass_virtual_time(TIMEOUT_MS - 1000);
        w.queue.expire_stale().unwrap();
        assert_eq!(status(&w, &entry.id), ApprovalStatus::Pending);
    });
}

#[test]
fn get_by_id_returns_specific_entry_by_id() {
    frozen(|| {
        let w = World::new();
        let sent = params(&[("key", "value")]);
        let entry = w.queue.enqueue("tool_get", &sent, None, None).unwrap();
        let found = w.queue.get_by_id(&entry.id).unwrap().unwrap();
        assert_eq!(found.tool_name, "tool_get");
        assert_eq!(found.params, sent);
    });
}

#[test]
fn get_by_id_returns_undefined_for_non_existent_id() {
    frozen(|| {
        let w = World::new();
        assert!(w.queue.get_by_id("non-existent-id").unwrap().is_none());
    });
}

#[test]
fn expired_entries_are_auto_denied_expired_entries_treated_as_denied() {
    frozen(|| {
        let w = World::new();
        let entry = enqueue(&w, "dangerous_tool");
        pass_virtual_time(TIMEOUT_MS + 1);
        w.queue.expire_stale().unwrap();
        assert_eq!(status(&w, &entry.id), ApprovalStatus::Expired);
        let pending = w.queue.get_pending().unwrap();
        assert!(pending.iter().all(|p| p.id != entry.id));
    });
}

fn deployment(w: &World, proposal: &str) -> ApprovalEntry {
    w.queue
        .enqueue(
            "deployment",
            &params(&[("proposalId", proposal)]),
            Some("deploy-readiness"),
            None,
        )
        .unwrap()
}

#[test]
fn decide_status_guard_an_expired_approval_cannot_be_approved_afterwards() {
    frozen(|| {
        let w = World::new();
        let entry = deployment(&w, "p-1");
        pass_virtual_time(TIMEOUT_MS + 1);
        w.queue.expire_stale().unwrap();
        pass_virtual_time(6 * 60 * 60 * 1000 - TIMEOUT_MS - 1);
        let got = w.queue.approve(&entry.id, Some("dashboard")).unwrap();
        assert_eq!(got, result(false, Some(ApprovalStatus::Expired)));
        assert_eq!(status(&w, &entry.id), ApprovalStatus::Expired);
        assert!(decided_events(&w).is_empty());
        assert!(!decisions(&w).contains(&"approved".to_owned()));
    });
}

#[test]
fn decide_status_guard_a_request_past_its_deadline_cannot_be_approved_before_expire_stale() {
    frozen(|| {
        let w = World::new();
        let entry = deployment(&w, "p-2");
        pass_virtual_time(TIMEOUT_MS + 1);
        let got = w.queue.approve(&entry.id, Some("dashboard")).unwrap();
        assert_eq!(got, result(false, Some(ApprovalStatus::Expired)));
        assert_eq!(status(&w, &entry.id), ApprovalStatus::Expired);
        assert!(decided_events(&w).is_empty());
        assert!(decisions(&w).contains(&"expired".to_owned()));
        assert!(!decisions(&w).contains(&"approved".to_owned()));
    });
}

#[test]
fn decide_status_guard_a_denied_approval_cannot_be_flipped_to_approved() {
    frozen(|| {
        let w = World::new();
        let entry = w
            .queue
            .enqueue(
                "file_delete",
                &params(&[("path", "/x")]),
                Some("cron"),
                None,
            )
            .unwrap();
        let denied = w.queue.deny(&entry.id, Some("user")).unwrap();
        assert_eq!(denied, result(true, Some(ApprovalStatus::Denied)));
        let flipped = w.queue.approve(&entry.id, Some("dashboard")).unwrap();
        assert_eq!(flipped, result(false, Some(ApprovalStatus::Denied)));
        assert_eq!(status(&w, &entry.id), ApprovalStatus::Denied);
    });
}

#[test]
fn decide_status_guard_a_pending_approval_is_decided_exactly_once() {
    frozen(|| {
        let w = World::new();
        let entry = w
            .queue
            .enqueue("git_push", &params(&[]), Some("cron"), None)
            .unwrap();
        let approve = |id: &str, by| w.queue.approve(id, by).unwrap();
        let approved = Some(ApprovalStatus::Approved);
        assert_eq!(approve(&entry.id, Some("user")), result(true, approved));
        assert_eq!(approve(&entry.id, Some("user")), result(false, approved));
        let missing = approve("does-not-exist", None);
        assert_eq!(missing, result(false, None));
        assert_eq!(missing.status_text(), "missing");
    });
}

#[test]
fn approval_queue_records_decisions_does_not_record_a_decision_that_did_not_land() {
    frozen(|| {
        let w = World::new();
        let recorder = create_project_history_recorder(w.storage.clone(), "WidgetShop");
        w.queue.set_project_history_recorder(Some(recorder));
        let store = get_project_history_store(&w.storage);
        let alices = || {
            let query = ReadProjectHistoryQuery {
                viewer: Some("alice".to_owned()),
                ..ReadProjectHistoryQuery::default()
            };
            let events = store.list(&query).unwrap();
            let summaries = events.into_iter().map(|e| e.summary.to_string_lossy());
            summaries.collect::<Vec<_>>()
        };
        let entry = enqueue(&w, "deploy");
        w.queue.deny(&entry.id, Some("alice")).unwrap();
        assert!(!w.queue.approve(&entry.id, Some("alice")).unwrap().applied);
        assert_eq!(alices(), ["Denied deploy"]);
        assert!(
            !w.queue
                .approve("no-such-id", Some("alice"))
                .unwrap()
                .applied
        );
        assert_eq!(alices().len(), 1);
    });
}
