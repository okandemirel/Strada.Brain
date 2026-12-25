//! What a failing storage leaves behind: the error the caller gets and the line the log keeps.
//! The log line is the original's over its own `DaemonStorage`. The rollback's error is the
//! original's over the recording script's storage with a rollback that throws.

#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::daemon_storage::DaemonStorage;
use common::{Bus, TempDir, logs, no_env};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::unified_budget_manager::{BudgetProcessOptions, UnifiedBudgetManager};
use sb_js::json::Value;

fn wallet(dir: &TempDir) -> (Rc<DaemonStorage>, UnifiedBudgetManager) {
    let path = dir.path().join("daemon.db");
    let storage = Rc::new(DaemonStorage::open(&path.to_string_lossy()));
    let manager = UnifiedBudgetManager::new(
        storage.clone(),
        Rc::new(Bus::default()),
        Some(no_env()),
        BudgetProcessOptions::default(),
    );
    (storage, manager)
}

#[test]
fn a_refused_admission_logs_the_code_of_the_storage_error() {
    logs::init();
    let dir = TempDir::new("error-code");
    let (storage, manager) = wallet(&dir);
    storage.exec("DROP TABLE budget_reservations").unwrap();
    assert_eq!(
        manager.reserve_if_affordable(1.0, BudgetSource::Chat, None),
        None
    );
    let lines = logs::metas("Budget admission could not be persisted");
    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines[0].get("error"),
        Some(&Value::Object(logs::object(&[
            ("name", "SqliteError"),
            ("message", "no such table: budget_reservations"),
            ("code", "SQLITE_ERROR"),
        ])))
    );
}

#[test]
fn an_error_of_the_rollback_replaces_the_one_that_caused_it() {
    let dir = TempDir::new("rollback");
    let (storage, manager) = wallet(&dir);
    storage.exec("DROP TABLE budget_entries").unwrap();
    *storage.fail_rollback.borrow_mut() = Some("rollback failed".to_owned());
    let error = manager
        .record_cost(0.5, BudgetSource::Chat, &CostMetadata::default())
        .unwrap_err();
    assert_eq!(error.to_string(), "rollback failed");
}
