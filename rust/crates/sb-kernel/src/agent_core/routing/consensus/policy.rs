//! The configuration of consensus and the choice of a strategy.

use sb_config::config::config_types::ConsensusMode;
use sb_contracts::agent_core::routing::routing_types::{
    ConsensusStrategy, TaskClassification, TaskCriticality, TaskType,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConsensusConfig {
    pub mode: ConsensusMode,
    /// From 0 to 1.
    pub threshold: f64,
    /// Hard timeout of one review call: a hung reviewer fails closed. 0 disables it.
    pub review_timeout_ms: f64,
}

pub const DEFAULT_CONSENSUS_CONFIG: ConsensusConfig = ConsensusConfig {
    mode: ConsensusMode::Auto,
    threshold: 0.5,
    review_timeout_ms: 60_000.0,
};

impl Default for ConsensusConfig {
    fn default() -> Self {
        DEFAULT_CONSENSUS_CONFIG
    }
}

pub(crate) fn should_consult(
    config: &ConsensusConfig,
    confidence: f64,
    task: TaskClassification,
    available_provider_count: f64,
) -> ConsensusStrategy {
    if config.mode == ConsensusMode::Disabled || available_provider_count < 2.0 {
        return ConsensusStrategy::Skip;
    }
    let critical = task.criticality == TaskCriticality::Critical;
    if config.mode == ConsensusMode::CriticalOnly && !critical {
        return ConsensusStrategy::Skip;
    }
    if config.mode != ConsensusMode::Always {
        if confidence >= config.threshold {
            return ConsensusStrategy::Skip;
        }
        if task.r#type == TaskType::DestructiveOperation || critical {
            return ConsensusStrategy::Review;
        }
    }
    if confidence < 0.4 {
        ConsensusStrategy::ReExecute
    } else {
        ConsensusStrategy::Review
    }
}
