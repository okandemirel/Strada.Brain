//! `learning/intervention/intervention-engine.ts`: the tier that applies to each instinct before
//! a tool call, and the trust ladder.

use sb_contracts::learning::types::{Instinct, InstinctStatus, TrustLevel};
use sb_js::JsString;
use sb_js::number::number_to_string;

use super::intervention_types::{
    InterventionMatch, InterventionResult, action_from_tier, cap_tier, get_intervention_tier,
    highest_priority_action, max_tier_for_lifecycle, max_tier_for_trust,
};
use crate::host::{date_now, random_hex};
use crate::learning::storage::learning_storage::{
    Intervention, LearningStorage, LearningStorageError,
};

/// How many of an instinct's latest judged uses its trust is decided on.
pub const TRUST_SIGNAL_WINDOW: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustSignalKind {
    Approval,
    Rejection,
}

/// Human signals about one instinct over its last judged uses, this one included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrustContext {
    pub approvals: f64,
    pub rejections: f64,
    pub signal: TrustSignalKind,
}

/// `InterventionEngine`.
pub struct InterventionEngine {
    storage: LearningStorage,
}

impl InterventionEngine {
    pub fn new(storage: LearningStorage) -> Self {
        InterventionEngine { storage }
    }

    /// The highest-priority action for a tool call and each instinct's part in it. The tool's
    /// parameters are not read.
    pub fn evaluate(&self, tool_name: &str, relevant_instincts: &[Instinct]) -> InterventionResult {
        let mut matches = Vec::new();
        for instinct in relevant_instincts {
            if instinct.status == InstinctStatus::Deprecated
                || instinct.status == InstinctStatus::Evolved
            {
                continue;
            }
            let Some(lifecycle_max) = max_tier_for_lifecycle(instinct.status.as_str()) else {
                continue;
            };
            let base = cap_tier(get_intervention_tier(instinct.confidence), lifecycle_max);
            let trust = instinct.trust_level.clone().unwrap_or(TrustLevel::New);
            // An unknown level: its `undefined` cap is what `capTier` gives back.
            let tier = max_tier_for_trust(&trust).map(|max| cap_tier(base, max));
            matches.push(InterventionMatch {
                instinct_id: instinct.id.as_str().to_owned(),
                tier,
                action: tier.map(action_from_tier),
                reason: format!(
                    "lifecycle={} trustLevel={} confidence={}",
                    instinct.status.as_str(),
                    trust.as_str(),
                    number_to_string(instinct.confidence)
                ),
            });
        }
        InterventionResult {
            action: highest_priority_action(&matches),
            matches,
            tool_name: tool_name.to_owned(),
        }
    }

    /// The trust ladder for learned instincts: it never returns `auto_enabled`.
    pub fn advance_trust(&self, current: &TrustLevel, ctx: &TrustContext) -> TrustLevel {
        let from = if *current == TrustLevel::AutoEnabled {
            TrustLevel::WarnEnabled
        } else {
            current.clone()
        };
        if ctx.signal == TrustSignalKind::Rejection {
            return if from == TrustLevel::WarnEnabled {
                TrustLevel::SuggestOnly
            } else {
                TrustLevel::New
            };
        }
        match from {
            TrustLevel::New => {
                if ctx.approvals >= 1.0 {
                    TrustLevel::SuggestOnly
                } else {
                    TrustLevel::New
                }
            }
            TrustLevel::SuggestOnly => {
                if ctx.approvals >= 3.0 && ctx.rejections == 0.0 {
                    TrustLevel::WarnEnabled
                } else {
                    TrustLevel::SuggestOnly
                }
            }
            _ => TrustLevel::WarnEnabled,
        }
    }

    /// Writes an intervention log entry. The original's method is `async` and awaits nothing: the
    /// write happens at the call.
    pub fn log_intervention(
        &self,
        instinct_id: &str,
        tool_name: &str,
        tier: &str,
        action_taken: &str,
        user_id: Option<&str>,
    ) -> Result<(), LearningStorageError> {
        let id = random_hex::<8>();
        self.storage.log_intervention(&Intervention {
            id,
            instinct_id: instinct_id.to_owned(),
            tool_name: tool_name.to_owned(),
            tier: tier.to_owned(),
            action_taken: JsString::from(action_taken),
            user_id: user_id.map(str::to_owned),
            created_at: date_now(),
        })
    }
}
