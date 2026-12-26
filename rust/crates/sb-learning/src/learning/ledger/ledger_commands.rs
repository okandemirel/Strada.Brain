//! The one action of the ledger: retiring a piece of guidance.

use sb_js::JsString;

use super::{InstinctLedgerEntry, LedgerError, LedgerOptions, build_instinct_ledger};
use crate::learning::storage::learning_storage::{LearningStorage, RetireOptions};

#[derive(Clone, Debug, PartialEq)]
pub struct RetireGuidanceResult {
    pub ok: bool,
    pub detail: String,
    /// The ledger after the action.
    pub entry: Option<InstinctLedgerEntry>,
}

/// Retire a piece of guidance and show what that did: the entry is rebuilt afterwards, and says
/// whether anything still carries the guidance.
pub fn retire_guidance(
    storage: &LearningStorage,
    instinct_id: &str,
    reason: impl Into<JsString>,
    actor: impl Into<JsString>,
    quarantine: Option<bool>,
    now: Option<f64>,
) -> Result<RetireGuidanceResult, LedgerError> {
    let result = storage.retire_instinct(
        instinct_id,
        &RetireOptions {
            reason: reason.into(),
            actor: actor.into(),
            quarantine,
            now,
        },
    )?;
    let entry = build_instinct_ledger(
        storage,
        instinct_id,
        LedgerOptions {
            now,
            run_limit: None,
        },
    )?;
    Ok(RetireGuidanceResult {
        ok: result.ok,
        detail: result.detail,
        entry,
    })
}
