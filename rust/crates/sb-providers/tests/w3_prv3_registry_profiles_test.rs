//! `provider-behavioral-profiles.test.ts` and `dynamic-behavioral-profiles.test.ts`.
//! Where a case of the first ranked providers with a left-out function, the ranking is
//! computed here from the live baselines and weights.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTraceSource, PhaseOutcome, PhaseOutcomeStatus,
    PhaseOutcomeTelemetry, TaskClassification, TaskComplexity, TaskCriticality, TaskType,
    VerifierDecision,
};
use sb_js::JsString;
use sb_providers::agents::providers::dynamic_behavioral_profiles::*;
use sb_providers::agents::providers::provider_behavioral_profiles::*;
use sb_providers::agents::providers::provider_registry::PROVIDER_PRESETS;
use sb_rt::{Task, run};

use BehavioralDimension as D;

fn profile_of(id: &str) -> Option<BehavioralProfile> {
    static_baseline_profiles()
        .into_iter()
        .find(|p| p.provider_id == *id)
}

/// The composite of every baseline for a workload, best first; a tie keeps the table's order.
fn ranked(workload: WorkloadType) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = static_baseline_profiles()
        .iter()
        .map(|p| {
            let score = workload_dimension_weights(workload)
                .iter()
                .map(|&(dim, w)| p.score(dim) * w)
                .sum();
            (p.provider_id.to_string_lossy(), score)
        })
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

fn best(dimension: BehavioralDimension) -> String {
    let mut best: Option<BehavioralProfile> = None;
    for p in static_baseline_profiles() {
        if best
            .as_ref()
            .is_none_or(|b| p.score(dimension) > b.score(dimension))
        {
            best = Some(p);
        }
    }
    best.unwrap().provider_id.to_string_lossy()
}

#[test]
fn has_a_behavioral_profile_for_every_registry_provider_preset() {
    for preset in PROVIDER_PRESETS {
        assert!(
            profile_of(preset.name).is_some(),
            "missing behavioral profile for registry provider \"{}\"",
            preset.name
        );
    }
}

#[test]
fn has_profiles_for_the_special_cased_claude_and_ollama_providers() {
    assert!(profile_of("claude").is_some());
    assert!(profile_of("ollama").is_some());
}

#[test]
fn should_have_scores_for_all_12_dimensions_per_provider() {
    assert_eq!(ALL_DIMENSIONS.len(), 12);
    for p in static_baseline_profiles() {
        assert_eq!(p.scores().count(), 12);
        for (dim, score) in p.scores() {
            assert!((0.0..=1.0).contains(&score), "{dim:?}");
            assert_eq!(p.score(dim), score);
        }
    }
}

#[test]
fn should_have_non_empty_best_workloads_for_each_provider() {
    for p in static_baseline_profiles() {
        assert!(!p.best_workloads.is_empty());
    }
}

#[test]
fn should_have_a_valid_updated_at_timestamp_for_each_provider() {
    for p in static_baseline_profiles() {
        assert!(p.updated_at > 0.0);
    }
}

#[test]
fn profiles_should_be_frozen_immutable() {
    // A reader holds a copy: nothing it does reaches the table.
    let mut claude = get_baseline_profile("claude").unwrap();
    let before = claude.clone();
    claude.best_workloads.clear();
    claude.updated_at = 0.0;
    assert_eq!(get_baseline_profile("claude").unwrap(), before);
}

#[test]
fn should_return_the_profile_for_a_valid_provider() {
    let profile = get_baseline_profile("claude").unwrap();
    assert_eq!(profile.provider_id, JsString::from("claude"));
}

#[test]
fn should_return_undefined_for_an_unknown_provider() {
    assert!(get_baseline_profile("nonexistent-provider").is_none());
}

#[test]
fn should_be_case_insensitive() {
    let upper = get_baseline_profile("CLAUDE").unwrap();
    let lower = get_baseline_profile("claude").unwrap();
    let mixed = get_baseline_profile("Claude").unwrap();
    assert_eq!(upper, lower);
    assert_eq!(upper, mixed);
}

#[test]
fn should_trim_whitespace_from_provider_id() {
    let profile = get_baseline_profile("  openai  ").unwrap();
    assert_eq!(profile.provider_id, JsString::from("openai"));
}

#[test]
fn should_return_claude_for_deep_planning_highest_score_0_95() {
    assert_eq!(best(D::DeepPlanning), "claude");
}

#[test]
fn should_return_groq_for_fast_execution_highest_score_0_95() {
    assert_eq!(best(D::FastExecution), "groq");
}

#[test]
fn should_return_kimi_for_agent_swarm_highest_score_0_95() {
    assert_eq!(best(D::AgentSwarm), "kimi");
}

#[test]
fn should_return_qwen_for_multilingual_strength_highest_score_0_95() {
    assert_eq!(best(D::MultilingualStrength), "qwen");
}

#[test]
fn should_have_weights_for_all_6_workload_types() {
    assert_eq!(WORKLOAD_TYPES.len(), 6);
    for workload in WORKLOAD_TYPES {
        assert!(!workload_dimension_weights(workload).is_empty());
    }
}

#[test]
fn should_have_weights_that_sum_to_1_0_for_each_workload() {
    for workload in WORKLOAD_TYPES {
        let sum: f64 = workload_dimension_weights(workload)
            .iter()
            .map(|w| w.1)
            .sum();
        assert!((sum - 1.0).abs() < 5e-6, "{workload:?}");
    }
}

#[test]
fn should_only_reference_valid_behavioral_dimension_values() {
    for workload in WORKLOAD_TYPES {
        for &(dim, _) in workload_dimension_weights(workload) {
            assert!(ALL_DIMENSIONS.contains(&dim));
        }
    }
}

#[test]
fn should_rank_claude_first_for_planning() {
    assert_eq!(ranked(WorkloadType::Planning)[0].0, "claude");
}

#[test]
fn should_have_composite_scores_between_0_and_1() {
    for workload in WORKLOAD_TYPES {
        for (_, score) in ranked(workload) {
            assert!((0.0..=1.0).contains(&score));
        }
    }
}

#[test]
fn should_differentiate_rankings_across_different_workloads() {
    assert_ne!(
        ranked(WorkloadType::Planning)[0].0,
        ranked(WorkloadType::Coordination)[0].0
    );
}

#[test]
fn should_have_exactly_12_dimensions() {
    assert_eq!(ALL_DIMENSIONS.len(), 12);
}

#[test]
fn should_include_all_expected_dimensions() {
    assert_eq!(
        ALL_DIMENSIONS.map(BehavioralDimension::as_str),
        [
            "agentSwarm",
            "deepPlanning",
            "fastExecution",
            "complexReasoning",
            "intentUnderstanding",
            "codeRefactoring",
            "contextManagement",
            "toolCallReliability",
            "structuredOutput",
            "costEfficiency",
            "multilingualStrength",
            "errorRecovery",
        ]
    );
}

// ─── the learned layer ───────────────────────────────────────────────────────

fn task(
    r#type: TaskType,
    complexity: TaskComplexity,
    criticality: TaskCriticality,
) -> TaskClassification {
    TaskClassification {
        r#type,
        complexity,
        criticality,
    }
}

fn outcome(change: impl FnOnce(&mut PhaseOutcome)) -> PhaseOutcome {
    let mut outcome = PhaseOutcome {
        provider: "claude".to_owned(),
        model: Some("claude-opus-4-8".to_owned()),
        model_unconfirmed: None,
        role: ExecutionRole::Executor,
        phase: ExecutionPhase::Executing,
        source: ExecutionTraceSource::SupervisorStrategy,
        status: PhaseOutcomeStatus::Approved,
        reason: JsString::from("ok"),
        task: task(
            TaskType::CodeGeneration,
            TaskComplexity::Moderate,
            TaskCriticality::Medium,
        ),
        timestamp: 1000.0,
        identity_key: None,
        chat_id: None,
        task_run_id: None,
        telemetry: None,
        awaits_owner: None,
    };
    change(&mut outcome);
    outcome
}

fn at(n: u32, status: PhaseOutcomeStatus) -> PhaseOutcome {
    outcome(|o| {
        o.status = status;
        o.timestamp = 1000.0 + f64::from(n);
    })
}

fn served(n: u32, provider: &str, model: &str, status: PhaseOutcomeStatus) -> PhaseOutcome {
    outcome(|o| {
        o.provider = provider.to_owned();
        o.model = Some(model.to_owned());
        o.status = status;
        o.timestamp = 1000.0 + f64::from(n);
    })
}

fn observed(
    outcome: &PhaseOutcome,
    dimension: BehavioralDimension,
) -> Option<DimensionObservation> {
    outcome_to_dimension_observations(outcome)
        .into_iter()
        .find(|o| o.dimension == dimension)
}

fn store() -> DynamicBehavioralProfileStore {
    DynamicBehavioralProfileStore::new(None)
}

fn baseline(dimension: BehavioralDimension) -> f64 {
    get_baseline_profile("claude").unwrap().score(dimension)
}

fn model_score(store: &DynamicBehavioralProfileStore, dimension: BehavioralDimension) -> f64 {
    store
        .get_blended_profile("claude", Some("claude-opus-4-8"))
        .unwrap()
        .score(dimension)
}

#[test]
fn always_emits_a_tool_call_reliability_signal() {
    assert!(observed(&outcome(|_| {}), D::ToolCallReliability).is_some());
}

#[test]
fn emits_error_recovery_only_under_retry_rollback_pressure() {
    let calm = outcome(|o| o.telemetry = Some(PhaseOutcomeTelemetry::default()));
    assert!(observed(&calm, D::ErrorRecovery).is_none());
    let pressed = outcome(|o| {
        o.telemetry = Some(PhaseOutcomeTelemetry {
            retry_count: Some(2.0),
            ..PhaseOutcomeTelemetry::default()
        });
    });
    assert!(observed(&pressed, D::ErrorRecovery).is_some());
}

#[test]
fn emits_deep_planning_only_for_the_planning_phase() {
    assert!(observed(&outcome(|_| {}), D::DeepPlanning).is_none());
    let planning = outcome(|o| o.phase = ExecutionPhase::Planning);
    assert!(observed(&planning, D::DeepPlanning).is_some());
}

#[test]
fn emits_code_refactoring_only_for_code_refactoring_tasks() {
    let chat = outcome(|o| {
        o.task = task(
            TaskType::Conversational,
            TaskComplexity::Simple,
            TaskCriticality::Low,
        );
    });
    assert!(observed(&chat, D::CodeRefactoring).is_none());
    let refactor = outcome(|o| {
        o.task = task(
            TaskType::Refactoring,
            TaskComplexity::Moderate,
            TaskCriticality::Medium,
        );
    });
    assert!(observed(&refactor, D::CodeRefactoring).is_some());
}

#[test]
fn a_replan_verdict_drives_intent_understanding_low_in_planning() {
    let replanned = outcome(|o| {
        o.phase = ExecutionPhase::Planning;
        o.status = PhaseOutcomeStatus::Replanned;
        o.telemetry = Some(PhaseOutcomeTelemetry {
            verifier_decision: Some(VerifierDecision::Replan),
            ..PhaseOutcomeTelemetry::default()
        });
    });
    assert!(observed(&replanned, D::IntentUnderstanding).unwrap().value < 0.4);
}

#[test]
fn with_no_evidence_the_blended_profile_equals_the_static_baseline() {
    let blended = store().get_blended_profile("claude", None).unwrap();
    let got = blended.score(D::ToolCallReliability);
    assert!((got - baseline(D::ToolCallReliability)).abs() < 5e-7);
}

#[test]
fn repeated_approved_outcomes_pull_an_observed_dimension_above_its_baseline() {
    let store = store();
    for i in 0..30 {
        store.ingest(&at(i, PhaseOutcomeStatus::Approved));
    }
    assert!(model_score(&store, D::ToolCallReliability) > baseline(D::ToolCallReliability));
}

#[test]
fn repeated_failures_pull_an_observed_dimension_below_its_baseline() {
    let store = store();
    for i in 0..30 {
        store.ingest(&at(i, PhaseOutcomeStatus::Failed));
    }
    assert!(model_score(&store, D::ToolCallReliability) < baseline(D::ToolCallReliability));
}

#[test]
fn never_touches_a_dimension_the_telemetry_cannot_inform_stays_at_prior() {
    let store = store();
    for i in 0..30 {
        store.ingest(&at(i, PhaseOutcomeStatus::Failed));
    }
    let blended = store.get_blended_profile("claude", None).unwrap();
    assert_eq!(
        blended.score(D::MultilingualStrength),
        baseline(D::MultilingualStrength)
    );
}

#[test]
fn an_unknown_provider_with_no_baseline_yields_no_profile() {
    assert!(
        store()
            .get_blended_profile("does-not-exist", None)
            .is_none()
    );
}

#[test]
fn ranks_models_for_a_workload_best_first() {
    let store = store();
    for i in 0..20 {
        store.ingest(&served(
            i,
            "claude",
            "claude-opus-4-8",
            PhaseOutcomeStatus::Approved,
        ));
        store.ingest(&served(i, "groq", "groq-fast", PhaseOutcomeStatus::Failed));
    }
    let ranked = store.rank_models_for_workload(WorkloadType::Implementation, None);
    assert!(!ranked.is_empty());
    for pair in ranked.windows(2) {
        assert!(pair[0].score >= pair[1].score);
    }
}

fn live(models: &[&str]) -> HashMap<String, HashSet<String>> {
    let set = models.iter().map(|m| (*m).to_owned()).collect();
    HashMap::from([("claude".to_owned(), set)])
}

fn ranked_models(
    store: &DynamicBehavioralProfileStore,
    live: &HashMap<String, HashSet<String>>,
) -> Vec<String> {
    store
        .rank_models_for_workload(WorkloadType::Implementation, Some(live))
        .into_iter()
        .filter_map(|r| r.model)
        .collect()
}

#[test]
fn prunes_de_supported_models_via_the_live_models_map() {
    let store = store();
    for i in 0..10 {
        store.ingest(&served(
            i,
            "claude",
            "claude-opus-4-8",
            PhaseOutcomeStatus::Approved,
        ));
        store.ingest(&served(
            i,
            "claude",
            "claude-retired-model",
            PhaseOutcomeStatus::Approved,
        ));
    }
    let models = ranked_models(&store, &live(&["claude-opus-4-8"]));
    assert!(models.contains(&"claude-opus-4-8".to_owned()));
    assert!(!models.contains(&"claude-retired-model".to_owned()));
}

#[test]
fn does_not_prune_when_a_provider_s_live_set_is_empty_discovery_failure_de_supported() {
    let store = store();
    for i in 0..10 {
        store.ingest(&served(
            i,
            "claude",
            "claude-opus-4-8",
            PhaseOutcomeStatus::Approved,
        ));
    }
    let models = ranked_models(&store, &live(&[]));
    assert!(models.contains(&"claude-opus-4-8".to_owned()));
}

#[test]
fn drift_is_positive_when_a_model_beats_its_baseline() {
    let store = store();
    for i in 0..30 {
        store.ingest(&served(
            i,
            "groq",
            "groq-fast",
            PhaseOutcomeStatus::Approved,
        ));
    }
    let ranked = store.rank_models_for_workload(WorkloadType::Implementation, None);
    let groq = ranked
        .iter()
        .find(|r| r.model.as_deref() == Some("groq-fast"))
        .unwrap();
    assert!(groq.drift > 0.0);
}

#[test]
fn confidence_rises_with_more_observations() {
    let store = store();
    let confidence = |store: &DynamicBehavioralProfileStore| {
        store
            .get_snapshot("claude", Some("claude-opus-4-8"))
            .unwrap()
            .confidence
            .iter()
            .find(|(d, _)| *d == D::ToolCallReliability)
            .map_or(0.0, |c| c.1)
    };
    store.ingest(&outcome(|_| {}));
    let low = confidence(&store);
    for i in 0..20 {
        store.ingest(&outcome(|o| o.timestamp = 1001.0 + f64::from(i)));
    }
    assert!(confidence(&store) > low);
}

#[test]
fn get_all_snapshots_covers_both_provider_and_model_level_keys() {
    let store = store();
    store.ingest(&outcome(|_| {}));
    let keys: Vec<String> = store
        .get_all_snapshots()
        .into_iter()
        .map(|s| s.key)
        .collect();
    assert!(keys.contains(&"claude".to_owned()));
    assert!(keys.contains(&"claude::claude-opus-4-8".to_owned()));
}

#[test]
fn ignores_malformed_outcomes_without_a_provider() {
    let store = store();
    store.ingest(&outcome(|o| o.provider = String::new()));
    assert!(store.get_all_snapshots().is_empty());
}

/// Rows kept in memory; `save` replaces them.
#[derive(Default)]
struct Memory(RefCell<Vec<ProfileAccumulatorRow>>);

impl ProfilePersist for Memory {
    fn load(&self) -> Task<Result<Vec<ProfileAccumulatorRow>, AppError>> {
        let task = Task::pending();
        task.settle(Ok(self.0.borrow().clone()));
        task
    }
    fn save(&self, rows: Vec<ProfileAccumulatorRow>) -> Task<Result<(), AppError>> {
        *self.0.borrow_mut() = rows;
        let task = Task::pending();
        task.settle(Ok(()));
        task
    }
}

fn persisted(memory: &Rc<Memory>) -> DynamicBehavioralProfileStore {
    DynamicBehavioralProfileStore::new(Some(memory.clone()))
}

#[test]
fn round_trips_accumulators_through_the_persistence_boundary() {
    run(async {
        let memory = Rc::new(Memory::default());
        let store = persisted(&memory);
        for i in 0..15 {
            store.ingest(&at(i, PhaseOutcomeStatus::Approved));
        }
        store.flush().await;
        assert!(!memory.0.borrow().is_empty());

        let restored = persisted(&memory);
        restored.initialize().await;
        let a = model_score(&store, D::ToolCallReliability);
        let b = model_score(&restored, D::ToolCallReliability);
        assert!((a - b).abs() < 5e-7);
    })
    .unwrap();
}

#[test]
fn prior_weight_is_the_documented_constant() {
    assert_eq!(PROFILE_PRIOR_WEIGHT, 4.0);
}

#[test]
fn restores_observation_count_after_a_restart_alongside_the_scores_it_explains() {
    run(async {
        let memory = Rc::new(Memory::default());
        let store = persisted(&memory);
        for i in 0..40 {
            store.ingest(&at(i, PhaseOutcomeStatus::Approved));
        }
        store.flush().await;
        let before = store
            .get_snapshot("claude", Some("claude-opus-4-8"))
            .unwrap();
        assert_eq!(before.observation_count, 40.0);

        let restored = persisted(&memory);
        restored.initialize().await;
        let after = restored
            .get_snapshot("claude", Some("claude-opus-4-8"))
            .unwrap();
        assert_eq!(after.updated_at, before.updated_at);
        assert_eq!(after.observation_count, 40.0);
        let ranked = restored.rank_models_for_workload(WorkloadType::Implementation, None);
        let model = ranked
            .iter()
            .find(|r| r.model.as_deref() == Some("claude-opus-4-8"))
            .unwrap();
        assert_eq!(model.observation_count, 40.0);
    })
    .unwrap();
}

fn row(key: &str, ema: f64, samples: f64) -> ProfileAccumulatorRow {
    ProfileAccumulatorRow {
        key: key.to_owned(),
        dimension: D::ToolCallReliability.as_str().to_owned(),
        ema,
        samples,
        updated_at: 1.0,
        observations: None,
    }
}

#[test]
fn rows_written_before_the_count_existed_still_load_count_reads_as_0_not_nan() {
    run(async {
        let memory = Rc::new(Memory::default());
        memory
            .0
            .borrow_mut()
            .push(row("claude::claude-opus-4-8", 0.9, 5.0));
        let store = persisted(&memory);
        store.initialize().await;
        let snapshot = store
            .get_snapshot("claude", Some("claude-opus-4-8"))
            .unwrap();
        assert_eq!(snapshot.observation_count, 0.0);
    })
    .unwrap();
}

#[test]
fn keeps_nothing_under_a_chain_name_neither_a_new_outcome_nor_a_persisted_row() {
    run(async {
        let memory = Rc::new(Memory::default());
        for key in ["chain(alpha→beta)", "chain(alpha)::large-1"] {
            memory.0.borrow_mut().push(row(key, 0.1, 9.0));
        }
        let store = persisted(&memory);
        store.initialize().await;
        store.ingest(&outcome(|o| {
            o.provider = "chain(alpha)".to_owned();
            o.model = Some("large-1".to_owned());
        }));
        assert!(store.to_rows().is_empty());
    })
    .unwrap();
}

#[test]
fn does_not_score_a_seat_by_what_its_shell_review_said_of_a_command() {
    let store = store();
    store.ingest(&outcome(|o| {
        o.source = ExecutionTraceSource::ShellReview;
        o.phase = ExecutionPhase::ShellReview;
        o.status = PhaseOutcomeStatus::Blocked;
    }));
    assert!(store.get_all_snapshots().is_empty());
    store.ingest(&outcome(|o| {
        o.source = ExecutionTraceSource::ClarificationReview;
        o.phase = ExecutionPhase::ClarificationReview;
    }));
    assert_eq!(
        store
            .get_snapshot("claude", None)
            .unwrap()
            .observation_count,
        1.0
    );
}
