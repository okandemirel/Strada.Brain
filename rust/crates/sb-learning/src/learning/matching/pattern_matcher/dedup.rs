//! Eager deduplication while retrieving in scope: the same trigger, action and owner is one rule.

use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::learning::types::{
    CONFIDENCE_THRESHOLDS, Instinct, InstinctMergedEvent, PatternMatch,
};
use sb_js::number::to_fixed;

use super::PatternMatcher;
use super::similarity::combined_similarity;
use crate::host::date_now;

/// Two candidates found to be one rule: the loser is folded into the winner.
pub(super) struct Duplicate {
    higher: Instinct,
    lower: Instinct,
    similarity: f64,
}

/// Notes the matches so far that are the same rule as `instinct`.
pub(super) fn collect_duplicates(
    matches: &[PatternMatch],
    instinct: &Instinct,
    found: &mut Vec<Duplicate>,
) {
    for existing in matches.iter().filter_map(|m| m.instinct.as_ref()) {
        if existing.id == instinct.id {
            continue;
        }
        let pair = combined_similarity(
            &existing.trigger_pattern,
            &instinct.trigger_pattern,
            CONFIDENCE_THRESHOLDS::SIMILAR,
        );
        // The trigger alone does not decide: a rival solution for a shared trigger stays.
        let action = combined_similarity(
            &existing.action,
            &instinct.action,
            CONFIDENCE_THRESHOLDS::SIMILAR,
        );
        // And the same owner: merging two people's rules destroys one person's learning.
        if existing.user_id == instinct.user_id
            && pair >= CONFIDENCE_THRESHOLDS::SIMILAR
            && action >= CONFIDENCE_THRESHOLDS::SIMILAR
        {
            let first = existing.confidence >= instinct.confidence;
            let (higher, lower) = if first {
                (existing, instinct)
            } else {
                (instinct, existing)
            };
            found.push(Duplicate {
                higher: higher.clone(),
                lower: lower.clone(),
                similarity: pair.min(action),
            });
        }
    }
}

impl PatternMatcher {
    /// Merges what was found, taking each loser out of the results. A merge that fails keeps
    /// both.
    pub(super) fn merge_duplicates(
        &self,
        duplicates: Vec<Duplicate>,
        matches: &mut Vec<PatternMatch>,
    ) {
        for Duplicate {
            higher,
            lower,
            similarity,
        } in duplicates
        {
            if self
                .storage
                .merge_instincts(higher.id.as_str(), lower.id.as_str())
                .is_err()
            {
                continue;
            }
            if let Some(at) = matches
                .iter()
                .position(|m| m.instinct.as_ref().is_some_and(|i| i.id == lower.id))
            {
                matches.remove(at);
            }
            if let Some(bus) = &self.event_bus {
                let percent = to_fixed(similarity * 100.0, 0).unwrap_or_default();
                bus.emit(&LearningEvent::InstinctMerged(Box::new(
                    InstinctMergedEvent {
                        winner: higher,
                        loser_id: lower.id,
                        reason: format!(
                            "Eager dedup: {percent}% trigger+action similarity (loser soft-retired)"
                        )
                        .into(),
                        timestamp: date_now(),
                    },
                )));
            }
        }
    }
}
