//! `learning/intervention/intervention-types.ts`: tiers, actions, and what a lifecycle and a
//! trust level allow.

use sb_contracts::learning::types::{InterventionTier, TrustLevel};

/// What the engine decided to do for an instinct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterventionAction {
    AutoApply,
    Warn,
    Suggest,
    Enrich,
    None,
}

impl InterventionAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AutoApply => "auto_apply",
            Self::Warn => "warn",
            Self::Suggest => "suggest",
            Self::Enrich => "enrich",
            Self::None => "none",
        }
    }
}

/// One instinct's evaluated match.
#[derive(Clone, Debug, PartialEq)]
pub struct InterventionMatch {
    pub instinct_id: String,
    /// `None` for a trust level the original does not know (`undefined` there).
    pub tier: Option<InterventionTier>,
    pub action: Option<InterventionAction>,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InterventionResult {
    /// The highest-priority action across the matches.
    pub action: InterventionAction,
    pub matches: Vec<InterventionMatch>,
    pub tool_name: String,
}

/// The place of a tier in passive, suggest, warn, auto.
fn priority(tier: InterventionTier) -> u8 {
    match tier {
        InterventionTier::Passive => 0,
        InterventionTier::Suggest => 1,
        InterventionTier::Warn => 2,
        InterventionTier::Auto => 3,
    }
}

/// > 0.8 auto, >= 0.6 warn, >= 0.3 suggest, else passive.
pub fn get_intervention_tier(confidence: f64) -> InterventionTier {
    if confidence > 0.8 {
        InterventionTier::Auto
    } else if confidence >= 0.6 {
        InterventionTier::Warn
    } else if confidence >= 0.3 {
        InterventionTier::Suggest
    } else {
        InterventionTier::Passive
    }
}

/// The lower of the two tiers.
pub fn cap_tier(tier: InterventionTier, cap: InterventionTier) -> InterventionTier {
    if priority(tier) <= priority(cap) {
        tier
    } else {
        cap
    }
}

pub fn action_from_tier(tier: InterventionTier) -> InterventionAction {
    match tier {
        InterventionTier::Auto => InterventionAction::AutoApply,
        InterventionTier::Warn => InterventionAction::Warn,
        InterventionTier::Suggest => InterventionAction::Suggest,
        InterventionTier::Passive => InterventionAction::Enrich,
    }
}

/// The highest tier a lifecycle status allows; `None` for a status that is skipped.
pub fn max_tier_for_lifecycle(lifecycle: &str) -> Option<InterventionTier> {
    match lifecycle {
        "proposed" => Some(InterventionTier::Passive),
        "active" => Some(InterventionTier::Warn),
        "permanent" => Some(InterventionTier::Auto),
        _ => None,
    }
}

pub fn is_tier_valid_for_lifecycle(tier: InterventionTier, lifecycle: &str) -> bool {
    max_tier_for_lifecycle(lifecycle).is_some_and(|max| priority(tier) <= priority(max))
}

/// The highest tier a trust level allows. A level the original does not know has none
/// (`undefined`), and no tier is then above it in the comparison.
pub fn max_tier_for_trust(trust: &TrustLevel) -> Option<InterventionTier> {
    match trust.as_str() {
        "new" => Some(InterventionTier::Passive),
        "suggest_only" => Some(InterventionTier::Suggest),
        "warn_enabled" => Some(InterventionTier::Warn),
        "auto_enabled" => Some(InterventionTier::Auto),
        _ => None,
    }
}

pub fn is_trust_level_valid_for_lifecycle(tier: InterventionTier, trust: &TrustLevel) -> bool {
    max_tier_for_trust(trust).is_some_and(|max| priority(tier) <= priority(max))
}

/// auto_apply > warn > suggest > enrich > none.
pub fn highest_priority_action(matches: &[InterventionMatch]) -> InterventionAction {
    let rank = |action: InterventionAction| match action {
        InterventionAction::None => 0,
        InterventionAction::Enrich => 1,
        InterventionAction::Suggest => 2,
        InterventionAction::Warn => 3,
        InterventionAction::AutoApply => 4,
    };
    matches
        .iter()
        .fold(InterventionAction::None, |best, m| match m.action {
            Some(action) if rank(action) > rank(best) => action,
            _ => best,
        })
}
