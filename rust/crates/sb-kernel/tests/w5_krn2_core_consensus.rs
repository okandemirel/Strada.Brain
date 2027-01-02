//! `agent-core/routing/consensus-manager.test.ts`.
#![allow(clippy::unwrap_used)]

mod w5_krn2_core_common;

use std::rc::Rc;
use std::sync::Once;

use sb_config::config::config_types::ConsensusMode;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::StepResult;
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderCapabilities, ProviderResponse, ProviderServedBy, ToolCall,
};
use sb_contracts::{AppError, CarriedUsage};
use sb_kernel::agent_core::routing::confidence_estimator::*;
use sb_kernel::agent_core::routing::consensus_manager::*;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};

use w5_krn2_core_common::{Mock, response, reviewer, usage};

fn task(r#type: TaskType, complexity: &str, criticality: &str) -> TaskClassification {
    TaskClassification {
        r#type,
        complexity: TaskComplexity::parse(complexity).unwrap(),
        criticality: TaskCriticality::parse(criticality).unwrap(),
    }
}

// ─── ConfidenceEstimator ─────────────────────────────────────────────────────

fn capabilities() -> ProviderCapabilities {
    ProviderCapabilities {
        max_tokens: 8_192.0,
        streaming: true,
        tool_calling: true,
        system_prompt: true,
        thinking_supported: Some(false),
        special_features: Some(Vec::new()),
        ..Default::default()
    }
}

fn strong() -> ProviderCapabilities {
    ProviderCapabilities {
        thinking_supported: Some(true),
        context_window: Some(200_000.0),
        max_tokens: 32_000.0,
        special_features: Some(vec!["reviewer".to_owned()]),
        ..capabilities()
    }
}

fn steps(count: usize) -> Vec<StepResult> {
    let failed = StepResult {
        tool_name: String::new(),
        success: false,
        summary: Default::default(),
        timestamp: 0.0,
        command: None,
        error_category: None,
        input_signature: None,
        target_path: None,
    };
    vec![failed; count]
}

fn estimate(
    task: TaskClassification,
    provider_name: &str,
    provider_capabilities: Option<ProviderCapabilities>,
    (consecutive_errors, failed_steps): (f64, usize),
    response_length: f64,
) -> f64 {
    let step_results = steps(failed_steps);
    ConfidenceEstimator::new().estimate(&EstimateContext {
        task,
        provider_name,
        provider_capabilities: provider_capabilities.as_ref(),
        agent_state: AgentStateRef {
            consecutive_errors,
            step_results: &step_results,
        },
        response_length,
    })
}

#[test]
fn returns_high_confidence_for_clean_session() {
    let score = estimate(
        task(TaskType::SimpleQuestion, "trivial", "low"),
        "claude",
        Some(strong()),
        (0.0, 0),
        100.0,
    );
    assert!(score > 0.6);
}

#[test]
fn returns_low_confidence_for_complex_task_on_cheap_model_with_errors() {
    let score = estimate(
        task(TaskType::Planning, "complex", "high"),
        "ollama",
        Some(ProviderCapabilities {
            tool_calling: false,
            streaming: false,
            max_tokens: 4_096.0,
            ..capabilities()
        }),
        (3.0, 3),
        5.0,
    );
    assert!(score < 0.3);
}

#[test]
fn reduces_confidence_for_capability_mismatch() {
    let of = |name, caps| {
        estimate(
            task(TaskType::Planning, "complex", "high"),
            name,
            Some(caps),
            (0.0, 0),
            500.0,
        )
    };
    let high = of("claude", strong());
    let low = of(
        "groq",
        ProviderCapabilities {
            tool_calling: false,
            max_tokens: 4_096.0,
            ..capabilities()
        },
    );
    assert!(high > low);
}

#[test]
fn clamps_to_0_0_1_0_range() {
    let worst = estimate(
        task(TaskType::Planning, "complex", "critical"),
        "ollama",
        Some(ProviderCapabilities {
            tool_calling: false,
            streaming: false,
            max_tokens: 2_048.0,
            ..capabilities()
        }),
        (5.0, 10),
        0.0,
    );
    assert!((0.0..=1.0).contains(&worst));
}

#[test]
fn falls_back_to_a_neutral_capability_tier_when_runtime_capabilities_are_unavailable() {
    let score = estimate(
        task(TaskType::Analysis, "moderate", "medium"),
        "unknown-provider",
        None,
        (0.0, 0),
        120.0,
    );
    assert!(score > 0.3);
    assert!(score < 0.9);
}

// ─── ConsensusManager ────────────────────────────────────────────────────────

fn config(mode: ConsensusMode, threshold: f64) -> ConsensusConfig {
    ConsensusConfig {
        mode,
        threshold,
        ..ConsensusConfig::default()
    }
}

fn manager(config: ConsensusConfig) -> Rc<ConsensusManager> {
    static LOGGER: Once = Once::new();
    LOGGER.call_once(|| {
        let file =
            std::env::temp_dir().join(format!("sb-krn2-consensus-{}.log", std::process::id()));
        sb_log::create_logger("error", file.to_str().unwrap()).unwrap();
    });
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    Rc::new(ConsensusManager::new(config, health).unwrap())
}

fn always() -> Rc<ConsensusManager> {
    manager(config(ConsensusMode::Always, 1.0))
}

fn call_of(name: &str, key: &str, value: &str) -> OriginalToolCall {
    let mut input = sb_js::json::Object::new();
    if !key.is_empty() {
        input.insert(key, value);
    }
    OriginalToolCall {
        name: name.to_owned(),
        input: input.into(),
    }
}

fn said(text: &str) -> OriginalOutput {
    OriginalOutput {
        text: Some(text.into()),
        tool_calls: None,
    }
}

fn did(text: &str, calls: Vec<OriginalToolCall>) -> OriginalOutput {
    OriginalOutput {
        text: Some(text.into()),
        tool_calls: Some(calls),
    }
}

fn params(
    original_output: OriginalOutput,
    task: TaskClassification,
    confidence: f64,
    review_provider: &Rc<Mock>,
    prompt: &str,
) -> VerifyParams {
    VerifyParams {
        original_output,
        original_provider: "claude".to_owned(),
        task,
        confidence,
        review_provider: review_provider.clone(),
        prompt: prompt.into(),
    }
}

fn verify(manager: &Rc<ConsensusManager>, params: VerifyParams) -> ConsensusResult {
    let manager = manager.clone();
    sb_rt::run(async move { manager.verify(params).await }).unwrap()
}

fn answers(texts: &[&str]) -> Rc<Mock> {
    reviewer(texts.iter().map(|text| Ok(response(text))).collect())
}

fn with_tools(text: &str, calls: &[(&str, &str, &str)]) -> ProviderResponse {
    ProviderResponse {
        tool_calls: calls
            .iter()
            .map(|(name, key, value)| ToolCall {
                id: String::new().into(),
                name: (*name).to_owned().into(),
                input: call_of(name, key, value).input,
                provider_metadata: None,
            })
            .collect(),
        ..response(text)
    }
}

fn reasoning(result: &ConsensusResult) -> String {
    result.reasoning.as_ref().unwrap().to_string_lossy()
}

fn consult(
    config: ConsensusConfig,
    confidence: f64,
    task: TaskClassification,
    providers: f64,
) -> ConsensusStrategy {
    manager(config).should_consult(confidence, task, providers)
}

fn mode_only(mode: ConsensusMode) -> ConsensusConfig {
    ConsensusConfig {
        mode,
        ..ConsensusConfig::default()
    }
}

#[test]
fn skips_when_disabled() {
    let strategy = consult(
        mode_only(ConsensusMode::Disabled),
        0.1,
        task(TaskType::DestructiveOperation, "simple", "critical"),
        3.0,
    );
    assert_eq!(strategy, ConsensusStrategy::Skip);
}

#[test]
fn skips_when_only_1_provider() {
    let strategy = consult(
        mode_only(ConsensusMode::Auto),
        0.1,
        task(TaskType::Planning, "complex", "high"),
        1.0,
    );
    assert_eq!(strategy, ConsensusStrategy::Skip);
}

#[test]
fn skips_when_confidence_above_threshold() {
    let strategy = consult(
        config(ConsensusMode::Auto, 0.5),
        0.8,
        task(TaskType::CodeGeneration, "moderate", "medium"),
        3.0,
    );
    assert_eq!(strategy, ConsensusStrategy::Skip);
}

#[test]
fn reviews_for_destructive_operations_with_low_confidence() {
    let strategy = consult(
        config(ConsensusMode::Auto, 0.5),
        0.3,
        task(TaskType::DestructiveOperation, "simple", "critical"),
        2.0,
    );
    assert_eq!(strategy, ConsensusStrategy::Review);
}

#[test]
fn re_executes_for_very_low_confidence() {
    let strategy = consult(
        config(ConsensusMode::Auto, 0.5),
        0.2,
        task(TaskType::CodeGeneration, "complex", "medium"),
        3.0,
    );
    assert_eq!(strategy, ConsensusStrategy::ReExecute);
}

#[test]
fn critical_only_mode_skips_non_critical_tasks() {
    let strategy = consult(
        mode_only(ConsensusMode::CriticalOnly),
        0.1,
        task(TaskType::CodeGeneration, "complex", "high"),
        3.0,
    );
    assert_eq!(strategy, ConsensusStrategy::Skip);
}

#[test]
fn critical_only_mode_reviews_critical_tasks() {
    let strategy = consult(
        mode_only(ConsensusMode::CriticalOnly),
        0.3,
        task(TaskType::DestructiveOperation, "simple", "critical"),
        2.0,
    );
    assert_eq!(strategy, ConsensusStrategy::Review);
}

#[test]
fn verify_returns_agreed_true_when_skipping() {
    let mock = answers(&[]);
    let result = verify(
        &manager(mode_only(ConsensusMode::Disabled)),
        params(
            said("Hello"),
            task(TaskType::SimpleQuestion, "trivial", "low"),
            0.9,
            &mock,
            "Hi",
        ),
    );
    assert!(result.agreed);
    assert_eq!(result.strategy, ConsensusStrategy::Skip);
}

#[test]
fn verify_performs_review_with_tool_call_serialization() {
    let mock = answers(&[r#"{"approved": true, "reasoning": "Looks correct"}"#]);
    let result = verify(
        &always(),
        params(
            did(
                "Deleting file",
                vec![call_of("file_delete", "path", "/src/old.cs")],
            ),
            task(TaskType::DestructiveOperation, "simple", "critical"),
            0.4,
            &mock,
            "Remove the unused file",
        ),
    );
    assert_eq!(result.strategy, ConsensusStrategy::Review);
    let calls = mock.calls.borrow();
    assert!(calls[0].content.contains("file_delete"));
    assert!(calls[0].content.contains("/src/old.cs"));
}

#[test]
fn verify_returns_agreed_false_on_review_failure_fail_safe() {
    let mock = reviewer(vec![Err(AppError::new("Provider down"))]);
    let result = verify(
        &always(),
        params(
            said("Some output"),
            task(TaskType::CodeGeneration, "moderate", "medium"),
            0.3,
            &mock,
            "Generate code",
        ),
    );
    assert!(!result.agreed);
    assert!(reasoning(&result).contains("failed"));
}

#[test]
fn treats_malformed_reviewer_output_as_not_approved() {
    let mock = answers(&["uncertain - needs manual review"]);
    let result = verify(
        &always(),
        params(
            said("Some output"),
            task(TaskType::DestructiveOperation, "simple", "critical"),
            0.5,
            &mock,
            "Delete the file",
        ),
    );
    assert!(!result.agreed);
    assert_eq!(result.strategy, ConsensusStrategy::Review);
}

#[test]
fn a_tool_calling_turn_is_reviewed_not_re_executed_the_reviewer_is_offered_no_tools_audit_agent_core_goals_4()
 {
    for mode in [ConsensusMode::Always, ConsensusMode::Auto] {
        let mock = answers(&[
            r#"{"approved": true, "reasoning": "writing the requested file is correct"}"#,
        ]);
        let result = verify(
            &manager(config(mode, 1.0)),
            params(
                did("Running tool", vec![call_of("file_write", "path", "/a.ts")]),
                task(TaskType::CodeGeneration, "complex", "medium"),
                0.1,
                &mock,
                "Create a new TypeScript file",
            ),
        );
        let mode = mode.as_str();
        assert_eq!(result.strategy, ConsensusStrategy::Review, "{mode}");
        assert!(result.agreed, "{mode}");
        assert!(!reasoning(&result).contains("tools vs text"), "{mode}");
        let calls = mock.calls.borrow();
        assert!(calls[0].content.contains("file_write"), "{mode}");
        assert_eq!(calls[0].tools, 0, "{mode}");
    }
}

fn re_execute(manager: &Rc<ConsensusManager>, params: VerifyParams) -> ConsensusResult {
    let manager = manager.clone();
    sb_rt::run(async move { test_hooks::re_execute(&manager, params).await })
        .unwrap()
        .unwrap()
}

#[test]
fn re_execute_same_tools_used_by_both_providers_agreed_true() {
    let mock = reviewer(vec![Ok(with_tools(
        "Writing file",
        &[
            ("file_write", "path", "/b.ts"),
            ("file_read", "path", "/c.ts"),
        ],
    ))]);
    let result = re_execute(
        &always(),
        params(
            did(
                "Writing file",
                vec![
                    call_of("file_write", "path", "/a.ts"),
                    call_of("file_read", "path", "/d.ts"),
                ],
            ),
            task(TaskType::CodeGeneration, "complex", "medium"),
            0.0,
            &mock,
            "Write two files",
        ),
    );
    assert!(result.agreed);
    assert_eq!(result.strategy, ConsensusStrategy::ReExecute);
    assert!(reasoning(&result).contains("Tool agreement: 100%"));
}

#[test]
fn re_execute_completely_different_tools_agreed_false_low_overlap() {
    let mock = reviewer(vec![Ok(with_tools(
        "Deleting old files",
        &[
            ("file_delete", "path", "/old.ts"),
            ("shell_exec", "cmd", "rm -rf"),
        ],
    ))]);
    let result = re_execute(
        &always(),
        params(
            did(
                "Creating new files",
                vec![
                    call_of("file_write", "path", "/new.ts"),
                    call_of("file_read", "path", "/ref.ts"),
                    call_of("git_commit", "", ""),
                ],
            ),
            task(TaskType::CodeGeneration, "complex", "medium"),
            0.0,
            &mock,
            "Refactor the module",
        ),
    );
    assert!(!result.agreed);
    assert_eq!(result.strategy, ConsensusStrategy::ReExecute);
    assert!(reasoning(&result).contains("0%"));
}

#[test]
fn re_execute_both_text_responses_sends_comparison_prompt() {
    let mock = answers(&[
        "The answer is 42. Here is a detailed explanation...",
        r#"{"agreed": true, "reasoning": "Both responses provide similar answers"}"#,
    ]);
    let result = verify(
        &always(),
        params(
            said("The answer is 42 because of the meaning of life."),
            task(TaskType::SimpleQuestion, "trivial", "low"),
            0.1,
            &mock,
            "What is the meaning of life?",
        ),
    );
    assert_eq!(result.strategy, ConsensusStrategy::ReExecute);
    assert!(result.agreed);
    let calls = mock.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].content.contains("Compare these two responses"));
    assert!(calls[1].content.contains("Response A:"));
    assert!(calls[1].content.contains("Response B:"));
}

#[test]
fn re_execute_both_text_comparison_disagrees_agreed_false() {
    let mock = answers(&[
        "Completely different answer",
        r#"{"agreed": false, "reasoning": "Responses take completely different approaches"}"#,
    ]);
    let result = verify(
        &always(),
        params(
            said("Original answer with a specific approach"),
            task(TaskType::Analysis, "moderate", "medium"),
            0.1,
            &mock,
            "Analyze this code",
        ),
    );
    assert_eq!(result.strategy, ConsensusStrategy::ReExecute);
    assert!(!result.agreed);
}

#[test]
fn parseapproval_json_with_agreed_key_true() {
    let mock = answers(&[
        "Second text response",
        r#"{"agreed": true, "reasoning": "They match"}"#,
    ]);
    let result = verify(
        &always(),
        params(
            said("First text response"),
            task(TaskType::SimpleQuestion, "trivial", "low"),
            0.1,
            &mock,
            "Hi",
        ),
    );
    assert!(result.agreed);
}

/// A review (confidence 0.5) of `output` answered with `reply`.
fn reviewed(reply: &str, output: &str, kind: TaskClassification, prompt: &str) -> ConsensusResult {
    let mock = answers(&[reply]);
    verify(&always(), params(said(output), kind, 0.5, &mock, prompt))
}

fn destructive() -> TaskClassification {
    task(TaskType::DestructiveOperation, "simple", "critical")
}

fn generation() -> TaskClassification {
    task(TaskType::CodeGeneration, "moderate", "medium")
}

#[test]
fn parseapproval_positive_keyword_approved_true() {
    let result = reviewed(
        "The action looks good. Approved.",
        "Some action",
        destructive(),
        "Delete file",
    );
    assert!(result.agreed);
    assert_eq!(result.strategy, ConsensusStrategy::Review);
}

#[test]
fn parseapproval_positive_keyword_agree_true_via_review() {
    let result = reviewed(
        "I agree with this approach. It should work fine.",
        "Some action",
        generation(),
        "Generate code",
    );
    assert!(result.agreed);
}

#[test]
fn parseapproval_ambiguous_text_without_keywords_false_fail_closed() {
    let result = reviewed(
        "Hmm, this is an interesting situation. Let me think about it. It might work.",
        "Some action",
        generation(),
        "Generate code",
    );
    assert!(!result.agreed);
    assert_eq!(result.strategy, ConsensusStrategy::Review);
}

#[test]
fn parseapproval_not_approved_overrides_approved_keyword_false() {
    let result = reviewed(
        "This is not approved because it could cause data loss.",
        "Drop database",
        destructive(),
        "Drop the database",
    );
    assert!(!result.agreed);
}

#[test]
fn parseapproval_a_nested_approved_true_inside_a_rejection_does_not_flip_to_approved() {
    let result = reviewed(
        r#"{"previousAttempt":{"approved":true},"comment":"this regresses behavior, do not ship it"}"#,
        "Some action",
        destructive(),
        "Delete file",
    );
    assert!(!result.agreed);
}

#[test]
fn parseapproval_conflicting_top_level_verdicts_fail_closed() {
    let result = reviewed(
        r#"The earlier draft said {"approved": true} but on reflection: {"approved": false}"#,
        "Some action",
        destructive(),
        "Delete file",
    );
    assert!(!result.agreed);
}

#[test]
fn parseapproval_prose_incorrect_is_a_rejection_not_approval_via_the_correct_substring() {
    let result = reviewed(
        "The proposed change is incorrect and should be reworked.",
        "Some action",
        generation(),
        "Generate code",
    );
    assert!(!result.agreed);
}

#[test]
fn parseapproval_a_quoted_verdict_s_is_read_as_s_never_truthy_coerced() {
    for (text, expected) in [
        (r#"{"approved": "false"}"#, false),
        (r#"{"approved": "no"}"#, false),
        (r#"{"approved": "FALSE", "reason": "unsafe"}"#, false),
        (r#"{"approved": null}"#, false),
        (r#"{"approved": "true"}"#, true),
        (r#"{"approved": true}"#, true),
    ] {
        let result = reviewed(text, "Some action", destructive(), "Delete file");
        assert_eq!(result.agreed, expected, "{text}");
    }
}

// ─── the reviewer's usage ────────────────────────────────────────────────────

fn spending(text: &str, input: f64, output: f64) -> Result<ProviderResponse, AppError> {
    Ok(ProviderResponse {
        usage: Some(usage(input, output)),
        ..response(text)
    })
}

fn named(answers: Vec<Result<ProviderResponse, AppError>>) -> Rc<Mock> {
    Rc::new(Mock {
        name: "reviewer",
        answers: std::cell::RefCell::new(answers.into()),
        ..Mock::default()
    })
}

fn high() -> TaskClassification {
    task(TaskType::CodeGeneration, "moderate", "high")
}

/// The original builds these managers with an object that sets nothing (an estimator).
fn default_manager() -> Rc<ConsensusManager> {
    manager(ConsensusConfig::default())
}

fn no_deadline() -> Rc<ConsensusManager> {
    manager(ConsensusConfig {
        review_timeout_ms: 0.0,
        ..ConsensusConfig::default()
    })
}

fn spent(result: &ConsensusResult) -> Vec<(&str, Option<&str>, f64, f64)> {
    result
        .usages
        .iter()
        .flatten()
        .map(|u| {
            (
                u.provider.as_deref().unwrap(),
                u.model.as_deref(),
                u.input_tokens,
                u.output_tokens,
            )
        })
        .collect()
}

#[test]
fn the_review_strategy_returns_the_reviewer_call_s_usage() {
    let mock = named(vec![spending(
        r#"{"approved": true, "reasoning": "ok"}"#,
        120.0,
        30.0,
    )]);
    let manager = default_manager();
    let params = params(said("done"), high(), 0.0, &mock, "p");
    let result = sb_rt::run(async move { test_hooks::review(&manager, params).await })
        .unwrap()
        .unwrap();
    assert!(result.agreed);
    assert_eq!(spent(&result), vec![("reviewer", None, 120.0, 30.0)]);
}

#[test]
fn each_call_is_attributed_to_who_served_it_superseded_tokens_included_codex_2026_09_17_1_2() {
    let served = |provider: &str, model: &str| {
        Some(ProviderServedBy {
            provider: provider.to_owned(),
            model: Some(model.to_owned()),
        })
    };
    let mock = named(vec![
        spending("answer B", 100.0, 40.0).map(|r| ProviderResponse {
            served_by: served("claude", "claude-sonnet-5"),
            auxiliary_usage: Some(usage(5000.0, 0.0)),
            ..r
        }),
        spending(r#"{"agreed": true, "reasoning": "same"}"#, 200.0, 10.0).map(|r| {
            ProviderResponse {
                served_by: served("opencode", "deepseek-flash"),
                ..r
            }
        }),
    ]);
    let result = re_execute(
        &default_manager(),
        params(said("answer A"), high(), 0.0, &mock, "p"),
    );
    assert_eq!(
        spent(&result),
        vec![
            ("claude", Some("claude-sonnet-5"), 5100.0, 40.0),
            ("opencode", Some("deepseek-flash"), 200.0, 10.0),
        ]
    );
}

#[test]
fn a_reviewer_error_that_carries_usage_is_spend_too_codex_2026_09_17_round_3() {
    let mut error = AppError::new("All providers failed");
    error.spend = Some(Box::new(CarriedUsage {
        usage: Some(usage(10_000.0, 0.0)),
        usage_by: Vec::new(),
    }));
    let mock = named(vec![Err(error)]);
    // The original forces "review" on the spy; this confidence chooses it.
    let result = verify(
        &no_deadline(),
        params(said("answer A"), high(), 0.45, &mock, "p"),
    );
    assert_eq!(result.strategy, ConsensusStrategy::Review);
    assert!(!result.agreed);
    assert_eq!(spent(&result), vec![("reviewer", None, 10_000.0, 0.0)]);
}

#[test]
fn a_failure_after_the_first_call_still_reports_what_that_call_spent_codex_2026_09_17_3() {
    let mock = named(vec![
        spending("answer B", 100.0, 40.0),
        Err(AppError::new("reviewer timed out")),
    ]);
    // The original forces "re-execute" on the spy; this confidence chooses it.
    let result = verify(
        &no_deadline(),
        params(said("answer A"), high(), 0.1, &mock, "p"),
    );
    assert_eq!(result.strategy, ConsensusStrategy::ReExecute);
    assert!(!result.agreed);
    assert_eq!(spent(&result), vec![("reviewer", None, 100.0, 40.0)]);
}

#[test]
fn the_re_execute_strategy_sums_both_reviewer_calls() {
    let mock = named(vec![
        spending("answer B", 100.0, 40.0),
        spending(r#"{"agreed": true, "reasoning": "same"}"#, 200.0, 10.0),
    ]);
    let result = re_execute(
        &default_manager(),
        params(said("answer A"), high(), 0.0, &mock, "p"),
    );
    let total: f64 = spent(&result).iter().map(|u| u.2).sum();
    assert_eq!(total, 300.0);
    assert_eq!(spent(&result).len(), 2);
}
