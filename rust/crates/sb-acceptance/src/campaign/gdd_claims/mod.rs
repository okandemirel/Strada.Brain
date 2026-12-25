//! `campaign/gdd-claims.ts`: the design document's own numbers, held against what was measured.
//!
//! Three outcomes, never a fourth: MET, NOT MET, or NOT MEASURABLE (with why). Nothing here knows
//! a game's own names.

mod assess;
mod clause;
mod extract;
mod report;
mod run_hints;
mod sessions;

use sb_js::JsString;

pub use assess::numeric::{
    AssessOptions, EXACT_DURATION_TOLERANCE, PLAYED_SESSIONS_PER_RUN, assess_numeric_claims,
    is_mandatory_floor,
};
pub use extract::budgets::{
    MAX_SESSION_ALLOWANCE_SECONDS, extract_action_budget, extract_session_allowance_seconds,
    is_duration_label,
};
pub use extract::numeric::{NumericClaims, extract_numeric_claims};
pub use report::{claims_refusal, describe_claims, document_requires_an_outcome};
pub use run_hints::boot_clause_asks_beyond_services;
pub use sessions::{OutcomeRule, SharedContent, finished_session_indices, sessions_shared_content};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimKind {
    Fps,
    BootSeconds,
    LevelLoadSeconds,
    SessionSeconds,
    LevelCount,
}

impl ClaimKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ClaimKind::Fps => "fps",
            ClaimKind::BootSeconds => "boot_seconds",
            ClaimKind::LevelLoadSeconds => "level_load_seconds",
            ClaimKind::SessionSeconds => "session_seconds",
            ClaimKind::LevelCount => "level_count",
        }
    }
}

/// "min": measured must be at least `value`; "max": at most; "eq": exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparator {
    Min,
    Max,
    Eq,
}

impl Comparator {
    pub fn as_str(self) -> &'static str {
        match self {
            Comparator::Min => "min",
            Comparator::Max => "max",
            Comparator::Eq => "eq",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumericClaim {
    pub kind: ClaimKind,
    pub comparator: Comparator,
    pub value: f64,
    /// The GDD sentence fragment the number came from (trimmed, at most 140 units).
    pub text: JsString,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimStatus {
    Met,
    NotMet,
    Unmeasured,
}

impl ClaimStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ClaimStatus::Met => "met",
            ClaimStatus::NotMet => "not_met",
            ClaimStatus::Unmeasured => "unmeasured",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClaimAssessment {
    pub claim: NumericClaim,
    pub status: ClaimStatus,
    /// What was measured, in the claim's unit, when it was.
    pub measured: Option<f64>,
    /// Why it could not be measured, or which medium the measurement came from.
    pub note: JsString,
    /// True when a NOT MET should refuse delivery.
    pub blocking: bool,
}

/// A text built of parts, as a template literal builds it.
fn text(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `text.slice(from, to)` for in-range non-negative ends.
fn cut(text: &[u16], from: usize, to: usize) -> &[u16] {
    let to = to.min(text.len());
    text.get(from.min(to)..to).unwrap_or_default()
}
