//! `agent-core/routing/confidence-estimator.ts`: how sure the agent's output looks, from the
//! run's state. No model call.

use sb_contracts::agent_core::routing::routing_types::{TaskClassification, TaskComplexity};
use sb_contracts::agents::agent_state::StepResult;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;

use crate::math::{js_max, js_min};

/// What the estimate reads of the agent's state.
#[derive(Clone, Copy, Debug)]
pub struct AgentStateRef<'a> {
    pub consecutive_errors: f64,
    pub step_results: &'a [StepResult],
}

#[derive(Clone, Copy, Debug)]
pub struct EstimateContext<'a> {
    pub task: TaskClassification,
    pub provider_name: &'a str,
    pub provider_capabilities: Option<&'a ProviderCapabilities>,
    pub agent_state: AgentStateRef<'a>,
    pub response_length: f64,
}

fn infer_capability_tier(capabilities: Option<&ProviderCapabilities>) -> f64 {
    let Some(capabilities) = capabilities else {
        return 3.0;
    };
    let mut score = 1.0;
    if capabilities.tool_calling {
        score += 1.0;
    }
    if capabilities.thinking_supported == Some(true) {
        score += 1.0;
    }
    if capabilities.context_window.is_some_and(|w| w >= 100_000.0) {
        score += 1.0;
    }
    if capabilities.max_tokens >= 16_000.0 {
        score += 0.5;
    }
    let special = capabilities.special_features.as_deref().unwrap_or_default();
    if special.iter().any(|feature| {
        matches!(
            feature.as_str(),
            "search" | "reviewer" | "prompt-caching" | "context-caching"
        )
    }) {
        score += 0.5;
    }
    js_min(6.0, js_max(1.0, sb_js::number::round(score)))
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ConfidenceEstimator;

impl ConfidenceEstimator {
    pub fn new() -> Self {
        Self
    }

    /// From 0 (no confidence) to 1.
    pub fn estimate(&self, context: &EstimateContext<'_>) -> f64 {
        let mut score = 0.7;

        // The session's error rate.
        let steps = context.agent_state.step_results;
        if !steps.is_empty() {
            let failed = steps.iter().filter(|step| !step.success).count();
            score -= failed as f64 / steps.len() as f64 * 0.3;
        }

        // Complexity against capability.
        let complexity = match context.task.complexity {
            TaskComplexity::Trivial => 1.0,
            TaskComplexity::Simple => 2.0,
            TaskComplexity::Moderate => 3.0,
            TaskComplexity::Complex => 4.0,
        };
        let capability = infer_capability_tier(context.provider_capabilities);
        if complexity > capability {
            score -= (complexity - capability) * 0.08;
        }

        let errors = context.agent_state.consecutive_errors;
        if errors >= 3.0 {
            score -= 0.25;
        } else if errors >= 2.0 {
            score -= 0.15;
        } else if errors >= 1.0 {
            score -= 0.05;
        }

        // A response of unusual length.
        if context.response_length < 10.0 {
            score -= 0.15;
        } else if context.response_length > 10000.0
            && context.task.complexity == TaskComplexity::Trivial
        {
            score -= 0.10;
        }

        js_min(1.0, js_max(0.0, score))
    }
}
