//! Helpers of the `lrn2_*_test.rs` files: a real storage on a new database inside `sb_rt`.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::rc::Rc;

use sb_contracts::learning::types::{
    ContextCondition, ContextConditionType, Instinct, InstinctId, InstinctStats, InstinctStatus,
    InstinctType, MatchMode,
};
use sb_js::json::{Object, Value};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_replay::TempDir;
use sb_sqlite::Db;

/// Runs `test` on the logic thread.
pub fn block_on(test: impl Future<Output = ()> + 'static) {
    sb_rt::run(test).unwrap();
}

/// Runs `test` with an initialized storage on a new database, and closes it.
pub fn with_storage<F, Fut>(test: F)
where
    F: FnOnce(LearningStorage) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    block_on(async move {
        let dir = TempDir::new().unwrap();
        let storage = LearningStorage::with_strada_home(
            Db::spawn().unwrap(),
            dir.join("test.db"),
            dir.join("home"),
        );
        storage.initialize().unwrap();
        test(storage.clone()).await;
        storage.close().unwrap();
        drop(dir);
    });
}

/// An active `error_fix` instinct with no context conditions, made now.
pub fn instinct(id: &str, trigger: &str, action: &str, confidence: f64) -> Instinct {
    let now = sb_rt::date_now();
    Instinct {
        id: InstinctId::from(id.to_owned()),
        name: id.into(),
        r#type: InstinctType::ErrorFix,
        status: InstinctStatus::Active,
        confidence,
        trigger_pattern: trigger.into(),
        action: action.into(),
        context_conditions: Vec::new(),
        stats: InstinctStats::default(),
        created_at: now,
        updated_at: now,
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: None,
        bayesian_alpha: None,
        bayesian_beta: None,
        cooling_started_at: None,
        cooling_failures: None,
        origin_session_id: None,
        origin_boot_count: None,
        cross_session_hit_count: None,
        migrated_at: None,
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: None,
        seed: None,
        scope_type: None,
        user_id: None,
    }
}

pub fn error_code_condition(code: &str) -> ContextCondition {
    ContextCondition {
        id: format!("cond-{code}"),
        r#type: ContextConditionType::ErrorCode,
        value: code.into(),
        r#match: MatchMode::Include,
        weight: None,
        description: None,
        read_from: Object::new(),
    }
}

/// The rows of a query on the storage's own connection.
pub fn rows(storage: &LearningStorage, sql: &str) -> Vec<Object> {
    let (db, handle) = storage.get_database().unwrap();
    let sql = sql.to_owned();
    db.with(&handle, move |c| sb_sqlite::all(c, &sql, &[]))
        .unwrap()
}

/// A statement on the storage's own connection.
pub fn execute(storage: &LearningStorage, sql: &str) {
    let (db, handle) = storage.get_database().unwrap();
    let sql = sql.to_owned();
    db.with(&handle, move |c| sb_sqlite::run(c, &sql, &[]))
        .unwrap();
}

/// A text column of a row, `None` when it is `NULL`.
pub fn text(row: &Object, column: &str) -> Option<String> {
    row.get(column)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

pub fn shared<T>() -> Rc<std::cell::RefCell<Vec<T>>> {
    Rc::default()
}
