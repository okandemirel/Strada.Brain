//! Error patterns, pattern matches and the pipeline's configuration.

use std::sync::LazyLock;

use sb_js::JsString;

use super::{ErrorCategory, ErrorPatternId, Instinct, InstinctId};
use crate::str_union::str_union;
use crate::types::index::JsonObject;

/// Milliseconds per calendar day.
pub const MS_PER_DAY: f64 = 86_400_000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct ErrorPattern {
    pub id: ErrorPatternId,
    pub name: JsString,
    pub category: ErrorCategory,
    /// A regex, as are the message and stack patterns.
    pub code_pattern: Option<JsString>,
    pub message_pattern: JsString,
    pub stack_pattern: Option<JsString>,
    pub file_patterns: Vec<JsString>,
    pub tool_patterns: Option<Vec<String>>,
    pub occurrence_count: f64,
    pub solution_instinct_id: Option<InstinctId>,
    pub first_seen: f64,
    pub last_seen: f64,
    pub average_resolution_ms: Option<f64>,
    pub is_active: bool,
}

str_union!(MatchType {
    Exact = "exact",
    Fuzzy = "fuzzy",
    Contextual = "contextual",
    ErrorCode = "error_code",
    Semantic = "semantic",
});

#[derive(Clone, Debug, PartialEq)]
pub struct PatternMatch {
    /// An instinct's or an error pattern's.
    pub id: String,
    pub r#type: MatchType,
    pub confidence: f64,
    pub relevance: f64,
    pub instinct: Option<Instinct>,
    pub error_pattern: Option<ErrorPattern>,
    pub match_reason: JsString,
    pub matched_fields: Vec<String>,
    pub priority: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PatternMatchInput {
    pub error_code: Option<String>,
    pub error_message: Option<JsString>,
    pub error_category: Option<ErrorCategory>,
    pub file_path: Option<String>,
    pub tool_name: Option<String>,
    pub language: Option<String>,
    pub context: Option<JsonObject>,
    pub session_id: Option<String>,
}

str_union!(LearningStrategy {
    Immediate = "immediate",
    Batch = "batch",
    Periodic = "periodic",
    OnDemand = "on_demand",
});

#[derive(Clone, Debug, PartialEq)]
pub struct LearningConfig {
    pub db_path: String,
    pub batch_size: f64,
    pub detection_interval_ms: f64,
    pub evolution_interval_ms: f64,
    pub min_confidence_for_creation: f64,
    pub max_instincts: f64,
    pub enabled: bool,
    pub strategy: LearningStrategy,
    pub min_observations_before_learning: f64,
    pub auto_archive_threshold: f64,
    pub trajectory_level_credit: bool,
    pub observation_retention_days: f64,
    pub exposure_retention_days: f64,
    pub history_retention_days: f64,
}

pub static DEFAULT_LEARNING_CONFIG: LazyLock<LearningConfig> = LazyLock::new(|| LearningConfig {
    db_path: "./data/learning.db".to_owned(),
    batch_size: 10.0,
    detection_interval_ms: 300_000.0,
    evolution_interval_ms: 3_600_000.0,
    min_confidence_for_creation: 0.4,
    max_instincts: 1000.0,
    enabled: true,
    strategy: LearningStrategy::Periodic,
    min_observations_before_learning: 5.0,
    auto_archive_threshold: 0.2,
    trajectory_level_credit: false,
    observation_retention_days: 30.0,
    exposure_retention_days: 90.0,
    history_retention_days: 180.0,
});
