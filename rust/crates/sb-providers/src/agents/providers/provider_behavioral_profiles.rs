//! `agents/providers/provider-behavioral-profiles.ts`: the static baseline profiles.

use sb_js::{JsString, to_lower_case, trim};

/// The 12 behavioral dimensions, in the order of the original's enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BehavioralDimension {
    AgentSwarm,
    DeepPlanning,
    FastExecution,
    ComplexReasoning,
    IntentUnderstanding,
    CodeRefactoring,
    ContextManagement,
    ToolCallReliability,
    StructuredOutput,
    CostEfficiency,
    MultilingualStrength,
    ErrorRecovery,
}

use BehavioralDimension as D;

pub const ALL_DIMENSIONS: [BehavioralDimension; 12] = [
    D::AgentSwarm,
    D::DeepPlanning,
    D::FastExecution,
    D::ComplexReasoning,
    D::IntentUnderstanding,
    D::CodeRefactoring,
    D::ContextManagement,
    D::ToolCallReliability,
    D::StructuredOutput,
    D::CostEfficiency,
    D::MultilingualStrength,
    D::ErrorRecovery,
];

impl BehavioralDimension {
    pub fn as_str(self) -> &'static str {
        match self {
            D::AgentSwarm => "agentSwarm",
            D::DeepPlanning => "deepPlanning",
            D::FastExecution => "fastExecution",
            D::ComplexReasoning => "complexReasoning",
            D::IntentUnderstanding => "intentUnderstanding",
            D::CodeRefactoring => "codeRefactoring",
            D::ContextManagement => "contextManagement",
            D::ToolCallReliability => "toolCallReliability",
            D::StructuredOutput => "structuredOutput",
            D::CostEfficiency => "costEfficiency",
            D::MultilingualStrength => "multilingualStrength",
            D::ErrorRecovery => "errorRecovery",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        ALL_DIMENSIONS.into_iter().find(|d| d.as_str() == text)
    }
}

/// A complete behavioral profile for a single provider.
#[derive(Clone, Debug, PartialEq)]
pub struct BehavioralProfile {
    pub provider_id: JsString,
    /// One score per dimension, in the order of [`ALL_DIMENSIONS`].
    scores: [f64; 12],
    pub best_workloads: Vec<&'static str>,
    pub updated_at: f64,
}

impl BehavioralProfile {
    pub fn new(
        provider_id: impl Into<JsString>,
        scores: [f64; 12],
        best_workloads: Vec<&'static str>,
        updated_at: f64,
    ) -> Self {
        Self {
            provider_id: provider_id.into(),
            scores,
            best_workloads,
            updated_at,
        }
    }

    pub fn score(&self, dimension: BehavioralDimension) -> f64 {
        let at = ALL_DIMENSIONS.iter().position(|d| *d == dimension);
        at.and_then(|i| self.scores.get(i).copied())
            .unwrap_or(f64::NAN)
    }

    pub fn scores(&self) -> impl Iterator<Item = (BehavioralDimension, f64)> + '_ {
        ALL_DIMENSIONS.into_iter().zip(self.scores)
    }
}

/// Workload types supported by the ranking system.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkloadType {
    Planning,
    Implementation,
    Review,
    Analysis,
    Coordination,
    Debugging,
}

/// The workload types, in the order of the weight table.
pub const WORKLOAD_TYPES: [WorkloadType; 6] = [
    WorkloadType::Planning,
    WorkloadType::Implementation,
    WorkloadType::Review,
    WorkloadType::Analysis,
    WorkloadType::Coordination,
    WorkloadType::Debugging,
];

impl WorkloadType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planning => "planning",
            Self::Implementation => "implementation",
            Self::Review => "review",
            Self::Analysis => "analysis",
            Self::Coordination => "coordination",
            Self::Debugging => "debugging",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        WORKLOAD_TYPES.into_iter().find(|w| w.as_str() == text)
    }
}

pub type DimensionWeight = (BehavioralDimension, f64);

/// `WORKLOAD_DIMENSION_WEIGHTS[workload]`.
pub fn workload_dimension_weights(workload: WorkloadType) -> &'static [DimensionWeight] {
    match workload {
        WorkloadType::Planning => &[
            (D::DeepPlanning, 0.35),
            (D::ComplexReasoning, 0.25),
            (D::IntentUnderstanding, 0.20),
            (D::ContextManagement, 0.20),
        ],
        WorkloadType::Implementation => &[
            (D::CodeRefactoring, 0.30),
            (D::ToolCallReliability, 0.25),
            (D::FastExecution, 0.20),
            (D::StructuredOutput, 0.15),
            (D::ErrorRecovery, 0.10),
        ],
        WorkloadType::Review => &[
            (D::ComplexReasoning, 0.30),
            (D::ContextManagement, 0.25),
            (D::IntentUnderstanding, 0.20),
            (D::CodeRefactoring, 0.15),
            (D::ErrorRecovery, 0.10),
        ],
        WorkloadType::Analysis => &[
            (D::ComplexReasoning, 0.25),
            (D::ContextManagement, 0.20),
            (D::DeepPlanning, 0.20),
            (D::MultilingualStrength, 0.20),
            (D::CostEfficiency, 0.15),
        ],
        WorkloadType::Coordination => &[
            (D::AgentSwarm, 0.30),
            (D::FastExecution, 0.25),
            (D::ToolCallReliability, 0.20),
            (D::ErrorRecovery, 0.15),
            (D::CostEfficiency, 0.10),
        ],
        WorkloadType::Debugging => &[
            (D::ComplexReasoning, 0.30),
            (D::ToolCallReliability, 0.25),
            (D::CodeRefactoring, 0.20),
            (D::ErrorRecovery, 0.15),
            (D::ContextManagement, 0.10),
        ],
    }
}

/// A ranked provider entry, as a leaderboard names it.
#[derive(Clone, Debug, PartialEq)]
pub struct RankedProvider {
    pub provider_id: String,
    pub composite_score: f64,
}

/// `Date.UTC(2026, 3, 1)`.
const BASELINE_TIMESTAMP: f64 = 1_775_001_600_000.0;

type Row = (&'static str, [f64; 12], &'static [&'static str]);

#[rustfmt::skip]
const BASELINES: [Row; 16] = [
    ("claude", [0.70, 0.95, 0.70, 0.92, 0.95, 0.93, 0.92, 0.80, 0.88, 0.55, 0.80, 0.90], &["planning", "review", "refactoring"]),
    ("openai", [0.65, 0.80, 0.90, 0.88, 0.85, 0.88, 0.85, 0.90, 0.90, 0.65, 0.75, 0.85], &["implementation", "debugging", "coordination"]),
    ("kimi", [0.95, 0.70, 0.45, 0.75, 0.70, 0.75, 0.55, 0.50, 0.80, 0.95, 0.90, 0.50], &["coordination", "analysis (swarm)"]),
    ("gemini", [0.60, 0.85, 0.75, 0.90, 0.80, 0.88, 0.95, 0.75, 0.75, 0.50, 0.80, 0.78], &["analysis", "review"]),
    ("deepseek", [0.40, 0.80, 0.55, 0.85, 0.65, 0.70, 0.70, 0.50, 0.60, 0.95, 0.65, 0.55], &["analysis (math)", "implementation (budget)"]),
    ("qwen", [0.80, 0.75, 0.70, 0.75, 0.80, 0.80, 0.85, 0.75, 0.65, 0.90, 0.95, 0.75], &["implementation (multilingual)", "analysis"]),
    ("minimax", [0.85, 0.80, 0.45, 0.80, 0.75, 0.80, 0.65, 0.85, 0.75, 0.55, 0.65, 0.80], &["coordination", "planning"]),
    ("mistral", [0.55, 0.70, 0.75, 0.70, 0.75, 0.85, 0.80, 0.80, 0.70, 0.88, 0.92, 0.70], &["implementation", "review (European langs)"]),
    ("groq", [0.40, 0.55, 0.95, 0.60, 0.60, 0.55, 0.60, 0.35, 0.50, 0.85, 0.55, 0.35], &["coordination (speed)", "classification"]),
    ("together", [0.60, 0.60, 0.80, 0.65, 0.60, 0.60, 0.65, 0.70, 0.65, 0.90, 0.75, 0.65], &["implementation (budget)", "analysis"]),
    ("fireworks", [0.55, 0.55, 0.90, 0.60, 0.55, 0.55, 0.60, 0.75, 0.92, 0.85, 0.75, 0.60], &["implementation (JSON)", "coordination (speed)"]),
    ("ollama", [0.35, 0.50, 0.70, 0.50, 0.45, 0.55, 0.40, 0.40, 0.45, 0.95, 0.55, 0.45], &["classification", "embeddings", "privacy"]),
    ("opencode", [0.55, 0.65, 0.88, 0.68, 0.72, 0.90, 0.70, 0.88, 0.86, 0.75, 0.60, 0.82], &["implementation (coding)", "debugging"]),
    ("opencode2", [0.55, 0.65, 0.88, 0.68, 0.72, 0.90, 0.70, 0.88, 0.86, 0.75, 0.60, 0.82], &["implementation (coding)", "debugging"]),
    ("opencode3", [0.55, 0.65, 0.88, 0.68, 0.72, 0.90, 0.70, 0.88, 0.86, 0.75, 0.60, 0.82], &["implementation (coding)", "debugging"]),
    ("openrouter", [0.62, 0.65, 0.65, 0.65, 0.65, 0.65, 0.65, 0.65, 0.65, 0.68, 0.65, 0.64], &["implementation", "analysis"]),
];

fn profile(row: &Row) -> BehavioralProfile {
    BehavioralProfile::new(row.0, row.1, row.2.to_vec(), BASELINE_TIMESTAMP)
}

/// `STATIC_BASELINE_PROFILES`, in the original's order.
pub fn static_baseline_profiles() -> Vec<BehavioralProfile> {
    BASELINES.iter().map(profile).collect()
}

/// `providerId.toLowerCase().trim()`.
pub(crate) fn lower_trimmed(text: &str) -> String {
    trim(&to_lower_case(text)).to_owned()
}

/// The static baseline of a provider; `None` for an unknown one.
pub fn get_baseline_profile(provider_id: &str) -> Option<BehavioralProfile> {
    let wanted = lower_trimmed(provider_id);
    BASELINES.iter().find(|row| row.0 == wanted).map(profile)
}
