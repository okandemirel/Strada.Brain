//! `agents/providers/provider-knowledge.ts`: provider snapshots from runtime capabilities and
//! model intelligence.

use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_js::number::{number_to_string, to_fixed};
use sb_js::{sort_by, to_lower_case};
use sb_values::common::cost_model::ModelRates;

use super::js_value::{max, min};
use super::provider_behavioral_profiles::{
    BehavioralProfile, WorkloadType, get_baseline_profile, workload_dimension_weights,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderWorkload {
    Planning,
    Implementation,
    Review,
    Analysis,
    Debugging,
    Documentation,
    Coordination,
}

impl ProviderWorkload {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planning => "planning",
            Self::Implementation => "implementation",
            Self::Review => "review",
            Self::Analysis => "analysis",
            Self::Debugging => "debugging",
            Self::Documentation => "documentation",
            Self::Coordination => "coordination",
        }
    }
}

/// The workloads in the order of the score object.
pub const PROVIDER_WORKLOADS: [ProviderWorkload; 7] = [
    ProviderWorkload::Planning,
    ProviderWorkload::Implementation,
    ProviderWorkload::Review,
    ProviderWorkload::Analysis,
    ProviderWorkload::Debugging,
    ProviderWorkload::Documentation,
    ProviderWorkload::Coordination,
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelCapabilitySnapshot {
    pub context_window: f64,
    pub max_output_tokens: Option<f64>,
    pub input_price_per_million: Option<f64>,
    pub output_price_per_million: Option<f64>,
    pub supports_vision: bool,
    pub supports_thinking: bool,
    pub supports_tool_calling: bool,
    pub supports_streaming: bool,
}

pub trait ModelIntelligenceLookup {
    fn get_model_info(&self, model_id: &str) -> Option<ModelCapabilitySnapshot>;

    /// Whether the lookup has a `getSeatPrice`: with one, its price counts and the model's own
    /// does not, known or not.
    fn has_seat_price(&self) -> bool {
        false
    }

    /// The price on the seat that serves it.
    fn get_seat_price(&self, _seat: &str, _model: &str) -> Option<ModelRates> {
        None
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderCapabilitySnapshot {
    pub context_window: Option<f64>,
    pub supports_vision: Option<bool>,
    pub supports_thinking: Option<bool>,
    pub supports_tool_calling: Option<bool>,
    pub supports_streaming: Option<bool>,
    pub special_features: Option<Vec<String>>,
}

/// `ProviderCapabilities | ProviderCapabilitySnapshot`.
#[derive(Clone, Copy, Debug)]
pub enum CapabilityView<'a> {
    Full(&'a ProviderCapabilities),
    Snapshot(&'a ProviderCapabilitySnapshot),
}

impl CapabilityView<'_> {
    fn context_window(self) -> Option<f64> {
        match self {
            Self::Full(c) => c.context_window,
            Self::Snapshot(c) => c.context_window,
        }
    }

    fn vision(self) -> Option<bool> {
        match self {
            Self::Full(c) => Some(c.vision),
            Self::Snapshot(c) => c.supports_vision,
        }
    }

    fn thinking(self) -> Option<bool> {
        match self {
            Self::Full(c) => c.thinking_supported,
            Self::Snapshot(c) => c.supports_thinking,
        }
    }

    fn tool_calling(self) -> Option<bool> {
        match self {
            Self::Full(c) => Some(c.tool_calling),
            Self::Snapshot(c) => c.supports_tool_calling,
        }
    }

    fn streaming(self) -> Option<bool> {
        match self {
            Self::Full(c) => Some(c.streaming),
            Self::Snapshot(c) => c.supports_streaming,
        }
    }

    fn special_features(&self) -> &[String] {
        match self {
            Self::Full(c) => c.special_features.as_deref().unwrap_or_default(),
            Self::Snapshot(c) => c.special_features.as_deref().unwrap_or_default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Economics {
    pub input_price_per_million: Option<f64>,
    pub output_price_per_million: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Capabilities {
    pub supports_vision: bool,
    pub supports_thinking: bool,
    pub supports_tool_calling: bool,
    pub supports_streaming: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderIntelligenceSnapshot {
    pub provider_name: String,
    pub provider_label: String,
    pub model_id: Option<String>,
    pub context_window: f64,
    pub max_messages: f64,
    pub strengths: Vec<String>,
    pub limitations: Vec<String>,
    pub behavioral_hints: Vec<String>,
    pub feature_tags: Vec<String>,
    /// In the order of [`PROVIDER_WORKLOADS`].
    pub workload_scores: [f64; 7],
    pub economics: Economics,
    pub capabilities: Capabilities,
}

impl ProviderIntelligenceSnapshot {
    /// `workloadScores[workload]`.
    pub fn workload_score(&self, workload: ProviderWorkload) -> f64 {
        PROVIDER_WORKLOADS
            .iter()
            .zip(self.workload_scores)
            .find(|(w, _)| **w == workload)
            .map_or(f64::NAN, |(_, score)| score)
    }
}

const DEFAULT_CONTEXT_WINDOW: f64 = 128_000.0;
const DEFAULT_MAX_MESSAGES: f64 = 40.0;

fn clamp(value: f64) -> f64 {
    max(0.0, min(1.0, value))
}

/// V8's `Math.log10` (fdlibm), which the platform's `log10` differs from in the last bit. Only
/// for a finite `x` of at least 1, or a `NaN` or infinity.
fn log10(x: f64) -> f64 {
    const IVLN10: f64 = 4.342_944_819_032_518_166_68e-1;
    const LOG10_2HI: f64 = 3.010_299_956_636_117_713_06e-1;
    const LOG10_2LO: f64 = 3.694_239_077_158_931_903_66e-13;
    if !x.is_finite() {
        return x + x;
    }
    let bits = x.to_bits();
    // The exponent of an `x` of at least 1 is not negative.
    let exponent = (bits >> 52) as i64 - 1023;
    let y = exponent as f64;
    let mantissa = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | (1023 << 52));
    let z = y * LOG10_2LO + IVLN10 * libm::log(mantissa);
    z + y * LOG10_2HI
}

fn normalize_context_window(tokens: f64) -> f64 {
    clamp(log10(max(tokens, 4_000.0)) / log10(1_000_000.0))
}

fn has_any(features: &[String], tags: &[&str]) -> bool {
    tags.iter()
        .any(|tag| features.iter().any(|feature| feature == tag))
}

/// `formatPrice`.
fn format_price(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 {
        number_to_string(value)
    } else {
        fixed2(value)
    }
}

/// `value.toFixed(2)`: 2 digits are always in range.
fn fixed2(value: f64) -> String {
    to_fixed(value, 2).unwrap_or_default()
}

fn resolve_max_messages(context_window: f64) -> f64 {
    if context_window >= 1_000_000.0 {
        80.0
    } else if context_window >= 250_000.0 {
        60.0
    } else if context_window <= 16_000.0 {
        20.0
    } else {
        DEFAULT_MAX_MESSAGES
    }
}

fn add_once(tags: &mut Vec<String>, tag: String) {
    if !tags.contains(&tag) {
        tags.push(tag);
    }
}

fn build_feature_tags(
    caps: Option<CapabilityView<'_>>,
    model: Option<&ModelCapabilitySnapshot>,
    context_window: f64,
) -> Vec<String> {
    let mut tags = Vec::new();
    for feature in caps.iter().flat_map(CapabilityView::special_features) {
        add_once(&mut tags, to_lower_case(feature).replace('_', "-"));
    }
    if context_window >= 250_000.0 {
        add_once(&mut tags, "long-context".to_owned());
    }
    let stated = [
        (
            model
                .map(|m| m.supports_vision)
                .or_else(|| caps.and_then(CapabilityView::vision)),
            "multimodal",
        ),
        (
            model
                .map(|m| m.supports_thinking)
                .or_else(|| caps.and_then(CapabilityView::thinking)),
            "reasoning",
        ),
        (
            model
                .map(|m| m.supports_tool_calling)
                .or_else(|| caps.and_then(CapabilityView::tool_calling)),
            "tool-calling",
        ),
        (
            model
                .map(|m| m.supports_streaming)
                .or_else(|| caps.and_then(CapabilityView::streaming)),
            "streaming",
        ),
    ];
    for (supported, tag) in stated {
        if supported == Some(true) {
            add_once(&mut tags, tag.to_owned());
        }
    }
    tags
}

const SEARCH: [&str; 3] = ["grounding", "search", "web-search"];
const LOCAL: [&str; 3] = ["local-inference", "privacy", "offline"];
const FAST: [&str; 2] = ["fast-inference", "latency-sensitive"];

fn lines_where<const N: usize>(entries: [(bool, &str); N]) -> Vec<String> {
    entries
        .iter()
        .filter(|(holds, _)| *holds)
        .map(|(_, line)| (*line).to_owned())
        .collect()
}

fn build_strengths(context_window: f64, caps: Capabilities, tags: &[String]) -> Vec<String> {
    let mut strengths = lines_where([
        (context_window >= 250_000.0, "Long context window"),
        (caps.supports_thinking, "Reasoning support"),
        (caps.supports_tool_calling, "Native tool calling"),
        (caps.supports_vision, "Multimodal input"),
        (has_any(tags, &SEARCH), "Grounding/search support"),
        (has_any(tags, &FAST), "Latency-optimized inference"),
        (has_any(tags, &LOCAL), "Local/offline execution"),
        (
            has_any(tags, &["json-mode", "function-calling"]),
            "Structured output support",
        ),
    ]);
    if strengths.is_empty() {
        strengths.push("General-purpose inference".to_owned());
    }
    strengths
}

fn build_limitations(context_window: f64, caps: Capabilities, tags: &[String]) -> Vec<String> {
    lines_where([
        (context_window < 32_000.0, "Smaller context window"),
        (!caps.supports_thinking, "No explicit reasoning channel"),
        (!caps.supports_vision, "No multimodal input"),
        (!caps.supports_tool_calling, "No native tool calling"),
        (!has_any(tags, &SEARCH), "No live search/grounding hints"),
    ])
}

fn build_behavioral_hints(caps: Capabilities, tags: &[String]) -> Vec<String> {
    lines_where([
        (
            caps.supports_tool_calling,
            "Prefer structured tool calls when available",
        ),
        (
            has_any(tags, &SEARCH),
            "Use grounding or search for time-sensitive factual tasks",
        ),
        (
            has_any(tags, &["prompt-caching", "context-caching"]),
            "Keep stable system prompts to benefit from caching",
        ),
        (
            has_any(
                tags,
                &[
                    "adaptive-thinking",
                    "thinking-level",
                    "reasoning",
                    "reasoning-details",
                ],
            ),
            "Escalate reasoning depth only for complex tasks",
        ),
        (
            has_any(tags, &["code-execution", "coding", "code-generation"]),
            "Pair coding output with execution or verification tools",
        ),
        (
            has_any(tags, &LOCAL),
            "Prefer concise prompts to stay within local model budgets",
        ),
    ])
}

fn cheapness_score(economics: Economics, features: &[String]) -> f64 {
    if has_any(features, &LOCAL) {
        return 1.0;
    }
    let input = economics.input_price_per_million;
    let output = economics.output_price_per_million;
    let total = input.unwrap_or(0.0) + output.unwrap_or(0.0);
    if input.is_none() && output.is_none() {
        0.5
    } else if total <= 1.0 {
        1.0
    } else if total <= 4.0 {
        0.82
    } else if total <= 10.0 {
        0.62
    } else if total <= 20.0 {
        0.38
    } else {
        0.2
    }
}

fn behavioral_score(profile: &BehavioralProfile, workload: ProviderWorkload) -> Option<f64> {
    let weights = workload_dimension_weights(WorkloadType::parse(workload.as_str())?);
    let mut score = 0.0;
    for (dimension, weight) in weights {
        score += profile.score(*dimension) * weight;
    }
    Some(score)
}

fn workload_scores(
    provider_name: &str,
    context_window: f64,
    feature_tags: &[String],
    caps: Capabilities,
    economics: Economics,
    behavioral: Option<&BehavioralProfile>,
) -> [f64; 7] {
    let features: Vec<String> = feature_tags.iter().map(|t| to_lower_case(t)).collect();
    let flag = |held: bool, otherwise: f64| if held { 1.0 } else { otherwise };
    let context = normalize_context_window(context_window);
    let thinking = flag(caps.supports_thinking, 0.45);
    let tool_calling = flag(caps.supports_tool_calling, 0.25);
    let vision = flag(caps.supports_vision, 0.0);
    let streaming = flag(caps.supports_streaming, 0.35);
    let search = flag(
        has_any(&features, &["search", "grounding", "web-search"]),
        0.0,
    );
    let coding = flag(
        has_any(&features, &["coding", "code-generation", "code-execution"]),
        0.0,
    );
    let reviewer = flag(
        has_any(
            &features,
            &["prompt-caching", "context-caching", "json-mode"],
        ),
        0.0,
    );
    let multilingual = flag(has_any(&features, &["multilingual"]), 0.0);
    let cheapness = cheapness_score(economics, &features);
    let speed = flag(has_any(&features, &FAST), 0.55);

    let mut scores = [
        // planning
        clamp(
            0.35 * thinking
                + 0.25 * context
                + 0.15 * tool_calling
                + 0.15 * search
                + 0.10 * reviewer,
        ),
        // implementation
        clamp(
            0.35 * tool_calling
                + 0.20 * context
                + 0.20 * coding
                + 0.15 * thinking
                + 0.10 * streaming,
        ),
        // review
        clamp(
            0.30 * thinking
                + 0.20 * tool_calling
                + 0.20 * context
                + 0.20 * reviewer
                + 0.10 * streaming,
        ),
        // analysis
        clamp(
            0.25 * thinking
                + 0.20 * context
                + 0.20 * search
                + 0.15 * vision
                + 0.10 * streaming
                + 0.10 * reviewer,
        ),
        // debugging
        clamp(
            0.30 * thinking + 0.25 * tool_calling + 0.20 * context + 0.15 * coding + 0.10 * search,
        ),
        // documentation
        clamp(
            0.25 * thinking
                + 0.20 * context
                + 0.20 * streaming
                + 0.20 * cheapness
                + 0.15 * multilingual,
        ),
        // coordination
        clamp(
            0.25 * streaming
                + 0.20 * speed
                + 0.20 * tool_calling
                + 0.20 * cheapness
                + 0.15 * context,
        ),
    ];

    // A supplied profile wins over the static baseline.
    let baseline = match behavioral {
        None if !provider_name.is_empty() => get_baseline_profile(provider_name),
        _ => None,
    };
    let Some(profile) = behavioral.or(baseline.as_ref()) else {
        return scores;
    };
    for (workload, score) in PROVIDER_WORKLOADS.into_iter().zip(&mut scores) {
        if let Some(behavioral) = behavioral_score(profile, workload) {
            *score = clamp(behavioral);
        }
    }
    scores
}

/// A context window in tokens, as `1000K`.
pub fn format_context_window(tokens: f64) -> String {
    format!("{}K", to_fixed(tokens / 1000.0, 0).unwrap_or_default())
}

pub fn get_provider_intelligence_snapshot(
    provider_name: &str,
    model_id: Option<&str>,
    model_intelligence: Option<&dyn ModelIntelligenceLookup>,
    caps: Option<CapabilityView<'_>>,
    provider_label: Option<&str>,
    behavioral_profile: Option<&BehavioralProfile>,
) -> ProviderIntelligenceSnapshot {
    let asked = model_id.filter(|id| !id.is_empty());
    let model = asked.and_then(|id| model_intelligence?.get_model_info(id));
    let context_window = model
        .as_ref()
        .map(|m| m.context_window)
        .or_else(|| caps.and_then(CapabilityView::context_window))
        .unwrap_or(DEFAULT_CONTEXT_WINDOW);
    let stated = |from_model: Option<bool>, from_caps: fn(CapabilityView<'_>) -> Option<bool>| {
        from_model.or_else(|| caps.and_then(from_caps))
    };
    let model_ref = model.as_ref();
    let capabilities = Capabilities {
        supports_vision: stated(model_ref.map(|m| m.supports_vision), |c| c.vision())
            .unwrap_or(false),
        supports_thinking: stated(model_ref.map(|m| m.supports_thinking), |c| c.thinking())
            .unwrap_or(false),
        supports_tool_calling: stated(model_ref.map(|m| m.supports_tool_calling), |c| {
            c.tool_calling()
        })
        .unwrap_or(false),
        supports_streaming: stated(model_ref.map(|m| m.supports_streaming), |c| c.streaming())
            .unwrap_or(true),
    };
    let feature_tags = build_feature_tags(caps, model_ref, context_window);
    let seats = model_intelligence.filter(|lookup| lookup.has_seat_price());
    let economics = match seats {
        Some(lookup) => {
            let rates = asked.and_then(|id| lookup.get_seat_price(provider_name, id));
            Economics {
                input_price_per_million: rates.map(|r| r.input),
                output_price_per_million: rates.map(|r| r.output),
            }
        }
        None => Economics {
            input_price_per_million: model_ref.and_then(|m| m.input_price_per_million),
            output_price_per_million: model_ref.and_then(|m| m.output_price_per_million),
        },
    };

    let mut strengths = build_strengths(context_window, capabilities, &feature_tags);
    let baseline = match behavioral_profile {
        Some(_) => None,
        None => get_baseline_profile(provider_name),
    };
    if let Some(profile) = behavioral_profile.or(baseline.as_ref()) {
        let existing: Vec<String> = strengths.iter().map(|s| to_lower_case(s)).collect();
        for workload in &profile.best_workloads {
            let label = format!("Best for {workload}");
            if !existing.contains(&to_lower_case(&label)) {
                strengths.push(label);
            }
        }
    }

    ProviderIntelligenceSnapshot {
        provider_name: provider_name.to_owned(),
        provider_label: provider_label.unwrap_or(provider_name).to_owned(),
        model_id: model_id.map(str::to_owned),
        context_window,
        max_messages: resolve_max_messages(context_window),
        strengths,
        limitations: build_limitations(context_window, capabilities, &feature_tags),
        behavioral_hints: build_behavioral_hints(capabilities, &feature_tags),
        workload_scores: workload_scores(
            provider_name,
            context_window,
            &feature_tags,
            capabilities,
            economics,
            behavioral_profile,
        ),
        feature_tags,
        economics,
        capabilities,
    }
}

fn top_workloads(scores: &[f64; 7]) -> Vec<String> {
    let mut ranked: Vec<(ProviderWorkload, f64)> =
        PROVIDER_WORKLOADS.into_iter().zip(*scores).collect();
    sort_by(&mut ranked, |left, right| right.1 - left.1);
    ranked
        .iter()
        .take(3)
        .map(|(workload, score)| format!("{} ({})", workload.as_str(), fixed2(*score)))
        .collect()
}

fn yes_no(held: bool) -> &'static str {
    if held { "yes" } else { "no" }
}

fn joined_or<'a>(
    items: &[String],
    separator: &str,
    otherwise: &'a str,
) -> std::borrow::Cow<'a, str> {
    let joined = items.join(separator);
    if joined.is_empty() {
        otherwise.into()
    } else {
        joined.into()
    }
}

/// The provider intelligence section of the system prompt.
pub fn build_provider_intelligence(
    provider_name: &str,
    model_id: Option<&str>,
    model_intelligence: Option<&dyn ModelIntelligenceLookup>,
    caps: Option<CapabilityView<'_>>,
    provider_label: Option<&str>,
) -> String {
    let snapshot = get_provider_intelligence_snapshot(
        provider_name,
        model_id,
        model_intelligence,
        caps,
        provider_label,
        None,
    );
    let c = snapshot.capabilities;
    let mut lines = vec![
        "\n## Current Provider Intelligence".to_owned(),
        format!("Provider: {}", snapshot.provider_label),
        format!(
            "Model: {}",
            snapshot.model_id.as_deref().unwrap_or("default")
        ),
        format!(
            "Context Window: {} tokens",
            format_context_window(snapshot.context_window)
        ),
        format!(
            "Recommended Max Messages: {}",
            number_to_string(snapshot.max_messages)
        ),
        format!(
            "Top Roles: {}",
            top_workloads(&snapshot.workload_scores).join(", ")
        ),
        format!(
            "Feature Tags: {}",
            joined_or(&snapshot.feature_tags, ", ", "none")
        ),
        format!(
            "Capabilities: thinking={}, tool_calling={}, vision={}, streaming={}",
            yes_no(c.supports_thinking),
            yes_no(c.supports_tool_calling),
            yes_no(c.supports_vision),
            yes_no(c.supports_streaming)
        ),
    ];
    let input = snapshot.economics.input_price_per_million.map(format_price);
    let output = snapshot
        .economics
        .output_price_per_million
        .map(format_price);
    if input.is_some() || output.is_some() {
        lines.push(format!(
            "Pricing (per 1M tokens): input={}, output={}",
            input.as_deref().unwrap_or("unknown"),
            output.as_deref().unwrap_or("unknown")
        ));
    }
    if !snapshot.strengths.is_empty() {
        lines.push(format!("Strengths: {}", snapshot.strengths.join(", ")));
    }
    if !snapshot.limitations.is_empty() {
        lines.push(format!("Limitations: {}", snapshot.limitations.join(", ")));
    }
    if !snapshot.behavioral_hints.is_empty() {
        lines.push(format!("Hints: {}", snapshot.behavioral_hints.join(". ")));
    }
    lines.join("\n")
}

/// The recommended max messages for conversation trimming.
pub fn get_recommended_max_messages(
    provider_name: &str,
    model_id: Option<&str>,
    model_intelligence: Option<&dyn ModelIntelligenceLookup>,
    caps: Option<CapabilityView<'_>>,
    provider_label: Option<&str>,
) -> f64 {
    get_provider_intelligence_snapshot(
        provider_name,
        model_id,
        model_intelligence,
        caps,
        provider_label,
        None,
    )
    .max_messages
}
