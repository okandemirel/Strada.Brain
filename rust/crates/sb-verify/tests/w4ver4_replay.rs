//! Cases recorded from the original (`fixtures/sb-verify/W4-VER4/record.ts`): `cases.json`, and
//! `heldout.json` of another seed, recorded after the port matched. `SB_HELD_OUT` names one more.
//! Each case runs on a kernel with virtual time, so a tick of the script's clock is a sleep.

#![allow(clippy::unwrap_used)]

mod w4ver4_common;

use std::path::Path;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::learning::types::TrajectoryReplayContext;
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};
use sb_replay::{Case, Outcome, to_number};
use sb_verify::agents::autonomy::control_loop_tracker::*;
use sb_verify::agents::autonomy::error_recovery::*;
use sb_verify::agents::autonomy::execution_journal::*;
use sb_verify::agents::autonomy::interaction_policy::*;
use sb_verify::agents::autonomy::loop_recovery_review::*;
use sb_verify::agents::autonomy::progress_assessment::*;
use sb_verify::agents::autonomy::task_planner::*;
use sb_verify::agents::providers::selection::run_evidence::*;

use w4ver4_common::*;

fn run(case: &Case) -> Result<Value, JsError> {
    let input = &case.input;
    Ok(match case.op.as_str() {
        "evidence" => evidence(input)?,
        "policy" => policy(input)?,
        "loop-prompt" => s(LOOP_RECOVERY_REVIEW_SYSTEM_PROMPT),
        "loop-request" => js(&loop_request(input)),
        "loop-reply" => loop_reply(input),
        "journal" => journal(input)?,
        "tracker" => tracker(input)?,
        "cap" => cap(input),
        "progress-prompt" => s(PROGRESS_ASSESSMENT_SYSTEM_PROMPT),
        "progress" => progress(input)?,
        "progress-reply" => assessment(parse_progress_assessment(&text(input, "text")).as_ref()),
        "assess" => assess(input)?,
        "planner" => planner(input),
        "recovery" => recovery(input),
        other => panic!("unknown op {other}"),
    })
}

fn evidence(input: &Value) -> Result<Value, JsError> {
    let trace: Vec<TraceCall> = items(input, "trace")
        .iter()
        .map(|c| TraceCall {
            tool_name: string(c, "toolName"),
            success: flag(c, "success"),
        })
        .collect();
    let found = run_evidence(&text(input, "report"), &trace, &texts(input, "touched"))?;
    Ok(members([
        ("admits", Some(b(found.admits))),
        ("undone", Some(b(found.undone))),
        ("changed", Some(s(found.changed.as_str()))),
        ("claims", Some(b(found.claims))),
    ]))
}

fn policy(input: &Value) -> Result<Value, JsError> {
    let steps = items(input, "steps").to_vec();
    in_kernel(async move {
        let start = sb_rt::date_now();
        let mut machine = InteractionPolicyStateMachine::new();
        let gate = |g: Option<&InteractionGateState>| {
            g.map_or(Value::Null, |g| {
                members([
                    ("kind", Some(s(g.kind))),
                    ("reason", Some(js(&g.reason))),
                    ("requestedAt", Some(Value::Number(g.requested_at - start))),
                    ("blocksWrite", Some(b(g.blocks_write))),
                    ("planText", g.plan_text.as_ref().map(js)),
                    ("requestedBy", Some(s(&g.requested_by))),
                ])
            })
        };
        let mut seen = Vec::new();
        for step in &steps {
            let chat = string(step, "chat");
            seen.push(match string(step, "do").as_str() {
                "require" => {
                    machine.require_plan_review(
                        &chat,
                        &text(step, "reason"),
                        opt_text(step, "plan").as_ref(),
                        &string(step, "by"),
                    );
                    gate(machine.get(&chat))
                }
                "note" => {
                    let out = machine.note_user_message(
                        &chat,
                        &text(step, "text"),
                        &string(step, "by"),
                    )?;
                    gate(out.as_ref())
                }
                "block" => machine.get_write_block(&chat, flag(step, "write")).map_or(
                    Value::Null,
                    |block| {
                        members([
                            ("kind", Some(s(block.kind))),
                            ("reason", Some(js(&block.reason))),
                        ])
                    },
                ),
                "clear" => {
                    machine.clear(&chat);
                    gate(machine.get(&chat))
                }
                _ => {
                    sleep(num(step, "ms")).await;
                    Value::Null
                }
            });
        }
        Ok(Value::Array(seen))
    })
}

fn loop_request(input: &Value) -> JsString {
    let brief = input.get("brief").unwrap();
    let brief = LoopRecoveryBrief {
        fingerprint: text(brief, "fingerprint"),
        latest_reason: opt_text(brief, "latestReason"),
        verifier_summary: opt_text(brief, "verifierSummary"),
        required_actions: texts(brief, "requiredActions"),
        recent_tool_summaries: texts(brief, "recentToolSummaries"),
        touched_files: texts(brief, "touchedFiles"),
        recent_user_facing_progress: texts(brief, "recentUserFacingProgress"),
        recovery_episode: num(brief, "recoveryEpisode"),
        available_delegations: texts(brief, "availableDelegations"),
    };
    let opts = input.get("opts").map(|o| LoopRecoveryReviewOptions {
        daemon_mode: flag(o, "daemonMode"),
        max_recovery_episodes: o.get("maxRecoveryEpisodes").map(to_number),
    });
    build_loop_recovery_review_request(&brief, opts.as_ref())
}

fn loop_reply(input: &Value) -> Value {
    let parsed = parse_loop_recovery_review_decision(&text(input, "text"));
    let sanitized =
        sanitize_loop_recovery_review_decision(parsed.as_ref()).map_or(Value::Null, |d| {
            members([
                ("decision", d.decision),
                ("reason", d.reason.as_ref().map(js)),
                (
                    "recommendedNextAction",
                    d.recommended_next_action.as_ref().map(js),
                ),
                ("delegationTask", d.delegation_task.as_ref().map(js)),
                ("summary", d.summary.as_ref().map(js)),
            ])
        });
    members([
        ("parsed", Some(parsed.unwrap_or(Value::Null))),
        ("sanitized", Some(sanitized)),
    ])
}

fn journal(input: &Value) -> Result<Value, JsError> {
    let steps = items(input, "steps").to_vec();
    in_kernel(async move {
        let mut journal = ExecutionJournal::new(&JsString::new());
        let mut seen = Vec::new();
        for step in &steps {
            match string(step, "do").as_str() {
                "plan" => journal.record_plan(opt_text(step, "plan").as_ref()),
                "batch" => {
                    let calls: Vec<_> = items(step, "calls").iter().map(tool_call).collect();
                    let results: Vec<_> = items(step, "results").iter().map(tool_result).collect();
                    journal.record_tool_batch(&ToolBatch {
                        phase: phase(step, "phase"),
                        tool_calls: &calls,
                        tool_results: &results,
                        provider_name: None,
                        model_id: None,
                    });
                }
                "reflect" => journal
                    .record_reflection(&string(step, "decision"), opt_text(step, "text").as_ref()),
                "verifier" => {
                    journal.record_verifier_result(&verifier_result(step.get("result").unwrap()));
                }
                "outcome" => journal.record_phase_outcome(
                    &string(step, "phase"),
                    &outcome_status(step, "status"),
                    &text(step, "reason"),
                ),
                "world" => journal.attach_project_world_context(
                    &text(step, "summary"),
                    &text(step, "fingerprint"),
                ),
                "replan" => journal.begin_replan(
                    &agent_state(step.get("state").unwrap()),
                    &text(step, "reason"),
                ),
                "progress" => journal.record_user_facing_progress(&text(step, "summary")),
                "episode" => journal.record_loop_recovery_episode(
                    &text(step, "fingerprint"),
                    decision_kind(&string(step, "decision")),
                    &text(step, "summary"),
                ),
                "diagnosis" => journal
                    .record_delegated_diagnosis(&string(step, "type"), &text(step, "summary")),
                "tick" => sleep(num(step, "ms")).await,
                "seed" => journal.seed_from_snapshot(&snapshot_in(step.get("snapshot").unwrap())),
                _ => {
                    let touched = step
                        .get("touchedFiles")
                        .map(|_| texts(step, "touchedFiles"));
                    let brief = journal.build_recovery_brief(&RecoveryBriefParams {
                        fingerprint: &text(step, "fingerprint"),
                        latest_reason: opt_text(step, "latestReason").as_ref(),
                        touched_files: touched.as_deref(),
                        recovery_episode: num(step, "recoveryEpisode"),
                        available_delegations: &texts(step, "availableDelegations"),
                    });
                    seen.push(brief_value(&brief));
                }
            }
            if seen.is_empty() || flag(step, "snap") {
                seen.push(snapshot_value(&journal.snapshot()));
            }
        }
        for phase in PHASES {
            seen.push(js(&journal.build_prompt_section(&phase)));
        }
        seen.push(snapshot_value(&journal.snapshot()));
        seen.push(texts_value(&journal.get_learned_insights()));
        Ok(Value::Array(seen))
    })
}

fn tracker(input: &Value) -> Result<Value, JsError> {
    let config = input.get("config").unwrap().clone();
    let readonly: Vec<String> = texts(input, "readonly")
        .iter()
        .map(JsString::to_string_lossy)
        .collect();
    let steps = items(input, "steps").to_vec();
    in_kernel(async move {
        let start = sb_rt::date_now();
        let number = |key: &str| config.get(key).map(to_number);
        let mut tracker = ControlLoopTracker::new(ControlLoopConfig {
            now: None,
            same_fingerprint_threshold: number("sameFingerprintThreshold"),
            same_fingerprint_window: number("sameFingerprintWindow"),
            gate_density_threshold: number("gateDensityThreshold"),
            gate_density_window: number("gateDensityWindow"),
            max_recovery_episodes: number("maxRecoveryEpisodes"),
            stale_analysis_threshold: number("staleAnalysisThreshold"),
            hard_cap_replan: number("hardCapReplan"),
            hard_cap_block: number("hardCapBlock"),
            tool_metadata: Some(Box::new(move |name: &str| {
                readonly.iter().any(|r| r == name).then_some(false)
            })),
        });
        let caps = Value::Array(vec![
            Value::Number(tracker.max_recovery_episodes()),
            Value::Number(tracker.hard_cap_replan()),
            Value::Number(tracker.hard_cap_block()),
        ]);
        let stall = |stall: Option<ReadOnlyStall>| {
            stall.map_or(Value::Null, |s| {
                members([
                    ("calls", Some(n(s.calls as usize))),
                    ("reason", Some(self::s(&s.reason))),
                ])
            })
        };
        let mut seen = Vec::new();
        for step in &steps {
            let mut out = Value::Null;
            match string(step, "do").as_str() {
                "gate" => {
                    let trigger = tracker.record_gate(gate_event(step.get("event").unwrap()))?;
                    out = trigger.map_or(Value::Null, |t| trigger_value(&t));
                }
                "tick" => sleep(num(step, "ms")).await,
                "take" => out = stall(tracker.take_unreported_read_only_stall()),
                "clean" => tracker.mark_verification_clean(1.0),
                "intervene" => {
                    tracker.note_intervention(None);
                    out = Value::Number(tracker.last_intervention_at() - start);
                }
                "stall" => out = stall(tracker.read_only_stall()),
                "recover" => {
                    out = n(tracker.mark_recovery_attempt(&string(step, "fingerprint")) as usize);
                }
                _ => tracker.mark_tool_execution(
                    step.get("tool").map(|_| string(step, "tool")).as_deref(),
                    opt_text(step, "call").as_ref(),
                    opt_text(step, "result").as_ref(),
                ),
            }
            seen.push(Value::Array(vec![
                out,
                n(tracker.get_consecutive_text_only_gates() as usize),
                n(tracker.get_consecutive_read_only_tool_calls() as usize),
                b(tracker.had_mutations_since_last_reset()),
                n(tracker.get_read_only_streak_reports() as usize),
            ]));
        }
        Ok(members([
            ("caps", Some(caps)),
            ("seen", Some(Value::Array(seen))),
        ]))
    })
}

fn cap(input: &Value) -> Value {
    let ctx = input.get("ctx").unwrap();
    let phase = string(ctx, "phase");
    let cap = compute_adaptive_hard_cap(
        num(input, "replan"),
        num(input, "block"),
        &AdaptiveCapContext {
            phase: &phase,
            total_step_count: num(ctx, "totalStepCount"),
            has_active_plan: flag(ctx, "hasActivePlan"),
            failed_approach_count: num(ctx, "failedApproachCount"),
            reflection_override_count: ctx.get("reflectionOverrideCount").map(to_number),
        },
    );
    let stall = ReadOnlyStall {
        calls: num(input, "calls") as u32,
        reason: string(input, "reason"),
    };
    let tools = texts(input, "tools");
    let named: Vec<(String, JsString)> = tools
        .iter()
        .map(|t| (t.to_string_lossy(), t.clone()))
        .collect();
    let kept: Vec<JsString> = restrict_to_progress_tools(&named, |t| t.0.as_str())
        .into_iter()
        .map(|t| t.1)
        .collect();
    members([
        (
            "cap",
            Some(members([
                ("replan", Some(Value::Number(cap.replan))),
                ("block", Some(Value::Number(cap.block))),
            ])),
        ),
        (
            "gate",
            Some(s(read_only_streak_gate(
                &stall,
                input.get("level").map(to_number),
            ))),
        ),
        ("kept", Some(texts_value(&kept))),
    ])
}

fn progress(input: &Value) -> Result<Value, JsError> {
    let input = input.clone();
    in_kernel(async move {
        let now = sb_rt::date_now();
        let state_in = input.get("state").unwrap();
        let mut state = agent_state(state_in);
        for (step, recorded) in state
            .step_results
            .iter_mut()
            .zip(items(state_in, "stepResults"))
        {
            step.timestamp = now - num(recorded, "ago");
        }
        let prompt = text(&input, "prompt");
        let snapshot = build_behavioral_snapshot(&BuildBehavioralSnapshotParams {
            prompt: &prompt,
            state: &state,
            touched_file_count: num(&input, "touchedFileCount"),
            consecutive_text_only_gates: num(&input, "consecutiveTextOnlyGates"),
            task_started_at_ms: now - num(&input, "startedAgo"),
            draft_excerpt: &text(&input, "draftExcerpt"),
        })?;
        let steps: Vec<(&str, bool)> = state
            .step_results
            .iter()
            .map(|s| (s.tool_name.as_str(), s.success))
            .collect();
        let veto = stuck_verdict_contradicted_by(
            snapshot.time_since_last_mutation_ms,
            snapshot.mutation_step_count,
            &steps,
        );
        let given = assessment_in(input.get("assessment").unwrap());
        Ok(members([
            ("snapshot", Some(snapshot_of(&snapshot))),
            (
                "request",
                Some(js(&build_progress_assessment_request(&snapshot))),
            ),
            ("veto", Some(veto.map_or(Value::Null, s))),
            ("directive", Some(js(&build_directive_gate(&given)))),
            (
                "checkpoint",
                Some(js(&build_stuck_checkpoint_message(
                    &prompt,
                    &given,
                    &texts(&input, "touched"),
                )?)),
            ),
        ]))
    })
}

fn assess(input: &Value) -> Result<Value, JsError> {
    let input = input.clone();
    in_kernel(async move {
        let log = Log::default();
        let now = sb_rt::date_now();
        let state = agent_state(&Value::Object(Object::new()));
        let state = sb_contracts::agents::agent_state::AgentState {
            phase: sb_contracts::agents::agent_state::AgentPhase::Executing,
            plan: None,
            ..state
        };
        let snapshot = build_behavioral_snapshot(&BuildBehavioralSnapshotParams {
            prompt: &"fix Player.cs".into(),
            state: &state,
            touched_file_count: 1.0,
            consecutive_text_only_gates: 2.0,
            task_started_at_ms: now,
            draft_excerpt: &"d".into(),
        })?;
        let reviewer_in = input.get("reviewer").unwrap();
        let reviewer = AssessmentReviewer {
            provider: Rc::new(FakeProvider::new(&input, log.clone())),
            provider_name: string(reviewer_in, "providerName"),
            model_id: reviewer_in
                .get("modelId")
                .map(|_| string(reviewer_in, "modelId")),
        };
        let record = recording_usage(log.clone(), flag(&input, "recordThrows"));
        let pending =
            sb_rt::start(
                async move { run_progress_assessment(&snapshot, &reviewer, &record).await },
            );
        log.push(s("called"));
        let result = pending.await;
        Ok(members([
            ("log", Some(log.value())),
            ("result", Some(assessment(result.as_ref()))),
        ]))
    })
}

fn planner(input: &Value) -> Value {
    let input = input.clone();
    in_kernel(async move {
        let start = sb_rt::date_now();
        let options = input.get("options").unwrap();
        let mut planner = TaskPlanner::new(TaskPlannerOptions {
            iteration_budget: options.get("iterationBudget").map(to_number),
            build_tool_name: options
                .get("buildToolName")
                .map(|_| string(options, "buildToolName")),
        });
        let sink = Rc::new(FakeSink::new(start));
        let mut seen = Vec::new();
        for step in items(&input, "steps") {
            let mut out = Value::Null;
            let thrown = |e: sb_contracts::AppError| members([("thrown", Some(s(e.message)))]);
            match string(step, "do").as_str() {
                "start" => {
                    sink.throws.set(flag(step, "sinkThrows"));
                    let owned = |key: &str| step.get(key).map(|_| string(step, key));
                    let started = planner.start_task(StartTaskParams {
                        session_id: string(step, "sessionId"),
                        chat_id: owned("chatId"),
                        user_id: owned("userId"),
                        project_id: owned("projectId"),
                        task_description: text(step, "taskDescription"),
                        learning_pipeline: flag(step, "pipeline")
                            .then(|| sink.clone() as Rc<dyn sb_contracts::traits::LearningSink>),
                    });
                    out = match started {
                        Ok(()) => masked(planner.get_task_run_id()),
                        Err(e) => thrown(e),
                    };
                }
                "end" => {
                    let ended = planner.end_task(EndTaskParams {
                        success: flag(step, "success"),
                        final_output: opt_text(step, "finalOutput"),
                        had_errors: flag(step, "hadErrors"),
                        error_count: num(step, "errorCount"),
                        applied_instinct_ids: step.get("appliedInstinctIds").map(|_| {
                            texts(step, "appliedInstinctIds")
                                .iter()
                                .map(JsString::to_string_lossy)
                                .collect()
                        }),
                        suppress_trajectory_record: flag(step, "suppressTrajectoryRecord"),
                    });
                    if let Err(e) = ended {
                        out = thrown(e);
                    }
                }
                "error" => planner.record_error(text(step, "summary")),
                "window" => planner.reset_budget_window(),
                "reset" => planner.reset(),
                "tick" => sleep(num(step, "ms")).await,
                "replay" => {
                    let context: Option<TrajectoryReplayContext> =
                        step.get("context").and_then(replay_context_in);
                    planner.attach_replay_context(context.as_ref());
                }
                _ => planner.track_tool_call(
                    &string(step, "tool"),
                    flag(step, "isError"),
                    step.get("input").and_then(Value::as_object),
                    opt_text(step, "output").as_ref(),
                    None,
                ),
            }
            let started = planner
                .get_task_started_at()
                .map_or(Value::Null, |t| Value::Number(t - start));
            seen.push(Value::Array(vec![
                out,
                js(&planner.get_state_injection()),
                b(planner.is_active()),
                started,
                state_value(&planner.get_state()),
            ]));
        }
        let trajectory = planner
            .get_trajectory_steps()
            .iter()
            .map(|step| step_value(step, start))
            .collect();
        members([
            ("seen", Some(Value::Array(seen))),
            ("sunk", Some(Value::Array(sink.sunk.borrow().clone()))),
            ("trajectory", Some(Value::Array(trajectory))),
        ])
    })
}

fn recovery(input: &Value) -> Value {
    let input = input.clone();
    in_kernel(async move {
        let start = sb_rt::date_now();
        let plan = input.get("plan").unwrap();
        let log = Log::default();
        let engine = ErrorRecoveryEngine::new();
        if flag(plan, "learning") {
            let lessons = Rc::new(FakeLessons::new(plan, log.clone(), start));
            let config = plan.get("config").map(|c| {
                let resolve = c.get("resolve").cloned();
                let log = log.clone();
                ErrorRecoveryConfig {
                    enable_learning: c.get("enableLearning").and_then(Value::as_bool),
                    session_id: c.get("sessionId").map(|_| string(c, "sessionId")),
                    user_id: c.get("userId").map(|_| string(c, "userId")),
                    resolve_task_run_id: resolve.map(|resolve| {
                        Rc::new(move || {
                            log.push(s("resolve"));
                            resolve
                                .as_str()
                                .map(JsString::to_string_lossy)
                                .filter(|r| r != "throws")
                        }) as ResolveTaskRunId
                    }),
                }
            });
            engine.enable_learning(lessons, config).unwrap();
        }
        for step in items(&input, "steps") {
            match string(step, "do").as_str() {
                "flush" => {
                    engine.flush_learning().await;
                    // The caller's own `await` of an async function.
                    sb_rt::yield_now().await;
                    log.push(s("flushed"));
                }
                "tick" => sleep(num(step, "ms")).await,
                "analyze" => {
                    let result = ToolResult {
                        tool_call_id: "t".into(),
                        content: text(step, "content"),
                        is_error: Some(flag(step, "isError")),
                        metadata: None,
                    };
                    match engine.analyze(&string(step, "tool"), &result) {
                        Ok(analysis) => log.push(entry(
                            "analysis",
                            analysis.as_ref().map_or(Value::Null, analysis_value),
                        )),
                        Err(e) => log.push(entry("thrown", s(e.message))),
                    }
                }
                "resolve" => {
                    let report = resolution_in(step);
                    let done = engine.record_resolution(report).await;
                    sb_rt::yield_now().await;
                    match done {
                        Ok(()) => log.push(s("resolved")),
                        Err(e) => log.push(entry("thrown", s(e.message))),
                    }
                }
                _ => log.push(entry("enabled", b(engine.is_learning_enabled()))),
            }
        }
        engine.flush_learning().await;
        sb_rt::yield_now().await;
        log.push(s("end"));
        log.value()
    })
}

fn assert_file(path: &Path) {
    let report = sb_replay::assert_replay(path, |case| match run(case) {
        Ok(value) => Outcome::ok(value),
        Err(e) => e.into(),
    });
    assert!(report.total > 0);
}

#[test]
fn replays_the_recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-verify/W4-VER4");
    assert_file(&dir.join("cases.json"));
    // Cases of other seeds that once differed (recovery: the ticks of the learning chain).
    assert_file(&dir.join("regressions.json"));
    if sb_replay::exists(&dir.join("heldout.json")) {
        assert_file(&dir.join("heldout.json"));
    }
    if let Some(more) = std::env::var_os("SB_HELD_OUT") {
        assert_file(Path::new(&more));
    }
}
