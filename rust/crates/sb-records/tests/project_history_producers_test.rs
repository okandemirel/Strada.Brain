//! The cases of `src/history/project-history-producers.test.ts`. `ApprovalQueue` is another
//! unit's: what it hands the recorder (`approval-queue.ts`, `decide` and `expireEntry`)
//! stands in for it. The cases that read `bootstrap.ts`, and the one about the queue's own
//! status guard, are left to the units that port those (see `ported-tests.txt`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, dead_code)]

mod common;
#[path = "rec1_common/history.rs"]
mod history;
mod rec1_common;
#[path = "rec1_common/storage.rs"]
mod storage;

use std::rc::Rc;

use history::*;
use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::{ApprovalEntry, ApprovalStatus, AuditEntry};
use sb_js::JsString;
use sb_records::history::project_history::ProjectHistoryStore;
use sb_records::history::project_history_recorder::{
    ProjectHistoryRecorder, ProjectHistoryRecorderInput, ProjectHistoryRecorderOwner,
    create_project_history_recorder, safe_record_project_history,
};
use storage::*;

fn fact(kind: &str, summary: &str, owner: Option<&str>) -> ProjectHistoryRecorderInput {
    ProjectHistoryRecorderInput {
        kind: kind.into(),
        summary: summary.into(),
        owner: owner.map(|id| ProjectHistoryRecorderOwner {
            user_id: Some(id.into()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn shared(kind: &str, summary: &str) -> ProjectHistoryRecorderInput {
    ProjectHistoryRecorderInput {
        owner: Some(ProjectHistoryRecorderOwner {
            shared: true,
            ..Default::default()
        }),
        ..fact(kind, summary, None)
    }
}

fn recorder(t: &Fresh, project: &str) -> ProjectHistoryRecorder {
    create_project_history_recorder(Rc::clone(&t.storage), project)
}

fn store(t: &Fresh) -> ProjectHistoryStore {
    ProjectHistoryStore::new(Rc::clone(&t.storage))
}

#[test]
fn records_against_the_project_it_was_built_for_and_returns_the_stored_event() {
    let t = fresh();
    let record = recorder(&t, "WidgetShop");
    let event = record(&fact("milestone", "art pass done", Some("alice")))
        .unwrap()
        .unwrap();
    assert_eq!(event.project_id, JsString::from("WidgetShop"));
    assert!(store(&t).get(&event.id, Some("alice")).unwrap().is_some());
    assert!(store(&t).get(&event.id, Some("bob")).unwrap().is_none());
}

#[test]
fn never_widens_reach_no_identity_means_unknown_not_shared() {
    let t = fresh();
    let record = recorder(&t, "P");
    let orphan = record(&fact("decision", "somebody decided something", None))
        .unwrap()
        .unwrap();
    assert_eq!(orphan.owner, owner("unknown", None));
    let store = store(&t);
    assert!(store.get(&orphan.id, Some("alice")).unwrap().is_none());
    assert!(list(&store, None).is_empty());
    let announced = record(&shared("milestone", "campaign shipped"))
        .unwrap()
        .unwrap();
    assert_eq!(announced.owner.scope, JsString::from("shared"));
    assert!(store.get(&announced.id, Some("anyone")).unwrap().is_some());
}

#[test]
fn records_a_fact_once_and_the_refusal_survives_a_restart() {
    let t = fresh();
    let record = recorder(&t, "P");
    let one = ProjectHistoryRecorderInput {
        dedupe_key: Some("c1:m1:green:1".into()),
        ..fact("milestone", "Sprint A — green", Some("alice"))
    };
    let once = record(&one).unwrap().unwrap();
    assert!(record(&one).unwrap().is_none());
    assert_eq!(list(&store(&t), Some("alice")).len(), 1);
    t.storage.close().unwrap();
    let second = storage_at(&t.dir, &t.file);
    second.initialize().unwrap();
    let again = create_project_history_recorder(Rc::clone(&second), "P");
    assert!(again(&one).unwrap().is_none());
    let store = ProjectHistoryStore::new(Rc::clone(&second));
    assert_eq!(ids(&list(&store, Some("alice"))), [once.id]);
    let other = ProjectHistoryRecorderInput {
        summary: "Sprint A — failed".into(),
        dedupe_key: Some("c1:m1:failed:2".into()),
        ..one
    };
    assert!(again(&other).unwrap().is_some());
    assert_eq!(list(&store, Some("alice")).len(), 2);
    second.close().unwrap();
}

#[test]
fn swallows_a_storage_failure_instead_of_failing_its_caller() {
    let t = fresh();
    let record = recorder(&t, "P");
    t.storage.close().unwrap();
    for _ in 0..2 {
        assert!(
            record(&shared("milestone", "after the close"))
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn swallows_a_rejected_event_a_delivery_with_no_version() {
    let t = fresh();
    let record = recorder(&t, "P");
    assert!(
        record(&shared("delivery", "a build with no build"))
            .unwrap()
            .is_none()
    );
    assert!(list(&store(&t), Some("anyone")).is_empty());
}

fn thrower() -> ProjectHistoryRecorder {
    Rc::new(|_| Err(AppError::new("injected recorder is broken")))
}

#[test]
fn safe_record_absorbs_a_recorder_that_throws_and_does_nothing_when_none_is_wired() {
    let x = fact("decision", "x", None);
    assert_eq!(
        safe_record_project_history(Some(&thrower()), &x).unwrap(),
        None
    );
    assert_eq!(safe_record_project_history(None, &x).unwrap(), None);
}

/// What `ApprovalQueue.decide` records once a decision has landed.
fn decided(
    tool: &str,
    decision: &str,
    by: &str,
    trigger: Option<&str>,
) -> ProjectHistoryRecorderInput {
    let verb = if decision == "approved" {
        "Approved"
    } else {
        "Denied"
    };
    let trigger = trigger.map_or(String::new(), |t| format!(r#","triggerName":"{t}""#));
    let payload = input(&format!(
        r#"{{"approvalId":"appr-1","toolName":"{tool}","decision":"{decision}","decidedBy":"{by}"{trigger},"paramsSummary":"target=prod"}}"#
    ));
    ProjectHistoryRecorderInput {
        payload: Some(payload.as_object().unwrap().clone()),
        ..fact("decision", &format!("{verb} {tool}"), Some(by))
    }
}

#[test]
fn records_an_approval_against_the_person_who_approved_it() {
    let t = fresh();
    let record = recorder(&t, "WidgetShop");
    record(&decided("deploy", "approved", "alice", Some("nightly"))).unwrap();
    let store = store(&t);
    let mine = list(&store, Some("alice"));
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].kind, JsString::from("decision"));
    assert_eq!(summaries(&mine), ["Approved deploy"]);
    assert_eq!(mine[0].owner, owner("user", Some("alice")));
    let expected = input(
        r#"{"approvalId":"appr-1","toolName":"deploy","decision":"approved","decidedBy":"alice","triggerName":"nightly"}"#,
    );
    for (key, value) in expected.as_object().unwrap().iter() {
        assert_eq!(
            mine[0].payload.get(key.to_string_lossy().as_str()),
            Some(value)
        );
    }
    assert!(list(&store, Some("bob")).is_empty());
    assert!(store.get(&mine[0].id, Some("bob")).unwrap().is_none());
}

#[test]
fn records_a_denial_too_with_the_denier_as_the_owner() {
    let t = fresh();
    recorder(&t, "WidgetShop")(&decided("rm-rf", "denied", "bob", None)).unwrap();
    assert_eq!(summaries(&list(&store(&t), Some("bob"))), ["Denied rm-rf"]);
    assert!(list(&store(&t), Some("alice")).is_empty());
}

#[test]
fn records_a_timeout_expiry_as_an_unattributed_decision() {
    let t = fresh();
    recorder(&t, "WidgetShop")(&fact(
        "decision",
        "Expired without a decision: deploy",
        None,
    ))
    .unwrap();
    let scopes = column(
        &t.file,
        "SELECT owner_scope FROM project_history",
        "owner_scope",
    );
    assert_eq!(scopes, ["unknown"]);
    let summary = column(&t.file, "SELECT summary FROM project_history", "summary");
    assert!(summary[0].contains("Expired without a decision"));
    assert!(list(&store(&t), Some("alice")).is_empty());
    assert!(list(&store(&t), None).is_empty());
}

/// The queue writes the decision and the audit line before it records the history.
#[test]
fn still_approves_when_the_history_recorder_throws() {
    let t = fresh();
    t.storage
        .insert_approval(&ApprovalEntry {
            id: "appr-1".into(),
            tool_name: "deploy".into(),
            params: Default::default(),
            trigger_name: None,
            status: ApprovalStatus::Pending,
            created_at: 1.0,
            decided_at: None,
            decided_by: None,
            expires_at: 2.0,
        })
        .unwrap();
    t.storage
        .update_approval_decision("appr-1", ApprovalStatus::Approved, Some("alice"))
        .unwrap();
    t.storage
        .insert_audit_entry(&AuditEntry {
            id: 0.0,
            tool_name: "deploy".into(),
            params_summary: None,
            decision: "approved".into(),
            decided_by: Some("alice".into()),
            trigger_name: None,
            timestamp: 3.0,
        })
        .unwrap();
    let input = decided("deploy", "approved", "alice", None);
    let result = safe_record_project_history(Some(&thrower()), &input);
    assert_eq!(result.unwrap(), None);
    let entry = t.storage.get_approval_by_id("appr-1").unwrap().unwrap();
    assert_eq!(entry.status, ApprovalStatus::Approved);
    let audit = t.storage.get_recent_audit(Some(10.0)).unwrap();
    let decisions: Vec<_> = audit.iter().map(|a| a.decision.as_str()).collect();
    assert_eq!(decisions, ["approved"]);
}

#[test]
fn records_nothing_at_all_when_no_recorder_is_wired() {
    let t = fresh();
    let input = decided("deploy", "approved", "alice", None);
    assert_eq!(safe_record_project_history(None, &input).unwrap(), None);
    assert!(column(&t.file, "SELECT id FROM project_history", "id").is_empty());
}
