//! What a caller of the storage through `SpendLedger` is given when SQLite refuses.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, dead_code)]

mod common;
mod rec1_common;
#[path = "rec1_common/storage.rs"]
mod storage;

use sb_contracts::traits::SpendLedger;
use storage::*;

#[test]
fn a_refusal_of_sqlite_keeps_its_name_and_code() {
    let t = fresh();
    exec(&t.file, "DROP TABLE budget_entries");
    let error = SpendLedger::sum_budget_since(&*t.storage, 0.0).unwrap_err();
    assert_eq!(error.name, "SqliteError");
    assert_eq!(error.code.as_deref(), Some("SQLITE_ERROR"));
    assert_eq!(error.message, "no such table: budget_entries");
}
