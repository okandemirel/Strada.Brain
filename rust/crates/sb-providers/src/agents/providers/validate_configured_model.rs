//! `agents/providers/validate-configured-model.ts`: a configured model id held against the
//! provider's live list. It only warns.

use sb_js::{to_lower_case, trim};

use super::provider_identity::to_bare_model_id;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelValidationResult {
    pub ok: bool,
    /// A suggested live fallback model id when not ok.
    pub corrected: Option<String>,
    pub reason: Option<String>,
}

fn tokenize(model_id: &str) -> Vec<String> {
    // `/[^a-z0-9]+/i` without `u`: only ASCII letters fold onto `a-z`.
    to_lower_case(trim(model_id))
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect()
}

fn shared_prefix_length(a: &[String], b: &[String]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// The live id that shares the longest leading token prefix; the earliest on a tie.
fn suggest_fallback(configured_model: &str, first: &str, rest: &[String]) -> String {
    let configured = tokenize(configured_model);
    let mut best = first;
    let mut best_score = shared_prefix_length(&configured, &tokenize(best));
    for candidate in rest {
        let score = shared_prefix_length(&configured, &tokenize(candidate));
        if score > best_score {
            best = candidate;
            best_score = score;
        }
    }
    best.to_owned()
}

pub fn validate_configured_model(
    provider: &str,
    configured_model: &str,
    live_model_ids: &[String],
) -> ModelValidationResult {
    let ok = ModelValidationResult {
        ok: true,
        ..ModelValidationResult::default()
    };
    // Discovery failed: nothing to validate against.
    let Some((first, rest)) = live_model_ids.split_first() else {
        return ok;
    };
    if live_model_ids.iter().any(|id| id == configured_model) {
        return ok;
    }
    let configured_bare = to_bare_model_id(Some(configured_model));
    if live_model_ids
        .iter()
        .any(|id| to_bare_model_id(Some(id)) == configured_bare)
    {
        return ok;
    }
    let corrected = suggest_fallback(configured_model, first, rest);
    let reason = format!(
        "Provider '{provider}' is configured with model '{configured_model}', which is not in the provider's current live model list. It may fail silently at runtime; consider '{corrected}'."
    );
    ModelValidationResult {
        ok: false,
        corrected: Some(corrected),
        reason: Some(reason),
    }
}
