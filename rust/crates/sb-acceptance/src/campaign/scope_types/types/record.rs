//! What a milestone records.

use sb_js::JsString;

use super::judge::{GreenBasis, GreenReason, ReasonClass};
use crate::campaign::model::text_enum;
use crate::campaign::scope_types::ScopeGateMode;

/// The last verdict the scope gate reached on a milestone.
#[derive(Clone, Debug, PartialEq)]
pub struct ScopeVerdictRecord {
    pub green: bool,
    pub state: Option<ReasonClass>,
    pub basis: Option<GreenBasis>,
    pub revision: String,
    pub run_id: Option<String>,
    pub reasons: Vec<GreenReason>,
    pub caveats: Option<Vec<JsString>>,
    pub at_ms: f64,
    pub mode: ScopeGateMode,
}

/// A milestone whose budget ran out on failing rows.
#[derive(Clone, Debug, PartialEq)]
pub struct ParkedRecord {
    pub at_ms: f64,
    pub reasons: Vec<GreenReason>,
    /// The row ids queued for later sprints.
    pub queued: Vec<String>,
}

text_enum!(
    /// typed: judged on the carried terminal key and owned rows. legacy: before the gate existed.
    JudgementBasis { Typed => "typed", Legacy => "legacy" }
);

/// The writer calls spent repairing this milestone's checks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WriterRepairs {
    pub compile: f64,
    pub rebinds: f64,
    pub disputes: f64,
}
