//! What the ledger tests share: a storage on a new database, and the originals' builders.

use std::cell::Cell;

use sb_contracts::learning::types::{Instinct, RuntimeArtifact};
use sb_js::json::{self, Value};
use sb_learning::learning::ledger::*;
use sb_learning::learning::storage::learning_storage::{
    CreditSource, InstinctCreditRecord, LearningStorage,
};
use sb_replay::TempDir;
use sb_sqlite::Db;

use crate::records;

pub const HOUR: f64 = 3_600_000.0;

/// A new storage, on the logic thread.
pub fn with_storage(test: impl FnOnce(LearningStorage) + 'static) {
    sb_rt::run(async move {
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let storage =
            LearningStorage::with_strada_home(db, dir.join("learning.db"), dir.join("home"));
        storage.initialize().unwrap();
        test(storage.clone());
        storage.close().unwrap();
    })
    .unwrap();
}

thread_local!(static NEXT: Cell<u32> = const { Cell::new(0) });

pub fn uuid(prefix: &str) -> String {
    NEXT.with(|n| {
        n.set(n.get() + 1);
        format!("{prefix}{}", n.get())
    })
}

fn merged(base: String, over: &str) -> Value {
    let mut made = json::parse(&base).unwrap().as_object().unwrap().clone();
    for (key, value) in json::parse(over).unwrap().as_object().unwrap().iter() {
        made.insert(key.clone(), value.clone());
    }
    Value::Object(made)
}

pub fn instinct(t0: f64, over: &str) -> Instinct {
    let base = format!(
        r#"{{"id":"{}","name":"Always add the using directive","type":"error_fix","status":"active",
        "confidence":0.8,"triggerPattern":"CS0246",
        "action":"Add a using directive for the missing namespace","contextConditions":[],
        "stats":{{"timesSuggested":0,"timesApplied":0,"timesFailed":0,"successRate":0,"averageExecutionMs":0}},
        "createdAt":{t0},"updatedAt":{t0},"sourceTrajectoryIds":[],"tags":[]}}"#,
        uuid("instinct_")
    );
    records::instinct(&merged(base, over))
}

pub fn artifact(t0: f64, source: &str, state: &str, retired_at: Option<f64>) -> RuntimeArtifact {
    let updated = retired_at.unwrap_or(t0);
    let retired = retired_at.map_or(String::new(), |at| format!(r#","retiredAt":{at}"#));
    let base = format!(
        r#"{{"id":"{}","kind":"workflow","state":"{state}","name":"Using-directive flow",
        "description":"d","guidance":"g","taskTypes":["debugging"],"taskPatterns":["cs0246"],
        "requiredToolNames":[],"requiredCapabilities":[],"sourceInstinctIds":["{source}"],
        "sourceTrajectoryIds":[],"stats":{{"shadowSampleCount":0,"activeUseCount":0,"cleanCount":0,
        "retryCount":0,"failureCount":0,"blockerCount":0,"harmfulCount":0,"recentEvaluations":[],
        "regressionFingerprints":{{}}}},"createdAt":{t0},"updatedAt":{updated}{retired}}}"#,
        uuid("artifact_")
    );
    records::artifact(&json::parse(&base).unwrap())
}

/// A settled credit, as the originals' `credit` helpers make it.
pub fn credit_row(id: &str, at: f64, success: bool) -> InstinctCreditRecord {
    InstinctCreditRecord {
        instinct_id: id.to_owned(),
        session_id: format!("sess-{at}"),
        task_run_id: None,
        success,
        verdict_score: if success { 0.9 } else { 0.1 },
        source: CreditSource::Terminal,
        confidence_before: 0.8,
        confidence_after: if success { 0.82 } else { 0.7 },
        status_at: "active".to_owned(),
        timestamp: at,
        exposed_at: None,
        applied: true,
    }
}

pub fn ledger(storage: &LearningStorage, id: &str, now: Option<f64>) -> InstinctLedgerEntry {
    let options = LedgerOptions {
        run_limit: None,
        now,
    };
    build_instinct_ledger(storage, id, options)
        .unwrap()
        .unwrap()
}

pub fn render(entry: &InstinctLedgerEntry) -> String {
    render_ledger_entry(entry).unwrap().to_string_lossy()
}

pub fn suspects(storage: &LearningStorage, now: Option<f64>) -> Vec<SuspectGuidance> {
    let options = SuspectOptions {
        now,
        ..SuspectOptions::default()
    };
    find_suspect_guidance(storage, options).unwrap()
}
