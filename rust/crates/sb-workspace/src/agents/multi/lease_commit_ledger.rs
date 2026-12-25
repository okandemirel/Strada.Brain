//! `agents/multi/lease-commit-ledger.ts`: `<leaseRoot>/<lease-name>.commit.json`, the files a
//! lease's commit is about to write, on disk for the length of its write phase.

use std::fs;

use sb_js::json::{self, Object, Value};

use crate::fsx;

const LEASE_COMMIT_LEDGER_SUFFIX: &str = ".commit.json";

fn lease_commit_ledger_path(lease_path: &str) -> String {
    format!("{lease_path}{LEASE_COMMIT_LEDGER_SUFFIX}")
}

#[derive(Clone, Debug, PartialEq)]
pub struct LeaseCommitLedger {
    pub started_at: f64,
    pub source_root: String,
    pub planned: Vec<String>,
}

/// Written just before the write phase, removed right after it. Best effort: the commit itself
/// never fails on its ledger.
pub fn write_commit_ledger(lease_path: &str, ledger: &LeaseCommitLedger) {
    let mut object = Object::new();
    object.insert("startedAt", ledger.started_at);
    object.insert("sourceRoot", ledger.source_root.as_str());
    object.insert("planned", ledger.planned.clone());
    if let Ok(text) = json::stringify(&Value::Object(object)) {
        let _ = fs::write(lease_commit_ledger_path(lease_path), text);
    }
}

pub fn clear_commit_ledger(lease_path: &str) {
    // A ledger that cannot be removed must not fail a commit whose files already landed.
    let _ = fs::remove_file(lease_commit_ledger_path(lease_path));
}

/// The ledger of a commit that never finished, if one is on disk for this lease.
pub fn read_commit_ledger(lease_path: &str) -> Option<LeaseCommitLedger> {
    let text = fsx::read_text(&lease_commit_ledger_path(lease_path)).ok()?;
    let raw = json::parse(&text).ok()?;
    let started_at = raw.get("startedAt")?.as_number()?;
    let planned = raw.get("planned")?.as_array()?;
    Some(LeaseCommitLedger {
        started_at,
        source_root: raw
            .get("sourceRoot")
            .and_then(Value::as_str)
            .map(|s| s.to_string_lossy())
            .unwrap_or_default(),
        planned: planned
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.to_string_lossy())
            .collect(),
    })
}
