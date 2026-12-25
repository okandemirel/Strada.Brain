//! The `superRefine` of `configSchema`: the Bayesian threshold order and the credential gate.

use sb_js::json::Value;
use sb_js::zod::{PathSegment, Refinement};

/// `if (data.x)` for a string field.
fn has(data: &Value, key: &str) -> bool {
    data.get(key)
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
}

fn is(data: &Value, key: &str, wanted: &str) -> bool {
    data.get(key)
        .and_then(Value::as_str)
        .is_some_and(|s| *s == *wanted)
}

/// `NaN` compares as neither, which is what a missing number does.
fn number(data: &Value, key: &str) -> f64 {
    data.get(key).and_then(Value::as_number).unwrap_or(f64::NAN)
}

pub(super) fn super_refine(data: &Value, ctx: &mut Refinement) {
    let mut refuse = |message: &str, path: &str| {
        ctx.add_at(message, [PathSegment::Key(path.into())]);
    };
    // deprecated < active < evolution < autoEvolve
    let deprecated = number(data, "bayesianDeprecatedThreshold");
    let active = number(data, "bayesianActiveThreshold");
    let evolution = number(data, "bayesianEvolutionThreshold");
    let auto_evolve = number(data, "bayesianAutoEvolveThreshold");
    if deprecated >= active {
        refuse(
            "BAYESIAN_DEPRECATED_THRESHOLD must be less than BAYESIAN_ACTIVE_THRESHOLD",
            "bayesianDeprecatedThreshold",
        );
    }
    if active >= evolution {
        refuse(
            "BAYESIAN_ACTIVE_THRESHOLD must be less than BAYESIAN_EVOLUTION_THRESHOLD",
            "bayesianActiveThreshold",
        );
    }
    if evolution >= auto_evolve {
        refuse(
            "BAYESIAN_EVOLUTION_THRESHOLD must be less than BAYESIAN_AUTO_EVOLVE_THRESHOLD",
            "bayesianEvolutionThreshold",
        );
    }
    if number(data, "bayesianMaxInitial") > active {
        refuse(
            "BAYESIAN_MAX_INITIAL must not exceed BAYESIAN_ACTIVE_THRESHOLD",
            "bayesianMaxInitial",
        );
    }
    // At least one AI provider key must be present, or ollama must be in the chain.
    let has_any_key = [
        "anthropicApiKey",
        "openaiApiKey",
        "deepseekApiKey",
        "qwenApiKey",
        "kimiApiKey",
        "minimaxApiKey",
        "groqApiKey",
        "mistralApiKey",
        "togetherApiKey",
        "fireworksApiKey",
        "geminiApiKey",
        "opencodeApiKey",
        "opencode2ApiKey",
        "opencode3ApiKey",
        "openrouterApiKey",
    ]
    .iter()
    .any(|key| has(data, key));
    let claude_subscription = is(data, "anthropicAuthMode", "claude-subscription");
    let has_anthropic_subscription = claude_subscription && has(data, "anthropicAuthToken");
    let has_openai_subscription = is(data, "openaiAuthMode", "chatgpt-subscription")
        || (has(data, "openaiSubscriptionAccessToken") && has(data, "openaiSubscriptionAccountId"))
        || has(data, "openaiChatgptAuthFile");
    let has_ollama = data
        .get("providerChain")
        .and_then(Value::as_str)
        .is_some_and(|chain| chain.index_of(&"ollama".into(), 0).is_some());

    if claude_subscription && !has(data, "anthropicAuthToken") {
        refuse(
            "ANTHROPIC_AUTH_TOKEN is required when ANTHROPIC_AUTH_MODE=claude-subscription",
            "anthropicAuthToken",
        );
    }
    if !has_any_key && !has_anthropic_subscription && !has_openai_subscription && !has_ollama {
        refuse(
            "At least one AI provider API key is required (or use Ollama)",
            "anthropicApiKey",
        );
    }
}
