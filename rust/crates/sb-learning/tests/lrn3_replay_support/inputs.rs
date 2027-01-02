//! The recorder's inputs as the port's types.

use sb_contracts::config::subsystem_config_types::BayesianConfig;
use sb_contracts::core::event_bus::{ToolErrorDetails, ToolResultEvent};
use sb_contracts::learning::hooks::error_learning_hooks::{
    ErrorAnalysis, ErrorContext, ResolutionContext,
};
use sb_contracts::learning::types::{ContextCondition, DEFAULT_LEARNING_CONFIG, LearningConfig};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::pipeline::learning_pipeline::PartialDimensions;
use sb_learning::learning::storage::json_records as json_of;

use crate::records::{boolean, get, list, number, string, text};

pub fn must(v: &Value, key: &str) -> String {
    string(v, key).unwrap_or_default()
}

pub fn must_text(v: &Value, key: &str) -> JsString {
    text(v, key).unwrap_or_default()
}

pub fn num(v: &Value, key: &str) -> f64 {
    number(v, key).unwrap_or_default()
}

pub fn flag(v: &Value, key: &str) -> bool {
    boolean(v, key).unwrap_or_default()
}

pub fn object(v: &Value, key: &str) -> Object {
    get(v, key)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

pub fn conditions(v: &Value) -> Vec<ContextCondition> {
    json_of::context_conditions(v.get("contextConditions").unwrap_or(&Value::Null))
}

pub fn config(v: &Value) -> LearningConfig {
    let mut config = DEFAULT_LEARNING_CONFIG.clone();
    if let Some(n) = number(v, "minConfidenceForCreation") {
        config.min_confidence_for_creation = n;
    }
    if let Some(n) = number(v, "maxInstincts") {
        config.max_instincts = n;
    }
    for (key, slot) in [
        ("batchSize", &mut config.batch_size),
        (
            "minObservationsBeforeLearning",
            &mut config.min_observations_before_learning,
        ),
        (
            "observationRetentionDays",
            &mut config.observation_retention_days,
        ),
        ("exposureRetentionDays", &mut config.exposure_retention_days),
        ("historyRetentionDays", &mut config.history_retention_days),
    ] {
        if let Some(n) = number(v, key) {
            *slot = n;
        }
    }
    if let Some(n) = number(v, "detectionIntervalMs") {
        config.detection_interval_ms = n;
    }
    if let Some(n) = number(v, "evolutionIntervalMs") {
        config.evolution_interval_ms = n;
    }
    if let Some(b) = boolean(v, "trajectoryLevelCredit") {
        config.trajectory_level_credit = b;
    }
    if let Some(b) = boolean(v, "enabled") {
        config.enabled = b;
    }
    config
}

pub fn dimensions(v: &Value) -> PartialDimensions {
    let of = |key: &str| get(v, "dimensions").and_then(|d| number(d, key));
    PartialDimensions {
        efficiency: of("efficiency"),
        correctness: of("correctness"),
        quality: of("quality"),
        best_practices: of("bestPractices"),
    }
}

pub fn bayesian(v: &Value) -> BayesianConfig {
    BayesianConfig {
        enabled: flag(v, "enabled"),
        deprecated_threshold: num(v, "deprecatedThreshold"),
        active_threshold: num(v, "activeThreshold"),
        evolution_threshold: num(v, "evolutionThreshold"),
        auto_evolve_threshold: num(v, "autoEvolveThreshold"),
        max_initial: num(v, "maxInitial"),
        cooling_period_days: num(v, "coolingPeriodDays"),
        cooling_min_observations: num(v, "coolingMinObservations"),
        cooling_max_failures: num(v, "coolingMaxFailures"),
        promotion_min_observations: num(v, "promotionMinObservations"),
        verdict_clean_success: num(v, "verdictCleanSuccess"),
        verdict_retry_success: num(v, "verdictRetrySuccess"),
        verdict_failure: num(v, "verdictFailure"),
    }
}

pub fn tool_result(v: &Value, t0: f64) -> ToolResultEvent {
    ToolResultEvent {
        session_id: must(v, "sessionId"),
        tool_name: must(v, "toolName"),
        input: object(v, "input").into(),
        output: must_text(v, "output"),
        success: flag(v, "success"),
        error_details: get(v, "errorDetails").map(|e| ToolErrorDetails {
            code: string(e, "code"),
            category: must(e, "category"),
            message: must_text(e, "message"),
            file: string(e, "file"),
            line: number(e, "line"),
        }),
        retry_count: number(v, "retryCount"),
        task_run_id: string(v, "taskRunId"),
        applied_instinct_ids: get(v, "appliedInstinctIds").map(|_| list(v, "appliedInstinctIds")),
        timestamp: t0 + num(v, "timestamp"),
    }
}

pub fn error_context(v: &Value, t0: f64) -> ErrorContext {
    let analysis = v.get("analysis").cloned().unwrap_or(Value::Null);
    let errors = get(&analysis, "errors").and_then(Value::as_array);
    ErrorContext {
        tool_name: must(v, "toolName"),
        error_output: must_text(v, "errorOutput"),
        analysis: ErrorAnalysis {
            has_errors: errors.is_some(),
            error_count: errors.map_or(0.0, |e| e.len() as f64),
            summary: must_text(&analysis, "summary"),
            recovery_injection: must_text(&analysis, "recoveryInjection"),
            learned_solutions: text(&analysis, "learnedSolutions"),
        },
        session_id: must(v, "sessionId"),
        task_run_id: string(v, "taskRunId"),
        user_id: string(v, "userId"),
        timestamp: t0 + num(v, "timestamp"),
        file_path: string(v, "filePath"),
        metadata: None,
    }
}

pub fn resolution(v: &Value, t0: f64) -> ResolutionContext {
    ResolutionContext {
        error_context: error_context(v.get("errorContext").unwrap(), t0),
        action: must_text(v, "action"),
        success: flag(v, "success"),
        resolution_tool: string(v, "resolutionTool"),
        resolution_time_ms: number(v, "resolutionTimeMs"),
        attempts: number(v, "attempts"),
        applied_instinct_ids: get(v, "appliedInstinctIds").map(|_| list(v, "appliedInstinctIds")),
        task_run_id: string(v, "taskRunId"),
        correlation_id: string(v, "correlationId"),
        derivation: string(v, "derivation").and_then(|d| {
            sb_contracts::learning::hooks::error_learning_hooks::ResolutionDerivation::parse(&d)
        }),
    }
}
