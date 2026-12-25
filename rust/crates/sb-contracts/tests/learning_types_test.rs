//! `learning/types.test.ts`. The original's object literals do not all fit its own types; the
//! shapes here are the types' and the assertions are the original's.

#![allow(clippy::unwrap_used)]

use sb_contracts::learning::types::*;
use sb_js::JsString;
use sb_js::json::Object;

#[test]
fn should_have_correct_threshold_values() {
    assert_eq!(CONFIDENCE_THRESHOLDS::PROPOSED, 0.0);
    assert_eq!(CONFIDENCE_THRESHOLDS::ACTIVE, 0.7);
    assert_eq!(CONFIDENCE_THRESHOLDS::DEPRECATED, 0.3);
    assert_eq!(CONFIDENCE_THRESHOLDS::EVOLUTION, 0.9);
}

#[test]
fn should_have_thresholds_in_logical_order() {
    let [proposed, active, deprecated, evolution] =
        ["PROPOSED", "ACTIVE", "DEPRECATED", "EVOLUTION"].map(|name| {
            let found = CONFIDENCE_THRESHOLDS::ENTRIES.iter().find(|e| e.0 == name);
            found.unwrap().1
        });
    assert!(proposed < deprecated);
    assert!(deprecated < active);
    assert!(active < evolution);
}

#[test]
fn should_have_reasonable_default_values() {
    let config = &*DEFAULT_LEARNING_CONFIG;
    assert_eq!(config.db_path, "./data/learning.db");
    assert_eq!(config.batch_size, 10.0);
    assert!(config.enabled);
    assert!(config.min_confidence_for_creation <= CONFIDENCE_THRESHOLDS::MAX_INITIAL);
    assert_eq!(config.max_instincts, 1000.0);
}

#[test]
fn should_have_positive_time_intervals() {
    assert!(DEFAULT_LEARNING_CONFIG.detection_interval_ms > 0.0);
    assert!(DEFAULT_LEARNING_CONFIG.evolution_interval_ms > 0.0);
}

#[test]
fn should_allow_creating_a_valid_instinct_object() {
    let instinct = Instinct {
        id: "test-instinct-1".to_owned(),
        name: JsString::from("Test Instinct"),
        r#type: InstinctType::ErrorFix,
        status: InstinctStatus::Proposed,
        confidence: 0.5,
        trigger_pattern: JsString::from("CS0246"),
        action: JsString::from("Add using directive"),
        context_conditions: vec![ContextCondition {
            id: "ctx_1".to_owned(),
            r#type: ContextConditionType::ErrorCode,
            value: JsString::from("CS0246"),
            r#match: MatchMode::Include,
            weight: None,
            description: None,
            read_from: Object::new(),
        }],
        stats: InstinctStats::default(),
        created_at: 1.0,
        updated_at: 1.0,
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: None,
        bayesian_alpha: None,
        bayesian_beta: None,
        cooling_started_at: None,
        cooling_failures: None,
        origin_session_id: None,
        origin_boot_count: None,
        cross_session_hit_count: None,
        migrated_at: None,
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: None,
        seed: None,
        scope_type: None,
        user_id: None,
    };
    assert_eq!(instinct.id, "test-instinct-1");
    assert_eq!(instinct.r#type.as_str(), "error_fix");
    assert_eq!(instinct.status.as_str(), "proposed");
    assert_eq!(instinct.confidence, 0.5);
}

#[test]
fn should_allow_creating_a_valid_trajectory_object() {
    let step = |number: f64, tool: &str, result| TrajectoryStep {
        step_number: number,
        tool_name: tool.to_owned(),
        input: Object::new(),
        result,
        timestamp: 1.0,
        duration_ms: 1.0,
        applied_instinct_id: None,
        context: None,
        read_from: Object::new(),
    };
    let trajectory = Trajectory {
        id: "traj-1".to_owned(),
        session_id: "session-1".to_owned(),
        chat_id: None,
        task_run_id: None,
        user_id: None,
        project_id: None,
        task_description: JsString::from("Test task"),
        steps: vec![
            step(
                1.0,
                "dotnet_build",
                TrajectoryStepResult::Error {
                    error: Box::new(ErrorDetails {
                        code: None,
                        category: ErrorCategory::Unknown,
                        message: JsString::from("Build failed"),
                        file: None,
                        line: None,
                        stack_trace: None,
                        suggested_fixes: None,
                        read_from: Object::new(),
                    }),
                },
            ),
            step(
                2.0,
                "file_edit",
                TrajectoryStepResult::Success {
                    output: JsString::from("Fixed"),
                    data: None,
                },
            ),
        ],
        outcome: TrajectoryOutcome {
            success: true,
            final_output: None,
            total_steps: 2.0,
            had_errors: true,
            error_count: 1.0,
            duration_ms: 1000.0,
            completion_rate: 1.0,
            replay_context: None,
            read_from: Object::new(),
        },
        applied_instinct_ids: Vec::new(),
        created_at: 1.0,
        processed: false,
        processing_metadata: None,
    };
    assert_eq!(trajectory.steps.len(), 2);
    assert!(trajectory.outcome.success);
    assert!(!trajectory.processed);
}

#[test]
fn should_allow_creating_different_observation_types() {
    let tool = Observation {
        id: "obs-1".to_owned(),
        r#type: ObservationType::ToolUse,
        session_id: "session-1".to_owned(),
        chat_id: None,
        tool_name: Some("dotnet_build".to_owned()),
        input: None,
        output: Some(JsString::from("Build succeeded")),
        success: Some(true),
        error_details: None,
        correction: None,
        feedback: None,
        timestamp: 1.0,
        processed: false,
        trajectory_id: None,
    };
    let correction = Observation {
        id: "obs-2".to_owned(),
        r#type: ObservationType::Correction,
        correction: Some(JsString::from("Use correct namespace")),
        ..tool.clone()
    };
    assert_eq!(tool.r#type.as_str(), "tool_use");
    assert_eq!(correction.r#type.as_str(), "correction");
}

#[test]
fn should_allow_creating_a_valid_error_pattern() {
    let pattern = ErrorPattern {
        id: "pattern-1".to_owned(),
        name: JsString::from("Missing Type Error"),
        category: ErrorCategory::from("missing_type"),
        code_pattern: Some(JsString::from("CS0246")),
        message_pattern: JsString::from("The type or namespace name '%NAME%' could not be found"),
        stack_pattern: None,
        file_patterns: vec![JsString::from(".cs")],
        tool_patterns: None,
        occurrence_count: 5.0,
        solution_instinct_id: None,
        first_seen: 1.0,
        last_seen: 1.0,
        average_resolution_ms: None,
        is_active: true,
    };
    assert_eq!(pattern.category.as_str(), "missing_type");
    assert_eq!(pattern.occurrence_count, 5.0);
}
