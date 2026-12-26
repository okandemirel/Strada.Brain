//! `agents/multi/delegation/tier-resolution.ts`: the three declarations model selection reads.

use crate::re;

re::fixed!(FINE_TUNE, r"^ft:", "i");
re::fixed!(OLLAMA_CLOUD, r"[-:]cloud$", "i");
re::fixed!(DEEP_RESEARCH, r"deep-research", "i");
re::fixed!(SEARCH_ENDPOINT, r"search-(preview|api)", "i");
re::fixed!(
    OTHER_TASK,
    r"\b(whisper|tts|dall-e|embedding|moderation|rerank)\b",
    "i"
);
re::fixed!(
    OTHER_MODALITY,
    r"(audio|realtime|transcribe|speech|image|video)",
    "i"
);

/// Ids that must never be auto-selected, even when they score well.
pub fn is_never_auto_selected(model_id: &str) -> bool {
    [
        &FINE_TUNE,
        &OLLAMA_CLOUD,
        &DEEP_RESEARCH,
        &SEARCH_ENDPOINT,
        &OTHER_TASK,
        &OTHER_MODALITY,
    ]
    .iter()
    .any(|expression| re::test(expression, model_id).unwrap_or(false))
}

/// An unknown price is above every ceiling: never free, never auto-selected.
pub fn blended_price(input_per_million: Option<f64>, output_per_million: Option<f64>) -> f64 {
    match (input_per_million, output_per_million) {
        (Some(input), Some(output)) => input * 0.25 + output * 0.75,
        _ => f64::INFINITY,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TierSpec {
    pub provider: String,
    pub model: String,
}

pub fn parse_tier_spec(spec: &str) -> Option<TierSpec> {
    let (provider, model) = spec.split_once(':')?;
    if provider.is_empty() || model.is_empty() {
        return None;
    }
    Some(TierSpec {
        provider: provider.to_owned(),
        model: model.to_owned(),
    })
}
