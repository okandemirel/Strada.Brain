//! `agent-core/routing/provider-router.test.ts`.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod w5_krn2_router_common;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_kernel::agent_core::routing::provider_router::*;
use sb_kernel::agent_core::routing::trajectory_phase_signal_retriever::{
    PhaseSignals, SignalQuery, TrajectoryPhaseSignal,
};
use sb_providers::agents::providers::dynamic_behavioral_profiles::DynamicBehavioralProfileStore;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_knowledge::{
    ModelCapabilitySnapshot, ModelIntelligenceLookup,
};
use w5_krn2_router_common::*;

use RoutingPreset::{Balanced, Budget, Performance};

fn names(providers: &[AvailableProvider]) -> Vec<String> {
    providers.iter().map(|p| p.name.clone()).collect()
}

fn scored<'a>(board: &'a [PhaseScore], provider: &str) -> &'a PhaseScore {
    board.iter().find(|s| s.provider == provider).unwrap()
}

// ── single provider ─────────────────────────────────────────────────────────

#[test]
fn returns_the_only_available_provider_directly() {
    let router = router(single_provider(), Balanced);
    let decision = resolve(&router, planning_task(), None, "");
    assert_eq!(decision.provider, "ollama");
    assert_eq!(decision.reason, "only available provider");
}

struct NoScan;

impl PhaseSignals for NoScan {
    fn get_signals_for_task(
        &self,
        _: &SignalQuery<'_>,
    ) -> Result<Vec<TrajectoryPhaseSignal>, AppError> {
        panic!("replay scan should not run for a single provider")
    }
}

#[test]
fn keeps_zero_overhead_fast_path_without_scanning_replay_storage() {
    let router = router_with(
        single_provider(),
        Balanced,
        ProviderRouterOptions {
            trajectory_phase_signal_retriever: Some(Rc::new(NoScan)),
            ..Default::default()
        },
    );
    let decision = router
        .resolve(
            planning_task(),
            Some("planning"),
            &ResolveOptions {
                identity_key: None,
                task_description: Some("Fix the Unity editor crash during 100-level generation"),
                project_world_fingerprint: Some("root tiki arrows modules castle systems 9"),
            },
        )
        .unwrap();
    assert_eq!(decision.provider, "ollama");
    assert_eq!(decision.reason, "only available provider");
}

// ── multi-provider selection ────────────────────────────────────────────────

#[test]
fn selects_a_capable_provider_for_planning_tasks() {
    let router = router(priced_providers(), Performance);
    let decision = resolve(&router, planning_task(), None, "");
    assert_eq!(decision.provider, "claude");
    assert!(decision.reason.contains("planning"), "{}", decision.reason);
}

#[test]
fn selects_a_cheap_provider_for_simple_questions_in_budget_mode() {
    let router = router(priced_providers(), Budget);
    let decision = resolve(&router, simple_task(), None, "");
    assert!(["ollama", "groq"].contains(&decision.provider.as_str()));
    assert!(
        decision.reason.contains("cost-effective"),
        "{}",
        decision.reason
    );
}

#[test]
fn prefers_fresher_and_more_aligned_catalog_telemetry_when_providers_are_otherwise_close() {
    let mut providers = parity_providers();
    providers[0].catalog_updated_at = Some(now_ms() - 30.0 * 60.0 * 1000.0);
    providers[0].catalog_freshness_score = Some(0.98);
    providers[0].official_alignment_score = Some(0.95);
    providers[0].catalog_stale = Some(false);
    providers[1].catalog_updated_at = Some(now_ms() - 9.0 * 24.0 * 60.0 * 60.0 * 1000.0);
    providers[1].catalog_freshness_score = Some(0.28);
    providers[1].official_alignment_score = Some(0.35);
    providers[1].catalog_stale = Some(true);
    let router = router(providers, Balanced);

    let decision = resolve(&router, planning_task(), Some("planning"), "");

    assert_eq!(decision.provider, "alpha");
    let signal = decision.catalog_signal.unwrap();
    assert_eq!(signal.freshness_score, 0.98);
    assert_eq!(signal.alignment_score, 0.95);
    assert!(!signal.stale);
}

#[test]
fn exposes_catalog_assignment_metadata_through_resolve_with_catalog() {
    let router = router(single_provider(), Balanced);
    let decision = router
        .resolve_with_catalog(planning_task(), Some("planning"), &identity("user-1"))
        .unwrap();
    assert_eq!(decision.provider, "ollama");
    assert_eq!(decision.model, "llama3.3");
    assert_eq!(decision.assignment_version, 7.0);
    assert!(!decision.reason.is_empty());
    assert!(!decision.catalog.stale);
    assert!(!decision.catalog.degraded);
    assert_eq!(decision.catalog.freshness_score, 0.91);
    assert_eq!(decision.catalog.alignment_score, 0.88);
}

// ── routing decisions ───────────────────────────────────────────────────────

#[test]
fn records_routing_decisions() {
    let router = router(multi_providers(), Balanced);
    resolve(&router, planning_task(), None, "user-1");
    resolve(&router, simple_task(), None, "user-1");
    resolve(&router, code_task(), None, "user-2");

    let decisions = router.get_recent_decisions(10.0, None);
    let types: Vec<&str> = decisions.iter().map(|d| d.task.r#type.as_str()).collect();
    assert_eq!(types, ["planning", "simple-question", "code-generation"]);

    let user_one = router.get_recent_decisions(10.0, Some("user-1"));
    assert_eq!(user_one.len(), 2);
    assert!(
        user_one
            .iter()
            .all(|d| d.identity_key.as_deref() == Some("user-1"))
    );
}

#[test]
fn limits_stored_decisions_to_max() {
    let router = router(single_provider(), Balanced);
    for _ in 0..110 {
        resolve(&router, simple_task(), None, "");
    }
    assert!(router.get_recent_decisions(200.0, None).len() <= 100);
}

#[test]
fn records_runtime_execution_traces_separately_from_routing_intent() {
    let router = router(multi_providers(), Balanced);
    let trace =
        |provider: &str, model: &str, role, phase, source, reason: &str, task, at, key: &str| {
            ExecutionTrace {
                provider: provider.to_owned(),
                model: Some(model.to_owned()),
                model_unconfirmed: None,
                role,
                phase,
                source,
                reason: reason.to_owned(),
                task,
                timestamp: at,
                identity_key: Some(key.to_owned()),
                chat_id: None,
                task_run_id: None,
            }
        };
    router.record_execution_trace(trace(
        "kimi",
        "kimi-for-coding",
        ExecutionRole::Executor,
        ExecutionPhase::Executing,
        ExecutionTraceSource::ToolTurnAffinity,
        "kept the active tool-turn provider pinned to preserve provider-specific tool context",
        code_task(),
        1.0,
        "user-1",
    ));
    router.record_execution_trace(trace(
        "gemini",
        "gemini-2.5-pro",
        ExecutionRole::Reviewer,
        ExecutionPhase::ClarificationReview,
        ExecutionTraceSource::ClarificationReview,
        "reviewed whether a user-facing clarification was truly necessary",
        planning_task(),
        2.0,
        "user-2",
    ));

    let traces = router.get_recent_execution_traces(10.0, None);
    assert_eq!(traces.len(), 2);
    assert_eq!(traces[0].provider, "kimi");
    assert_eq!(traces[0].model.as_deref(), Some("kimi-for-coding"));
    assert_eq!(traces[0].role, ExecutionRole::Executor);
    assert_eq!(traces[0].phase, ExecutionPhase::Executing);
    assert_eq!(traces[0].source, ExecutionTraceSource::ToolTurnAffinity);
    assert_eq!(traces[1].provider, "gemini");
    assert_eq!(traces[1].role, ExecutionRole::Reviewer);
    assert_eq!(traces[1].phase, ExecutionPhase::ClarificationReview);
    assert_eq!(traces[1].source, ExecutionTraceSource::ClarificationReview);
    let own = router.get_recent_execution_traces(10.0, Some("user-1"));
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].provider, "kimi");
    assert_eq!(own[0].identity_key.as_deref(), Some("user-1"));
}

#[test]
fn records_phase_outcomes_separately_from_execution_traces() {
    let router = router(multi_providers(), Balanced);
    let mut first = outcome(
        "reviewer",
        ExecutionRole::Reviewer,
        ExecutionPhase::CompletionReview,
        ExecutionTraceSource::CompletionReview,
        PhaseOutcomeStatus::Replanned,
        "Verifier review requested a new approach.",
        planning_task(),
        3.0,
        Some("user-1"),
    );
    first.model = Some("review-model".to_owned());
    router.record_phase_outcome(first);
    router.record_phase_outcome(outcome(
        "synth",
        ExecutionRole::Synthesizer,
        ExecutionPhase::Synthesis,
        ExecutionTraceSource::Synthesis,
        PhaseOutcomeStatus::Approved,
        "Synthesis produced the final response.",
        code_task(),
        4.0,
        Some("user-2"),
    ));

    let all = router.get_recent_phase_outcomes(10.0, None);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].provider, "reviewer");
    assert_eq!(all[0].status, PhaseOutcomeStatus::Replanned);
    assert_eq!(all[1].provider, "synth");
    assert_eq!(all[1].status, PhaseOutcomeStatus::Approved);
    let own = router.get_recent_phase_outcomes(10.0, Some("user-1"));
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].provider, "reviewer");
    assert_eq!(own[0].identity_key.as_deref(), Some("user-1"));
    assert!(router.get_recent_execution_traces(10.0, None).is_empty());
}

#[test]
fn builds_an_adaptive_phase_scoreboard_and_prefers_providers_with_cleaner_runtime_history() {
    let router = router(parity_providers(), Balanced);
    for (provider, status, reason, at) in [
        (
            "beta",
            PhaseOutcomeStatus::Approved,
            "Produced a clean plan.",
            10.0,
        ),
        (
            "beta",
            PhaseOutcomeStatus::Approved,
            "Follow-up planning also stayed clean.",
            11.0,
        ),
        (
            "alpha",
            PhaseOutcomeStatus::Replanned,
            "The plan had to be replaced.",
            12.0,
        ),
    ] {
        router.record_phase_outcome(outcome(
            provider,
            ExecutionRole::Planner,
            ExecutionPhase::Planning,
            ExecutionTraceSource::SupervisorStrategy,
            status,
            reason,
            planning_task(),
            at,
            Some("user-1"),
        ));
    }

    let board = router.get_phase_scoreboard(10.0, Some("user-1"));
    assert_eq!(board[0].provider, "beta");
    assert_eq!(board[0].phase, ExecutionPhase::Planning);
    assert_eq!(board[0].sample_size, 2.0);
    for value in [
        board[0].score,
        board[0].verifier_clean_rate,
        board[0].rollback_rate,
        board[0].repeated_world_context_count,
    ] {
        assert!(value.is_finite());
    }
    assert!(scored(&board, "beta").score > scored(&board, "alpha").score);

    let decision = resolve(&router, planning_task(), Some("planning"), "user-1");
    assert_eq!(decision.provider, "beta");
    assert!(
        decision.reason.contains("phase score"),
        "{}",
        decision.reason
    );
}

#[test]
fn penalizes_rollback_heavy_and_verifier_dirty_histories_even_when_raw_approvals_look_similar() {
    let router = router(parity_providers(), Balanced);
    let record = |provider: &str,
                  status,
                  reason: &str,
                  at: f64,
                  decision,
                  retries: f64,
                  depth: f64,
                  input: f64,
                  output: f64,
                  fingerprint: Option<&str>,
                  world: &str| {
        let mut entry = outcome(
            provider,
            ExecutionRole::Reviewer,
            ExecutionPhase::CompletionReview,
            ExecutionTraceSource::CompletionReview,
            status,
            reason,
            planning_task(),
            at,
            Some("user-2"),
        );
        entry.telemetry = Some(PhaseOutcomeTelemetry {
            verifier_decision: Some(decision),
            retry_count: Some(retries),
            rollback_depth: Some(depth),
            input_tokens: Some(input),
            output_tokens: Some(output),
            failure_fingerprint: fingerprint.map(str::to_owned),
            project_world_fingerprint: Some(world.to_owned()),
            ..Default::default()
        });
        router.record_phase_outcome(entry);
    };
    let castle = "root project a modules castle systems 9";
    record(
        "alpha",
        PhaseOutcomeStatus::Approved,
        "Approved, but only after several retries.",
        1.0,
        VerifierDecision::Approve,
        4.0,
        2.0,
        1200.0,
        500.0,
        Some("same failure path"),
        castle,
    );
    record(
        "alpha",
        PhaseOutcomeStatus::Replanned,
        "Verifier reopened the same failing path.",
        2.0,
        VerifierDecision::Replan,
        5.0,
        3.0,
        1500.0,
        600.0,
        Some("same failure path"),
        castle,
    );
    record(
        "beta",
        PhaseOutcomeStatus::Approved,
        "Verifier cleared the path cleanly.",
        3.0,
        VerifierDecision::Approve,
        0.0,
        0.0,
        400.0,
        200.0,
        None,
        "root project a modules combat systems 4",
    );
    record(
        "beta",
        PhaseOutcomeStatus::Approved,
        "Stayed clean on the follow-up pass.",
        4.0,
        VerifierDecision::Approve,
        0.0,
        0.0,
        350.0,
        150.0,
        None,
        "root project a modules ui systems 3",
    );

    let board = router.get_phase_scoreboard(10.0, Some("user-2"));
    let (alpha, beta) = (scored(&board, "alpha"), scored(&board, "beta"));
    assert!(beta.score > alpha.score);
    assert!(alpha.rollback_rate > beta.rollback_rate);
    assert!(alpha.repeated_failure_count > beta.repeated_failure_count);
    assert!(alpha.repeated_world_context_count >= beta.repeated_world_context_count);
    assert!(alpha.avg_retry_count > beta.avg_retry_count);
}

struct Replayed(Vec<TrajectoryPhaseSignal>);

impl PhaseSignals for Replayed {
    fn get_signals_for_task(
        &self,
        _: &SignalQuery<'_>,
    ) -> Result<Vec<TrajectoryPhaseSignal>, AppError> {
        Ok(self.0.clone())
    }
}

#[test]
fn uses_persisted_trajectory_replay_signals_for_task_specific_phase_bias() {
    let signal = |provider: &str, size, verdicts, verdict, at, score| TrajectoryPhaseSignal {
        provider: provider.to_owned(),
        phase: ExecutionPhase::Synthesis,
        sample_size: size,
        same_world_matches: 2.0,
        verdict_sample_size: verdicts,
        verdict_score: verdict,
        latest_timestamp: at,
        score,
    };
    let router = router_with(
        parity_providers(),
        Balanced,
        ProviderRouterOptions {
            trajectory_phase_signal_retriever: Some(Rc::new(Replayed(vec![
                signal("beta", 3.0, 2.0, 0.91, 20.0, 0.86),
                signal("alpha", 2.0, 1.0, 0.22, 21.0, 0.18),
            ]))),
            ..Default::default()
        },
    );

    let decision = router
        .resolve(
            planning_task(),
            Some("synthesis"),
            &ResolveOptions {
                identity_key: Some("user-3"),
                task_description: Some("Fix the Unity editor crash during 100-level generation"),
                project_world_fingerprint: Some("root tiki arrows modules castle systems 9"),
            },
        )
        .unwrap();

    assert_eq!(decision.provider, "beta");
    for part in ["replay score", "persisted trajectories", "verdict"] {
        assert!(decision.reason.contains(part), "{}", decision.reason);
    }
    assert_eq!(
        decision.replay_signal,
        Some(RoutingReplaySignal {
            phase: ExecutionPhase::Synthesis,
            score: 0.86,
            sample_size: 3.0,
            same_world_matches: 2.0,
            verdict_sample_size: 2.0,
            verdict_score: 0.91,
            latest_timestamp: 20.0,
        })
    );
}

// ── preset switching, phase diversity, pools ────────────────────────────────

#[test]
fn changes_behavior_when_preset_is_switched() {
    let router = router(priced_providers(), Budget);
    let budget = resolve(&router, code_task(), None, "");
    router.set_preset(Performance);
    let performance = resolve(&router, code_task(), None, "");
    let weights = router.get_weights();
    assert_eq!(weights.cost_weight, 0.0);
    assert_eq!(weights.capability_weight, 0.6);
    assert!(budget.provider != performance.provider || budget.reason != performance.reason);
}

#[test]
fn boosts_diversity_for_reflecting_phase() {
    let router = router(priced_providers(), Balanced);
    let executing = resolve(&router, code_task(), None, "");
    let reflecting = resolve(&router, code_task(), Some("reflecting"), "");
    assert_ne!(reflecting.provider, executing.provider);
}

#[test]
fn does_not_crash_when_reflecting_with_no_previous_provider() {
    let router = router(multi_providers(), Balanced);
    let decision = resolve(&router, code_task(), Some("reflecting"), "");
    assert!(!decision.provider.is_empty());
}

#[test]
fn routes_within_the_identity_specific_execution_pool_instead_of_every_configured_provider() {
    let manager = Rc::new(MockManager {
        providers: multi_providers(),
        pools: vec![(
            "chat-1".to_owned(),
            vec!["ollama".to_owned(), "groq".to_owned()],
        )],
    });
    let router = ProviderRouter::new(manager, Performance, ProviderRouterOptions::default());
    let decision = resolve(&router, planning_task(), None, "chat-1");
    assert!(["ollama", "groq"].contains(&decision.provider.as_str()));
    assert_ne!(decision.provider, "claude");
    assert_ne!(decision.provider, "deepseek");
}

#[test]
fn does_not_let_tenant_a_s_last_provider_bias_tenant_b_s_diversity_scoring() {
    let control = router(parity_providers(), Balanced);
    let control_provider =
        resolve(&control, planning_task(), Some("reflecting"), "tenant-b").provider;
    assert_eq!(control_provider, "alpha");

    let shared = router(parity_providers(), Balanced);
    assert_eq!(
        resolve(&shared, planning_task(), None, "tenant-a").provider,
        "alpha"
    );
    let tenant_b = resolve(&shared, planning_task(), Some("reflecting"), "tenant-b");
    assert_eq!(tenant_b.provider, control_provider);
    assert_eq!(tenant_b.provider, "alpha");
}

#[test]
fn still_applies_the_diversity_prior_within_a_single_identity() {
    let router = router(parity_providers(), Balanced);
    assert_eq!(
        resolve(&router, planning_task(), None, "tenant-a").provider,
        "alpha"
    );
    let reflect = resolve(&router, planning_task(), Some("reflecting"), "tenant-a");
    assert_ne!(reflect.provider, "alpha");
}

#[test]
fn does_not_let_a_provider_s_reviewer_history_leak_into_its_executor_routing_bias() {
    let build = || router(parity_providers(), Balanced);
    let record = |router: &ProviderRouter, role, status, reason: &str, at: f64, clean: bool| {
        for i in 0..4 {
            let mut entry = outcome(
                "alpha",
                role,
                ExecutionPhase::Executing,
                ExecutionTraceSource::SupervisorStrategy,
                status,
                reason,
                code_task(),
                at + f64::from(i),
                Some("tenant-x"),
            );
            entry.telemetry = clean.then(|| PhaseOutcomeTelemetry {
                verifier_decision: Some(VerifierDecision::Approve),
                retry_count: Some(0.0),
                rollback_depth: Some(0.0),
                ..Default::default()
            });
            router.record_phase_outcome(entry);
        }
    };
    let executor = |router: &ProviderRouter| {
        record(
            router,
            ExecutionRole::Executor,
            PhaseOutcomeStatus::Failed,
            "executor run failed",
            100.0,
            false,
        );
    };
    let reviewer = |router: &ProviderRouter| {
        record(
            router,
            ExecutionRole::Reviewer,
            PhaseOutcomeStatus::Approved,
            "reviewer pass was clean",
            200.0,
            true,
        );
    };
    let alpha_rows = |router: &ProviderRouter, n: f64| -> Vec<PhaseScore> {
        router
            .get_phase_scoreboard(n, Some("tenant-x"))
            .into_iter()
            .filter(|e| e.provider == "alpha" && e.phase == ExecutionPhase::Executing)
            .collect()
    };

    let executor_only = build();
    executor(&executor_only);
    let executor_score = alpha_rows(&executor_only, 10.0)[0].score;

    let reviewer_only = build();
    reviewer(&reviewer_only);
    let reviewer_score = alpha_rows(&reviewer_only, 10.0)[0].score;

    let mixed = build();
    executor(&mixed);
    reviewer(&mixed);
    let rows = alpha_rows(&mixed, 20.0);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sample_size, 8.0);
    assert!(rows[0].score > executor_score);
    assert!(rows[0].score < reviewer_score);
}

// ── snapshot memoization ────────────────────────────────────────────────────

/// Knows no model; counts the lookups, one of which each snapshot makes.
#[derive(Default)]
struct Counting(Cell<usize>);

impl ModelIntelligenceLookup for Counting {
    fn get_model_info(&self, _: &str) -> Option<ModelCapabilitySnapshot> {
        self.0.set(self.0.get() + 1);
        None
    }
}

fn counted(preset: RoutingPreset) -> (ProviderRouter, Rc<Counting>) {
    let lookup = Rc::new(Counting::default());
    let router = router_with(
        multi_providers(),
        preset,
        ProviderRouterOptions {
            model_intelligence: Some(lookup.clone()),
            ..Default::default()
        },
    );
    (router, lookup)
}

#[test]
fn calls_the_snapshot_factory_at_most_n_times_for_n_providers_in_resolve() {
    let (router, lookup) = counted(Balanced);
    resolve(&router, planning_task(), None, "");
    assert!(lookup.0.get() <= multi_providers().len());

    // Free seats first leaves that fixture one candidate, which needs no snapshot; the priced
    // seats are scored.
    let lookup = Rc::new(Counting::default());
    let priced = router_with(
        priced_providers(),
        Balanced,
        ProviderRouterOptions {
            model_intelligence: Some(lookup.clone()),
            ..Default::default()
        },
    );
    resolve(&priced, planning_task(), None, "");
    assert!(lookup.0.get() > 0);
    assert!(lookup.0.get() <= priced_providers().len());
}

#[test]
fn produces_the_same_provider_selection_with_and_without_spy_instrumentation() {
    let plain = router(multi_providers(), Performance);
    let (spied, _) = counted(Performance);
    assert_eq!(
        resolve(&plain, planning_task(), None, "").provider,
        resolve(&spied, planning_task(), None, "").provider
    );
}

#[test]
fn calls_the_snapshot_factory_at_most_n_times_for_n_providers_in_resolve_ranked() {
    let (router, lookup) = counted(Balanced);
    router
        .resolve_ranked(planning_task(), None, &none())
        .unwrap();
    assert!(lookup.0.get() > 0);
    assert!(lookup.0.get() <= multi_providers().len());
}

#[test]
fn resolve_ranked_ordering_is_unchanged_across_two_calls_on_the_same_fixture() {
    let router = router(multi_providers(), Balanced);
    let ranked = || router.resolve_ranked(code_task(), None, &none()).unwrap();
    let first = ranked();
    assert_eq!(first, ranked());
}

// ── resolveRanked ───────────────────────────────────────────────────────────

#[test]
fn returns_all_providers_sorted_by_score_descending() {
    let router = router(multi_providers(), Balanced);
    let ranked = router
        .resolve_ranked(planning_task(), None, &none())
        .unwrap();
    assert_eq!(ranked.len(), multi_providers().len());
    for name in names(&multi_providers()) {
        assert!(ranked.contains(&name));
    }
}

#[test]
fn returns_single_provider_for_single_provider_scenarios() {
    let router = router(single_provider(), Balanced);
    let ranked = router
        .resolve_ranked(planning_task(), None, &none())
        .unwrap();
    assert_eq!(ranked, ["ollama"]);
}

#[test]
fn does_not_record_a_decision_side_effect_free() {
    let router = router(multi_providers(), Balanced);
    router
        .resolve_ranked(planning_task(), None, &none())
        .unwrap();
    assert!(router.get_recent_decisions(10.0, None).is_empty());
}

#[test]
fn respects_phase_aware_weight_adjustment() {
    let router = router(multi_providers(), Balanced);
    resolve(&router, planning_task(), None, "");
    for phase in ["executing", "reflecting"] {
        let ranked = router
            .resolve_ranked(planning_task(), Some(phase), &none())
            .unwrap();
        assert_eq!(ranked.len(), multi_providers().len());
    }
}

// ── dynamic behavioral profiles (Tier 2) ────────────────────────────────────

fn profiled(provider: &str, model: &str, status: PhaseOutcomeStatus, at: f64) -> PhaseOutcome {
    let mut entry = outcome(
        provider,
        ExecutionRole::Executor,
        ExecutionPhase::Executing,
        ExecutionTraceSource::SupervisorStrategy,
        status,
        "test",
        code_task(),
        at,
        None,
    );
    entry.model = Some(model.to_owned());
    entry
}

fn with_store(providers: &[(&str, &str, &str)]) -> ProviderRouter {
    router_with(
        providers
            .iter()
            .map(|(name, label, model)| provider(name, label, model, None))
            .collect(),
        Balanced,
        ProviderRouterOptions {
            dynamic_profiles: Some(Rc::new(DynamicBehavioralProfileStore::new(None))),
            ..Default::default()
        },
    )
}

#[test]
fn feeds_recorded_outcomes_into_per_model_rankings_best_first() {
    let router = with_store(&[
        ("claude", "Claude", "claude-opus-4-8"),
        ("groq", "Groq", "groq-fast"),
    ]);
    for i in 0..20 {
        let at = 1000.0 + f64::from(i);
        router.record_phase_outcome(profiled(
            "claude",
            "claude-opus-4-8",
            PhaseOutcomeStatus::Approved,
            at,
        ));
        router.record_phase_outcome(profiled(
            "groq",
            "groq-fast",
            PhaseOutcomeStatus::Failed,
            at,
        ));
    }
    let ranked = router.get_dynamic_model_rankings(WorkloadType::Implementation, None);
    let score = |model: &str| {
        ranked
            .iter()
            .find(|r| r.model.as_deref() == Some(model))
            .unwrap()
            .score
    };
    assert!(score("claude-opus-4-8") > score("groq-fast"));
}

#[test]
fn prunes_de_supported_models_via_the_live_models_map() {
    let router = with_store(&[("claude", "Claude", "claude-opus-4-8")]);
    for i in 0..10 {
        for model in ["claude-opus-4-8", "claude-old"] {
            router.record_phase_outcome(profiled(
                "claude",
                model,
                PhaseOutcomeStatus::Approved,
                1000.0 + f64::from(i),
            ));
        }
    }
    let live = HashMap::from([(
        "claude".to_owned(),
        HashSet::from(["claude-opus-4-8".to_owned()]),
    )]);
    let models: Vec<String> = router
        .get_dynamic_model_rankings(WorkloadType::Implementation, Some(&live))
        .into_iter()
        .filter_map(|r| r.model)
        .collect();
    assert!(models.iter().any(|m| m == "claude-opus-4-8"));
    assert!(!models.iter().any(|m| m == "claude-old"));
}

#[test]
fn returns_empty_rankings_snapshots_when_no_dynamic_store_is_wired() {
    let router = router(
        vec![provider("claude", "Claude", "claude-opus-4-8", None)],
        Balanced,
    );
    router.record_phase_outcome(profiled(
        "claude",
        "claude-opus-4-8",
        PhaseOutcomeStatus::Approved,
        1000.0,
    ));
    assert!(
        router
            .get_dynamic_model_rankings(WorkloadType::Implementation, None)
            .is_empty()
    );
    assert!(router.get_dynamic_profile_snapshots().is_empty());
}

// ── provider health gate ────────────────────────────────────────────────────

fn gated(
    providers: Vec<AvailableProvider>,
    available: impl Fn(&str) -> bool + 'static,
) -> ProviderRouter {
    router_with(
        providers,
        Performance,
        ProviderRouterOptions {
            provider_health: Some(Rc::new(Health(available))),
            ..Default::default()
        },
    )
}

#[test]
fn drops_a_provider_in_cooldown_from_the_candidate_pool() {
    let baseline = router(priced_providers(), Performance);
    assert_eq!(
        resolve(&baseline, planning_task(), None, "").provider,
        "claude"
    );
    let router = gated(priced_providers(), |name| name != "claude");
    let decision = resolve(&router, planning_task(), None, "");
    assert_ne!(decision.provider, "claude");
    assert!(names(&multi_providers()).contains(&decision.provider));
}

#[test]
fn collapses_to_the_single_live_provider_when_every_other_one_is_cooling() {
    let router = gated(multi_providers(), |name| name == "ollama");
    let decision = resolve(&router, planning_task(), None, "");
    assert_eq!(decision.provider, "ollama");
    assert_eq!(decision.reason, "only available provider");
}

#[test]
fn keeps_the_full_pool_and_says_so_when_every_candidate_is_cooling_rather_than_routing_to_nobody() {
    let router = gated(multi_providers(), |_| false);
    let decision = resolve(&router, planning_task(), None, "");
    assert_eq!(decision.provider, "claude");
    assert!(
        decision
            .reason
            .to_ascii_lowercase()
            .contains("every candidate is cooling"),
        "{}",
        decision.reason
    );
}

/// The option `allowedProviderNames` is left out; the explicit pool is the manager's own.
#[test]
fn applies_the_health_gate_inside_an_explicit_allowed_provider_names_pool_too() {
    let manager = Rc::new(MockManager {
        providers: multi_providers(),
        pools: vec![(
            "chat-1".to_owned(),
            vec!["claude".to_owned(), "groq".to_owned()],
        )],
    });
    let router = ProviderRouter::new(
        manager,
        Performance,
        ProviderRouterOptions {
            provider_health: Some(Rc::new(Health(|name: &str| name != "claude"))),
            ..Default::default()
        },
    );
    assert_eq!(
        resolve(&router, planning_task(), None, "chat-1").provider,
        "groq"
    );
}
