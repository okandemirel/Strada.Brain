//! The script's classification, signal and router cases.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::StepResult;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::learning::types::{
    Trajectory, TrajectoryOutcome, TrajectoryPhaseReplay, TrajectoryReplayContext,
};
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::routing::confidence_estimator::*;
use sb_kernel::agent_core::routing::phase_verdict::*;
use sb_kernel::agent_core::routing::provider_router::*;
use sb_kernel::agent_core::routing::routing_presets::routing_preset;
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_kernel::agent_core::routing::trajectory_phase_signal_retriever::*;
use sb_providers::agents::providers::dynamic_behavioral_profiles::DynamicBehavioralProfileStore;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_catalog::*;
use sb_providers::agents::providers::provider_knowledge::*;
use sb_values::common::cost_model::ModelRates;

use super::json::*;

type Trace = Rc<RefCell<Vec<Value>>>;

/// The clock the script pins.
fn pin_clock() {
    let now = Some(1_800_000_000_000.0);
    sb_kernel::host::test_hooks::set_now(now);
    sb_records::host::test_hooks::set_now(now);
}

fn say(trace: &Trace, line: String) {
    trace.borrow_mut().push(line.as_str().into());
}

pub fn classify(input: &Value) -> Value {
    task_out(TaskClassifier::new().classify(&text(input, "prompt")))
}

pub fn tool(input: &Value) -> Value {
    task_out(TaskClassifier::new().classify_tool_call(&text(input, "name")))
}

pub fn phase_verdict(input: &Value) -> Value {
    let status = opt_text(input, "status").and_then(|s| PhaseOutcomeStatus::parse(&s));
    let decision = opt_text(input, "decision").and_then(|d| VerifierDecision::parse(&d));
    let derived = derive_phase_verdict(status, decision).map_or(Value::Null, |v| {
        out()
            .set("label", v.label.as_str())
            .set("score", v.score)
            .done()
    });
    out()
        .set("derived", derived)
        .set("fallback", score_phase_verdict_fallback(status, decision))
        .done()
}

fn weights_out(w: RoutingWeights) -> Value {
    out()
        .set("costWeight", w.cost_weight)
        .set("capabilityWeight", w.capability_weight)
        .set("speedWeight", w.speed_weight)
        .set("diversityWeight", w.diversity_weight)
        .done()
}

pub fn preset(input: &Value) -> Value {
    weights_out(routing_preset(
        RoutingPreset::parse(&text(input, "preset")).unwrap(),
    ))
}

pub fn estimate(input: &Value) -> Value {
    let state = at(input, "agentState");
    let steps: Vec<StepResult> = list(state, "stepResults")
        .iter()
        .map(|s| StepResult {
            tool_name: String::new(),
            success: flag(s, "success"),
            summary: Default::default(),
            timestamp: 0.0,
            command: None,
            error_category: None,
            input_signature: None,
            target_path: None,
        })
        .collect();
    let caps = present(input, "providerCapabilities").map(capabilities);
    ConfidenceEstimator::new()
        .estimate(&EstimateContext {
            task: task(at(input, "task")),
            provider_name: &text(input, "providerName"),
            provider_capabilities: caps.as_ref(),
            agent_state: AgentStateRef {
                consecutive_errors: num(state, "consecutiveErrors"),
                step_results: &steps,
            },
            response_length: num(input, "responseLength"),
        })
        .into()
}

fn trajectory(v: &Value) -> Trajectory {
    let outcome = at(v, "outcome");
    let replay_context = present(outcome, "replayContext").map(|context| TrajectoryReplayContext {
        project_world_fingerprint: opt_text(context, "projectWorldFingerprint"),
        verifier_summary: js(context, "verifierSummary"),
        phase_telemetry: present(context, "phaseTelemetry").map(|_| {
            list(context, "phaseTelemetry")
                .iter()
                .map(|p| TrajectoryPhaseReplay {
                    phase: text(p, "phase"),
                    role: text(p, "role"),
                    provider: text(p, "provider"),
                    model: None,
                    source: text(p, "source"),
                    status: opt_text(p, "status"),
                    verifier_decision: opt_text(p, "verifierDecision"),
                    phase_verdict: opt_text(p, "phaseVerdict"),
                    phase_verdict_score: opt_num(p, "phaseVerdictScore"),
                    retry_count: None,
                    rollback_depth: None,
                    timestamp: num(p, "timestamp"),
                    read_from: Object::new(),
                })
                .collect()
        }),
        ..Default::default()
    });
    Trajectory {
        id: text(v, "id"),
        session_id: "s".to_owned(),
        chat_id: None,
        task_run_id: None,
        user_id: None,
        project_id: None,
        task_description: js(v, "taskDescription").unwrap_or_default(),
        steps: Vec::new(),
        outcome: TrajectoryOutcome {
            success: true,
            final_output: None,
            total_steps: 0.0,
            had_errors: false,
            error_count: 0.0,
            duration_ms: 0.0,
            completion_rate: 1.0,
            replay_context,
            read_from: Object::new(),
        },
        applied_instinct_ids: Vec::new(),
        created_at: num(v, "createdAt"),
        processed: false,
        processing_metadata: None,
    }
}

struct Storage {
    spec: Value,
    trace: Trace,
}

impl ReplayStorage for Storage {
    fn get_trajectories(&self, limit: f64) -> Result<Vec<Trajectory>, AppError> {
        say(&self.trace, format!("trajectories {limit}"));
        if flag(&self.spec, "failing") {
            return Err(AppError::new("storage is closed"));
        }
        Ok(list(&self.spec, "trajectories")
            .iter()
            .map(trajectory)
            .collect())
    }

    fn get_latest_trajectory_verdict_scores(
        &self,
        ids: &[String],
    ) -> Result<Vec<(String, f64)>, AppError> {
        say(&self.trace, format!("verdicts {}", ids.join(",")));
        Ok(list(&self.spec, "verdicts")
            .iter()
            .map(|pair| {
                let pair = pair.as_array().unwrap();
                (
                    pair[0].as_str().unwrap().to_string_lossy(),
                    sb_replay::to_number(&pair[1]),
                )
            })
            .collect())
    }
}

fn retriever(spec: &Value, trace: &Trace) -> TrajectoryPhaseSignalRetriever {
    TrajectoryPhaseSignalRetriever::new(
        Rc::new(Storage {
            spec: spec.clone(),
            trace: trace.clone(),
        }),
        opt_num(spec, "limit"),
    )
}

pub fn signals(input: &Value) -> Result<Value, AppError> {
    // The retriever reads the clock the script pins.
    pin_clock();
    let trace = Trace::default();
    let task_description = text(input, "taskDescription");
    let world = opt_text(input, "world");
    let found = retriever(input, &trace).get_signals_for_task(&SignalQuery {
        task_description: &task_description,
        phase: ExecutionPhase::parse(&text(input, "phase")).unwrap(),
        project_world_fingerprint: world.as_deref(),
    })?;
    let signals = found
        .iter()
        .map(|s| {
            out()
                .set("provider", s.provider.as_str())
                .set("phase", s.phase.as_str())
                .set("sampleSize", s.sample_size)
                .set("sameWorldMatches", s.same_world_matches)
                .set("verdictSampleSize", s.verdict_sample_size)
                .set("verdictScore", s.verdict_score)
                .set("latestTimestamp", s.latest_timestamp)
                .set("score", s.score)
                .done()
        })
        .collect();
    Ok(out()
        .set("signals", Value::Array(signals))
        .set("trace", Value::Array(trace.borrow().clone()))
        .done())
}

fn available(v: &Value) -> AvailableProvider {
    AvailableProvider {
        name: text(v, "name"),
        label: text(v, "label"),
        default_model: text(v, "defaultModel"),
        capabilities: present(v, "capabilities").map(capabilities),
        catalog_updated_at: opt_num(v, "catalogUpdatedAt"),
        catalog_freshness_score: opt_num(v, "catalogFreshnessScore"),
        catalog_stale: opt_flag(v, "catalogStale"),
        official_alignment_score: opt_num(v, "officialAlignmentScore"),
    }
}

struct Manager {
    spec: Value,
    trace: Trace,
}

impl Manager {
    fn listed(&self) -> Vec<AvailableProvider> {
        list(&self.spec, "entries").iter().map(available).collect()
    }

    fn is(&self, mode: &str) -> bool {
        text(&self.spec, "mode") == mode
    }
}

impl ProviderManagerRef for Manager {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        say(&self.trace, "list".to_owned());
        Ok(self.listed())
    }

    fn list_execution_candidates(
        &self,
        identity_key: Option<&str>,
    ) -> Option<Result<Vec<AvailableProvider>, AppError>> {
        self.is("candidates").then(|| {
            say(
                &self.trace,
                format!("candidates {}", identity_key.unwrap_or("-")),
            );
            Ok(self.listed())
        })
    }

    fn describe_available(&self) -> Option<Result<Vec<AvailableProvider>, AppError>> {
        self.is("describe").then(|| {
            say(&self.trace, "describe".to_owned());
            Ok(self.listed())
        })
    }

    fn get_provider_capabilities(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Option<ProviderCapabilities> {
        say(
            &self.trace,
            format!("capabilities {name} {}", model.unwrap_or("undefined")),
        );
        list(&self.spec, "capabilities")
            .iter()
            .filter_map(Value::as_array)
            .find(|pair| pair[0].as_str().unwrap().to_string_lossy() == name)
            .filter(|pair| !matches!(pair[1], Value::Null))
            .map(|pair| capabilities(&pair[1]))
    }

    fn get_catalog_snapshot(
        &self,
        identity_key: Option<&str>,
    ) -> Option<Result<ProviderCatalogSnapshot, AppError>> {
        let catalog = present(&self.spec, "catalog")?;
        say(
            &self.trace,
            format!("catalog {}", identity_key.unwrap_or("-")),
        );
        let health = at(catalog, "health");
        Some(Ok(ProviderCatalogSnapshot {
            generated_at: num(catalog, "generatedAt"),
            assignment_version: num(catalog, "assignmentVersion"),
            stale: flag(catalog, "stale"),
            degraded: flag(catalog, "degraded"),
            health: ProviderCatalogSnapshotHealth {
                stale: flag(health, "stale"),
                degraded: flag(health, "degraded"),
                freshness_score: num(health, "freshnessScore"),
                alignment_score: num(health, "alignmentScore"),
                updated_at: opt_num(health, "updatedAt"),
            },
            active_provider: None,
            active_model: None,
            providers: list(catalog, "providers")
                .iter()
                .map(|p| ProviderCatalogEntry {
                    name: text(p, "name"),
                    label: text(p, "label"),
                    default_model: text(p, "defaultModel"),
                    model: text(p, "model"),
                    catalog_stale: opt_flag(p, "catalogStale"),
                    catalog_freshness_score: opt_num(p, "catalogFreshnessScore"),
                    official_alignment_score: opt_num(p, "officialAlignmentScore"),
                    catalog_updated_at: opt_num(p, "catalogUpdatedAt"),
                    ..Default::default()
                })
                .collect(),
        }))
    }
}

struct Intelligence {
    spec: Value,
    trace: Trace,
}

impl Intelligence {
    fn row(&self, key: &str, model: &str) -> Option<Vec<Value>> {
        list(&self.spec, key)
            .iter()
            .filter_map(Value::as_array)
            .find(|row| row[0].as_str().unwrap().to_string_lossy() == model)
            .map(<[Value]>::to_vec)
    }
}

impl ModelIntelligenceLookup for Intelligence {
    fn get_model_info(&self, id: &str) -> Option<ModelCapabilitySnapshot> {
        say(&self.trace, format!("info {id}"));
        let row = self.row("models", id)?;
        let info = &row[1];
        Some(ModelCapabilitySnapshot {
            context_window: num(info, "contextWindow"),
            max_output_tokens: None,
            input_price_per_million: opt_num(info, "inputPricePerMillion"),
            output_price_per_million: opt_num(info, "outputPricePerMillion"),
            supports_vision: flag(info, "supportsVision"),
            supports_thinking: flag(info, "supportsThinking"),
            supports_tool_calling: flag(info, "supportsToolCalling"),
            supports_streaming: flag(info, "supportsStreaming"),
        })
    }

    fn has_seat_price(&self) -> bool {
        present(&self.spec, "seatPrices").is_some()
    }

    fn get_seat_price(&self, seat: &str, model: &str) -> Option<ModelRates> {
        say(&self.trace, format!("price {seat} {model}"));
        let row = self.row("seatPrices", model)?;
        Some(ModelRates {
            input: sb_replay::to_number(&row[1]),
            output: sb_replay::to_number(&row[2]),
        })
    }
}

struct Cooling {
    cooling: Vec<String>,
    trace: Trace,
}

impl ProviderHealthRef for Cooling {
    fn is_available(&self, name: &str) -> bool {
        say(&self.trace, format!("health {name}"));
        !self.cooling.iter().any(|c| c == name)
    }
}

pub fn decision_in(v: &Value) -> RoutingDecision {
    RoutingDecision {
        provider: text(v, "provider"),
        model: opt_text(v, "model"),
        reason: text(v, "reason"),
        task: task(at(v, "task")),
        timestamp: num(v, "timestamp"),
        identity_key: opt_text(v, "identityKey"),
        shared: opt_flag(v, "shared"),
        catalog_signal: None,
        replay_signal: None,
    }
}

/// `recorded`: a decision as it was handed to `recordDecision`, whose members keep their order.
fn decision_out(d: &RoutingDecision) -> Value {
    let catalog = d.catalog_signal.map(|c| {
        out()
            .set("freshnessScore", c.freshness_score)
            .set("alignmentScore", c.alignment_score)
            .set("stale", c.stale)
            .opt("updatedAt", c.updated_at)
            .done()
    });
    let replay = d.replay_signal.map(|r| {
        out()
            .set("phase", r.phase.as_str())
            .set("score", r.score)
            .set("sampleSize", r.sample_size)
            .set("sameWorldMatches", r.same_world_matches)
            .set("verdictSampleSize", r.verdict_sample_size)
            .set("verdictScore", r.verdict_score)
            .set("latestTimestamp", r.latest_timestamp)
            .done()
    });
    out()
        .set("provider", d.provider.as_str())
        .opt("model", d.model.as_deref())
        .set("reason", d.reason.as_str())
        .set("task", task_out(d.task))
        .set("timestamp", d.timestamp)
        .opt("identityKey", d.identity_key.as_deref())
        .opt("shared", d.shared)
        .opt("catalogSignal", catalog)
        .opt("replaySignal", replay)
        .done()
}

fn trace_in(v: &Value) -> ExecutionTrace {
    ExecutionTrace {
        provider: text(v, "provider"),
        model: opt_text(v, "model"),
        model_unconfirmed: None,
        role: ExecutionRole::parse(&text(v, "role")).unwrap(),
        phase: ExecutionPhase::parse(&text(v, "phase")).unwrap(),
        source: ExecutionTraceSource::parse(&text(v, "source")).unwrap(),
        reason: text(v, "reason"),
        task: task(at(v, "task")),
        timestamp: num(v, "timestamp"),
        identity_key: opt_text(v, "identityKey"),
        chat_id: None,
        task_run_id: None,
    }
}

fn trace_out(t: &ExecutionTrace) -> Value {
    out()
        .set("provider", t.provider.as_str())
        .set("role", t.role.as_str())
        .set("phase", t.phase.as_str())
        .set("source", t.source.as_str())
        .set("reason", t.reason.as_str())
        .set("task", task_out(t.task))
        .set("timestamp", t.timestamp)
        .opt("identityKey", t.identity_key.as_deref())
        .done()
}

pub fn outcome_in(v: &Value) -> PhaseOutcome {
    PhaseOutcome {
        provider: text(v, "provider"),
        model: opt_text(v, "model"),
        model_unconfirmed: None,
        role: ExecutionRole::parse(&text(v, "role")).unwrap(),
        phase: ExecutionPhase::parse(&text(v, "phase")).unwrap(),
        source: ExecutionTraceSource::parse(&text(v, "source")).unwrap(),
        status: PhaseOutcomeStatus::parse(&text(v, "status")).unwrap(),
        reason: js(v, "reason").unwrap_or_default(),
        task: task(at(v, "task")),
        timestamp: num(v, "timestamp"),
        identity_key: opt_text(v, "identityKey"),
        chat_id: None,
        task_run_id: None,
        telemetry: present(v, "telemetry").map(|t| PhaseOutcomeTelemetry {
            verifier_decision: opt_text(t, "verifierDecision")
                .and_then(|d| VerifierDecision::parse(&d)),
            phase_verdict: None,
            phase_verdict_score: opt_num(t, "phaseVerdictScore"),
            retry_count: opt_num(t, "retryCount"),
            rollback_depth: opt_num(t, "rollbackDepth"),
            failure_fingerprint: opt_text(t, "failureFingerprint"),
            project_world_fingerprint: opt_text(t, "projectWorldFingerprint"),
            input_tokens: opt_num(t, "inputTokens"),
            output_tokens: opt_num(t, "outputTokens"),
        }),
        awaits_owner: None,
    }
}

fn score_out(s: &PhaseScore) -> Value {
    out()
        .set("provider", s.provider.as_str())
        .set("role", s.role.as_str())
        .set("phase", s.phase.as_str())
        .set("sampleSize", s.sample_size)
        .set("score", s.score)
        .set("approvedCount", s.approved_count)
        .set("continuedCount", s.continued_count)
        .set("replannedCount", s.replanned_count)
        .set("blockedCount", s.blocked_count)
        .set("failedCount", s.failed_count)
        .set("verifierSampleSize", s.verifier_sample_size)
        .set("verifierCleanRate", s.verifier_clean_rate)
        .set("verdictSampleSize", s.verdict_sample_size)
        .set("verdictScore", s.verdict_score)
        .set("rollbackRate", s.rollback_rate)
        .set("avgRetryCount", s.avg_retry_count)
        .set("avgTokenCost", s.avg_token_cost)
        .set("repeatedFailureCount", s.repeated_failure_count)
        .set("repeatedWorldContextCount", s.repeated_world_context_count)
        .set("latestTimestamp", s.latest_timestamp)
        .set("latestReason", s.latest_reason.clone())
        .opt("identityKey", s.identity_key.as_deref())
        .done()
}

fn read(router: &ProviderRouter, n: f64, key: Option<&str>) -> Value {
    let outcomes = router.get_recent_phase_outcomes(n, key);
    out()
        .set(
            "decisions",
            Value::Array(
                router
                    .get_recent_decisions(n, key)
                    .iter()
                    .map(decision_out)
                    .collect(),
            ),
        )
        .set(
            "traces",
            Value::Array(
                router
                    .get_recent_execution_traces(n, key)
                    .iter()
                    .map(trace_out)
                    .collect(),
            ),
        )
        .set(
            "outcomes",
            array(outcomes.iter().map(|o| {
                Value::from(
                    format!(
                        "{} {} {}",
                        o.provider,
                        o.status,
                        o.identity_key.as_deref().unwrap_or("-")
                    )
                    .as_str(),
                )
            })),
        )
        .set(
            "scoreboard",
            Value::Array(
                router
                    .get_phase_scoreboard(n, key)
                    .iter()
                    .map(score_out)
                    .collect(),
            ),
        )
        .set("preset", router.get_preset())
        .set("weights", weights_out(router.get_weights()))
        .set(
            "profiles",
            array(
                router
                    .get_dynamic_profile_snapshots()
                    .iter()
                    .map(|s| Value::from(format!("{} {}", s.key, s.observation_count).as_str())),
            ),
        )
        .set(
            "rankings",
            array(
                router
                    .get_dynamic_model_rankings(WorkloadType::Implementation, None)
                    .iter()
                    .map(|r| Value::from(format!("{} {}", r.key, r.score).as_str())),
            ),
        )
        .done()
}

fn run_step(router: &ProviderRouter, op: &Value) -> Value {
    let what = text(op, "op");
    let options = at(op, "options");
    let identity_key = opt_text(options, "identityKey");
    let task_description = opt_text(options, "taskDescription");
    let world = opt_text(options, "projectWorldFingerprint");
    let resolve_options = ResolveOptions {
        identity_key: identity_key.as_deref(),
        task_description: task_description.as_deref(),
        project_world_fingerprint: world.as_deref(),
    };
    let phase = opt_text(op, "phase");
    let phase = phase.as_deref();
    let thrown = |error: AppError| out().set("thrown", error.message.as_str()).done();
    match what.as_str() {
        "resolve" => router
            .resolve(task(at(op, "task")), phase, &resolve_options)
            .map_or_else(thrown, |d| decision_out(&d)),
        "ranked" => router
            .resolve_ranked(task(at(op, "task")), phase, &resolve_options)
            .map_or_else(thrown, |names| {
                array(names.iter().map(|n| Value::from(n.as_str())))
            }),
        "catalog" => router
            .resolve_with_catalog(task(at(op, "task")), phase, &resolve_options)
            .map_or_else(thrown, |d| {
                out()
                    .set("provider", d.provider.as_str())
                    .set("model", d.model.as_str())
                    .set("reason", d.reason.as_str())
                    .set("timestamp", d.timestamp)
                    .set("assignmentVersion", d.assignment_version)
                    .set(
                        "catalog",
                        out()
                            .set("stale", d.catalog.stale)
                            .set("degraded", d.catalog.degraded)
                            .set("freshnessScore", d.catalog.freshness_score)
                            .set("alignmentScore", d.catalog.alignment_score)
                            .opt("updatedAt", d.catalog.updated_at)
                            .done(),
                    )
                    .done()
            }),
        "outcome" => {
            router.record_phase_outcome(outcome_in(at(op, "outcome")));
            Value::Null
        }
        "decision" => {
            router.record_decision(decision_in(at(op, "decision")));
            Value::Null
        }
        "trace" => {
            router.record_execution_trace(trace_in(at(op, "trace")));
            Value::Null
        }
        "read" => read(router, num(op, "n"), opt_text(op, "identityKey").as_deref()),
        "preset" => {
            router.set_preset(RoutingPreset::parse(&text(op, "preset")).unwrap());
            router.get_preset().into()
        }
        other => panic!("unknown step {other}"),
    }
}

pub fn router(input: &Value, logged: &Rc<Cell<usize>>) -> Value {
    pin_clock();
    let spec = at(input, "spec");
    let trace = Trace::default();
    let options = ProviderRouterOptions {
        model_intelligence: present(spec, "intelligence").map(|i| {
            Rc::new(Intelligence {
                spec: i.clone(),
                trace: trace.clone(),
            }) as Rc<dyn ModelIntelligenceLookup>
        }),
        trajectory_phase_signal_retriever: present(spec, "retriever")
            .map(|r| Rc::new(retriever(r, &trace)) as Rc<dyn PhaseSignals>),
        dynamic_profiles: flag(spec, "dynamic")
            .then(|| Rc::new(DynamicBehavioralProfileStore::new(None))),
        phase_switching: opt_flag(spec, "phaseSwitching"),
        provider_health: present(spec, "cooling").map(|_| {
            Rc::new(Cooling {
                cooling: list(spec, "cooling")
                    .iter()
                    .map(|c| c.as_str().unwrap().to_string_lossy())
                    .collect(),
                trace: trace.clone(),
            }) as Rc<dyn ProviderHealthRef>
        }),
    };
    let router = ProviderRouter::new(
        Rc::new(Manager {
            spec: spec.clone(),
            trace: trace.clone(),
        }),
        RoutingPreset::parse(&text(spec, "preset")).unwrap(),
        options,
    );
    let mut steps: Vec<Value> = list(input, "ops")
        .iter()
        .map(|op| {
            let got = run_step(&router, op);
            let said: Vec<Value> = trace.borrow_mut().drain(..).collect();
            out()
                .set("got", got)
                .set("trace", Value::Array(said))
                .done()
        })
        .collect();
    steps.push(
        out()
            .set("got", read(&router, 100.0, None))
            .set("trace", Value::Array(Vec::new()))
            .done(),
    );
    out()
        .set("steps", Value::Array(steps))
        .set("logs", logs(logged))
        .done()
}
