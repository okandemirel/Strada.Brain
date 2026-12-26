//! Which matches recovery may offer, and what a non-application weighs.

use sb_contracts::learning::types::{CONFIDENCE_THRESHOLDS, InstinctType, MatchType, PatternMatch};

use crate::learning::matching::pattern_matcher::ERROR_MATCH_FACTOR;
use crate::learning::pipeline::learning_pipeline::is_unverified_repair_action;

/// The lowest match score recovery offers a rule at, however it matched.
pub const RECOVERY_MIN_MATCH_SCORE: f64 = 0.5;

/// The lower gate for an error_fix rule whose trigger is this error, by code or by message, and
/// whose action is a repair someone verified or reported: what such a rule scores at the
/// initial-confidence cap. Every learned rule starts at the cap, so under the general gate no
/// learned fix would be shown.
pub const RECOVERY_SAME_ERROR_MIN_SCORE: f64 =
    ERROR_MATCH_FACTOR::EXACT * CONFIDENCE_THRESHOLDS::MAX_INITIAL;

/// Negative weight of one non-application (guidance shown, not used): a third of what a real
/// failed application adds, so one coincidence never silences an earned rule.
pub const NON_APPLICATION_BETA: f64 = 0.25;

/// Whether recovery may offer this match.
pub fn admitted_by_recovery(found: &PatternMatch) -> bool {
    if found.confidence >= RECOVERY_MIN_MATCH_SCORE {
        return true;
    }
    found.confidence >= RECOVERY_SAME_ERROR_MIN_SCORE
        && matches!(found.r#type, MatchType::ErrorCode | MatchType::Exact)
        && found.instinct.as_ref().is_some_and(|instinct| {
            instinct.r#type == InstinctType::ErrorFix
                && !is_unverified_repair_action(&instinct.action)
        })
}
