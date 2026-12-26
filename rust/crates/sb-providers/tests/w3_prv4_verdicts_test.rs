//! `selection/model-verdicts.test.ts`. What `runEvidence` (`selection/run-evidence.ts`, a later
//! unit) shows for each run is recorded from the original
//! (`fixtures/sb-providers/W3-PRV4/record-run-evidence.ts`); the record builders of `orchestrator-phase-telemetry.ts` (a later unit)
//! are stood in by what they do with these inputs.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod common;
#[path = "common/w3_prv4_selection.rs"]
mod selection;

use std::cell::Cell;
use std::future::Future;
use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTrace, ExecutionTraceSource, PhaseOutcome,
    PhaseOutcomeStatus, PhaseOutcomeTelemetry, TaskClassification, TaskComplexity, TaskCriticality,
    TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::ProviderServedBy;
use sb_contracts::agents::providers::selection::run_evidence::{RunChanged, RunEvidence};
use sb_js::json::{self, Value};
use sb_providers::agents::orchestrator_phase_telemetry::resolve_served_identity;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_identity::is_chain_name;
use sb_providers::agents::providers::selection::model_roster::DAY_MS;
use sb_providers::agents::providers::selection::model_verdicts::*;
use selection::{logger, roster};

fn isolated<F: Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
    common::isolated(|| {
        logger();
        test()
    });
}

#[derive(Clone, Default)]
struct Turn {
    run: Option<&'static str>,
    status: Option<PhaseOutcomeStatus>,
    source: Option<ExecutionTraceSource>,
    phase: Option<ExecutionPhase>,
    role: Option<ExecutionRole>,
    seat: Option<&'static str>,
    model: Option<&'static str>,
    /// The object the assignment holds: a bare seat unless it is a chain.
    holder: Option<&'static str>,
    served_by: Option<(&'static str, Option<&'static str>)>,
    output_tokens: f64,
}

const TASK: TaskClassification = TaskClassification {
    r#type: TaskType::CodeGeneration,
    complexity: TaskComplexity::Moderate,
    criticality: TaskCriticality::Medium,
};

struct Setup {
    now: Rc<Cell<f64>>,
    verdicts: ModelVerdicts,
}

fn setup() -> Setup {
    let now = Rc::new(Cell::new(100.0 * DAY_MS));
    let clock = now.clone();
    let verdicts = ModelVerdicts::new(
        roster(),
        Box::new(|seat| ["alpha", "beta", "claude"].contains(&seat)),
        Rc::new(move || clock.get()),
    );
    Setup { now, verdicts }
}

/// Who `buildExecutionTraceRecord` says did a turn.
struct Attributed {
    provider: String,
    model: Option<String>,
    unconfirmed: Option<bool>,
}

fn attributed(turn: &Turn) -> Attributed {
    let served = turn.served_by.map(|(provider, model)| ProviderServedBy {
        provider: provider.to_owned(),
        model: model.map(str::to_owned),
    });
    let holder = turn.holder.unwrap_or("Alpha (display label)");
    let (provider, model) = resolve_served_identity(
        turn.seat.unwrap_or("alpha"),
        Some(turn.model.unwrap_or("large-1")),
        served.as_ref(),
    );
    let unnamed = served.and_then(|s| s.model).is_none();
    Attributed {
        provider,
        model,
        unconfirmed: (unnamed && is_chain_name(Some(holder))).then_some(true),
    }
}

impl Setup {
    fn outcome(&self, turn: Turn) {
        let who = attributed(&turn);
        let outcome = PhaseOutcome {
            provider: who.provider,
            model: who.model,
            model_unconfirmed: who.unconfirmed,
            role: turn.role.unwrap_or(ExecutionRole::Executor),
            phase: turn.phase.unwrap_or(ExecutionPhase::Executing),
            source: turn
                .source
                .unwrap_or(ExecutionTraceSource::SupervisorStrategy),
            status: turn.status.unwrap_or(PhaseOutcomeStatus::Approved),
            reason: "r".into(),
            task: TASK,
            timestamp: self.now.get(),
            identity_key: Some("owner".to_owned()),
            chat_id: None,
            task_run_id: Some(turn.run.unwrap_or("run-1").to_owned()),
            telemetry: (turn.output_tokens > 0.0).then(|| PhaseOutcomeTelemetry {
                input_tokens: Some(1.0),
                output_tokens: Some(turn.output_tokens),
                ..PhaseOutcomeTelemetry::default()
            }),
            awaits_owner: None,
        };
        self.verdicts.note_outcome(&outcome).unwrap();
    }

    fn trace(&self, turn: Turn) {
        let who = attributed(&turn);
        self.verdicts.note_trace(&ExecutionTrace {
            provider: who.provider,
            model: who.model,
            model_unconfirmed: who.unconfirmed,
            role: turn.role.unwrap_or(ExecutionRole::Executor),
            phase: turn.phase.unwrap_or(ExecutionPhase::Executing),
            source: turn
                .source
                .unwrap_or(ExecutionTraceSource::SupervisorStrategy),
            reason: "r".to_owned(),
            task: TASK,
            timestamp: self.now.get(),
            identity_key: Some("owner".to_owned()),
            chat_id: None,
            task_run_id: Some(turn.run.unwrap_or("run-1").to_owned()),
        });
    }

    /// `(seat:model, implementation, pooled)`, each count as `(successes, n)`.
    fn counts(&self) -> Vec<Count> {
        self.verdicts
            .records()
            .unwrap()
            .iter()
            .map(|record| {
                (
                    format!("{}:{}", record.seat, record.model),
                    record.kind("implementation").map(|v| (v.successes, v.n)),
                    (record.pooled.successes, record.pooled.n),
                )
            })
            .collect()
    }

    fn verify(&self, run: &str, success: bool) {
        self.verdicts.note_verification(run, success).unwrap();
    }
}

type Count = (String, Option<(f64, f64)>, (f64, f64));

fn one(successes: f64, n: f64) -> Vec<Count> {
    one_of(successes, n, "alpha:large-1")
}

fn one_of(successes: f64, n: f64, model: &str) -> Vec<Count> {
    vec![(model.to_owned(), Some((successes, n)), (successes, n))]
}

fn run(run: &'static str) -> Turn {
    Turn {
        run: Some(run),
        ..Turn::default()
    }
}

fn status(status: PhaseOutcomeStatus) -> Turn {
    Turn {
        status: Some(status),
        ..Turn::default()
    }
}

// ── what counts as a verdict ────────────────────────────────────────────────

#[test]
fn a_review_source_changes_no_count_the_pooled_one_included() {
    isolated(|| async {
        use ExecutionPhase as P;
        use ExecutionTraceSource as S;
        for (source, phase) in [
            (S::ShellReview, P::ShellReview),
            (S::VisibilityReview, P::VisibilityReview),
            (S::ClarificationReview, P::ClarificationReview),
            (S::CompletionReview, P::CompletionReview),
            (S::ConsensusReview, P::ConsensusReview),
        ] {
            let setup = setup();
            setup.outcome(run("seed"));

            for (id, verdict) in [
                ("r-approved", PhaseOutcomeStatus::Approved),
                ("r-blocked", PhaseOutcomeStatus::Blocked),
                ("r-replanned", PhaseOutcomeStatus::Replanned),
                ("r-failed", PhaseOutcomeStatus::Failed),
            ] {
                setup.outcome(Turn {
                    source: Some(source),
                    phase: Some(phase),
                    role: Some(ExecutionRole::Reviewer),
                    status: Some(verdict),
                    output_tokens: 5.0,
                    ..run(id)
                });
            }

            assert_eq!(setup.counts(), one(1.0, 1.0), "{source:?}");
        }
    });
}

#[test]
fn a_reviewers_status_on_a_work_source_or_a_review_phase_with_no_source_is_still_not_work() {
    isolated(|| async {
        let setup = setup();

        setup.outcome(Turn {
            role: Some(ExecutionRole::Reviewer),
            ..status(PhaseOutcomeStatus::Blocked)
        });
        setup.outcome(Turn {
            phase: Some(ExecutionPhase::CompletionReview),
            ..status(PhaseOutcomeStatus::Blocked)
        });

        assert_eq!(setup.counts(), Vec::<Count>::new());
    });
}

#[test]
fn counts_a_run_with_several_replans_once_by_its_last_verdict() {
    isolated(|| async {
        let setup = setup();

        setup.outcome(status(PhaseOutcomeStatus::Replanned));
        setup.outcome(status(PhaseOutcomeStatus::Replanned));
        setup.outcome(status(PhaseOutcomeStatus::Continued));
        assert_eq!(setup.counts(), one(0.0, 1.0));

        setup.outcome(status(PhaseOutcomeStatus::Approved));
        setup.outcome(status(PhaseOutcomeStatus::Continued));
        assert_eq!(setup.counts(), one(1.0, 1.0));
    });
}

#[test]
fn records_nothing_when_the_synthesis_call_failed_and_a_failure_when_nothing_usable_was_answered() {
    isolated(|| async {
        let setup = setup();
        let synthesis = |id| Turn {
            source: Some(ExecutionTraceSource::Synthesis),
            phase: Some(ExecutionPhase::Synthesis),
            role: Some(ExecutionRole::Synthesizer),
            status: Some(PhaseOutcomeStatus::Failed),
            ..run(id)
        };

        setup.outcome(synthesis("outage"));
        assert_eq!(setup.counts(), Vec::<Count>::new());

        setup.outcome(Turn {
            output_tokens: 5.0,
            ..synthesis("empty")
        });
        assert_eq!(setup.counts(), one(0.0, 1.0));
    });
}

#[test]
fn records_a_failure_when_a_workers_own_answer_says_the_work_did_not_succeed() {
    isolated(|| async {
        let setup = setup();

        setup.outcome(Turn {
            status: Some(PhaseOutcomeStatus::Failed),
            ..run("gave-up")
        });

        assert_eq!(setup.counts(), one(0.0, 1.0));
    });
}

#[test]
fn names_the_member_that_served_a_chain_that_named_none_records_nothing() {
    isolated(|| async {
        let setup = setup();

        setup.outcome(Turn {
            holder: Some("chain(alpha)"),
            ..run("a")
        });
        setup.outcome(Turn {
            holder: Some("chain(alpha→beta)"),
            served_by: Some(("beta", None)),
            ..run("b")
        });
        assert_eq!(setup.counts(), Vec::<Count>::new());

        setup.outcome(Turn {
            holder: Some("chain(alpha→beta)"),
            served_by: Some(("beta", Some("small-1"))),
            ..run("c")
        });
        assert_eq!(setup.counts(), one_of(1.0, 1.0, "beta:small-1"));
    });
}

#[test]
fn files_a_member_named_anthropic_under_the_claude_seat() {
    isolated(|| async {
        let setup = setup();

        setup.outcome(Turn {
            served_by: Some(("anthropic", Some("small-1"))),
            ..Turn::default()
        });

        assert_eq!(setup.counts(), one_of(1.0, 1.0, "claude:small-1"));
    });
}

#[test]
fn records_nothing_for_a_name_that_is_no_configured_seat() {
    isolated(|| async {
        let setup = setup();

        for seat in ["Alpha (display label)", "chain(alpha)"] {
            setup.outcome(Turn {
                seat: Some(seat),
                ..Turn::default()
            });
        }

        assert_eq!(setup.counts(), Vec::<Count>::new());
    });
}

// ── labels ──────────────────────────────────────────────────────────────────

fn verdicts(successes: usize, failures: usize) -> Vec<bool> {
    [vec![true; successes], vec![false; failures]].concat()
}

#[test]
fn leaves_anything_under_five_verdicts_unproven() {
    for (s, f) in [(1, 0), (0, 1), (4, 0), (0, 4)] {
        assert_eq!(record_of(verdicts(s, f)).label, VerdictLabel::Unproven);
    }
}

#[test]
fn grades_from_the_score_with_its_prior() {
    let strong = record_of(verdicts(5, 0));
    assert_eq!(
        (strong.n, strong.score, strong.label),
        (5.0, 7.0 / 9.0, VerdictLabel::Strong)
    );
    assert_eq!(record_of(verdicts(4, 1)).label, VerdictLabel::Good);
    assert_eq!(record_of(verdicts(3, 2)).label, VerdictLabel::Mixed);
    assert_eq!(record_of(verdicts(1, 4)).label, VerdictLabel::Weak);
}

#[test]
fn counts_at_most_the_newest_thirty() {
    let record = record_of([verdicts(30, 0), verdicts(0, 30)].concat());
    assert_eq!((record.n, record.successes), (30.0, 30.0));
}

#[test]
fn drops_verdicts_older_than_thirty_days() {
    isolated(|| async {
        let setup = setup();
        setup.outcome(Turn {
            status: Some(PhaseOutcomeStatus::Blocked),
            ..run("old")
        });
        setup.now.set(setup.now.get() + 29.0 * DAY_MS);
        setup.outcome(run("new"));
        assert_eq!(setup.counts(), one(1.0, 2.0));

        setup.now.set(setup.now.get() + 2.0 * DAY_MS);
        assert_eq!(setup.counts(), one(1.0, 1.0));
    });
}

// ── a verification of a run's work ──────────────────────────────────────────

#[test]
fn replaces_the_workers_own_verdict_for_the_model_that_served_its_last_call() {
    isolated(|| async {
        let setup = setup();
        setup.trace(Turn::default());
        setup.outcome(Turn::default());
        setup.trace(Turn {
            source: Some(ExecutionTraceSource::Synthesis),
            phase: Some(ExecutionPhase::Synthesis),
            role: Some(ExecutionRole::Synthesizer),
            model: Some("writer-1"),
            ..Turn::default()
        });
        setup.trace(Turn {
            source: Some(ExecutionTraceSource::ShellReview),
            phase: Some(ExecutionPhase::ShellReview),
            role: Some(ExecutionRole::Reviewer),
            model: Some("judge-1"),
            ..Turn::default()
        });

        setup.verify("run-1", false);

        assert_eq!(setup.counts(), one(0.0, 1.0));
    });
}

#[test]
fn files_a_run_whose_worker_said_nothing_that_counts() {
    isolated(|| async {
        let setup = setup();
        setup.trace(Turn::default());

        setup.verify("run-1", true);

        assert_eq!(setup.counts(), one(1.0, 1.0));
    });
}

#[test]
fn records_nothing_when_who_did_the_work_is_not_known() {
    isolated(|| async {
        let setup = setup();
        setup.trace(Turn::default());
        setup.trace(Turn {
            holder: Some("chain(alpha)"),
            ..Turn::default()
        });

        setup.verify("run-1", true);
        setup.verify("run-unseen", true);

        assert_eq!(setup.counts(), Vec::<Count>::new());
    });
}

// ── a run that was chosen for ───────────────────────────────────────────────

#[test]
fn files_its_verdicts_under_the_kind_it_was_chosen_for_not_the_one_its_prompt_reads_as() {
    isolated(|| async {
        let setup = setup();
        setup
            .verdicts
            .note_run_kind("run-1", WorkloadType::Analysis);

        setup.trace(Turn::default());
        setup.outcome(Turn::default());
        setup.verify("run-1", false);

        let records = setup.verdicts.records().unwrap();
        let kinds: Vec<&str> = records[0].kinds.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(kinds, ["analysis"]);
        let analysis = records[0].kind("analysis").unwrap();
        assert_eq!((analysis.successes, analysis.n), (0.0, 1.0));
    });
}

// ── a reported success is held against what the run showed ──────────────────

/// What the original showed for this run.
fn read_with(report: &str, tools: &[(&str, bool)], files: &[&str]) -> RunEvidence {
    static RECORDED: &str =
        include_str!("../../../fixtures/sb-providers/W3-PRV4/run-evidence.json");
    let tools = tools
        .iter()
        .map(|(tool, success)| Value::Array(vec![Value::from(*tool), Value::Bool(*success)]))
        .collect();
    let files = files.iter().map(|file| Value::from(*file)).collect();
    let (report, tools, files) = (
        Value::from(report),
        Value::Array(tools),
        Value::Array(files),
    );
    let recorded = json::parse(RECORDED).unwrap();
    let run = recorded
        .as_array()
        .unwrap()
        .iter()
        .find(|run| {
            run.get("report") == Some(&report)
                && run.get("tools") == Some(&tools)
                && run.get("files") == Some(&files)
        })
        .unwrap_or_else(|| panic!("not recorded: {report:?}"));
    let evidence = run.get("evidence").unwrap();
    let flag = |name| evidence.get(name) == Some(&Value::Bool(true));
    let changed = evidence
        .get("changed")
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy();
    RunEvidence {
        admits: flag("admits"),
        undone: flag("undone"),
        changed: match changed.as_str() {
            "yes" => RunChanged::Yes,
            "no" => RunChanged::No,
            "unknown" => RunChanged::Unknown,
            other => panic!("{other}"),
        },
        claims: flag("claims"),
    }
}

fn read(report: &str, tools: &[&str], files: &[&str]) -> RunEvidence {
    let tools: Vec<(&str, bool)> = tools.iter().map(|t| (*t, true)).collect();
    read_with(report, &tools, files)
}

fn judged(report: &str, tools: &[&str], files: &[&str]) -> Option<bool> {
    judged_success("implementation", Some(&read(report, tools, files)))
}

fn judged_as(kind: &str, report: &str) -> Option<bool> {
    judged_success(kind, Some(&read(report, &[], &[])))
}

#[test]
fn an_answer_that_admits_it_is_a_failure_whatever_kind_of_work() {
    for report in [
        "I was unable to complete the task. No files were created.",
        "I could not finish this; I am still blocked. Nothing was written.",
        "Unable to implement the counter.",
        "Sayacı tamamlayamadım.",
    ] {
        assert_eq!(judged(report, &[], &[]), Some(false), "{report}");
        assert_eq!(judged_as("planning", report), Some(false), "{report}");
    }
}

#[test]
fn an_admission_beside_a_change_and_other_work_reported_done_is_not_one() {
    assert_eq!(
        judged(
            "Added the counter. I could not complete the optional chart.",
            &[],
            &["counter.ts"]
        ),
        Some(true)
    );
}

#[test]
fn an_explanation_that_says_what_cannot_be_done_admits_nothing() {
    let report = "We cannot call this from a worker thread, so the value is cached.";
    assert!(!read(report, &[], &[]).admits);
}

#[test]
fn work_claimed_as_its_own_with_nothing_changed_is_a_failure() {
    for report in [
        "I created the lamp counter.",
        "Implemented the counter.",
        "- Added the counter.",
        "Done.",
        "Sayacı ekledim.",
    ] {
        assert_eq!(judged(report, &["file_read"], &[]), Some(false), "{report}");
    }
}

#[test]
fn an_answer_about_the_project_claims_nothing() {
    for report in [
        "It works by summing the lamp hours of each bed.",
        "It crashes because someone deleted the handler.",
        "You can use a dictionary; this was removed in version 2.",
    ] {
        assert_eq!(judged(report, &["file_read"], &[]), None, "{report}");
        assert_eq!(judged_as("debugging", report), None, "{report}");
    }
}

#[test]
fn what_stands_undone_fails_work_that_should_change_something_not_a_finding_that_says_so() {
    let report = "The save bug is still not fixed upstream.";
    assert_eq!(judged(report, &[], &[]), Some(false));
    assert_eq!(judged_as("analysis", report), Some(true));
}

#[test]
fn no_success_is_counted_on_a_say_so_alone_and_code_in_the_answer_is_not_nothing() {
    let total = "The lamp counter total is ready.";
    assert_eq!(judged(total, &["file_read"], &[]), None);
    assert_eq!(
        judged("I wrote it:\n```ts\nconst total = 4;\n```", &[], &[]),
        None
    );
    assert_eq!(
        judged(
            "The counter keeps its total in memory, one per lamp.",
            &[],
            &[]
        ),
        None
    );
    assert_eq!(judged_as("analysis", total), Some(true));
}

#[test]
fn counts_a_change_and_counts_nothing_when_a_shell_or_engine_tool_may_have_made_one() {
    let total = "The lamp counter total is ready.";
    assert_eq!(judged(total, &["file_write"], &[]), Some(true));
    assert_eq!(judged(total, &[], &["counter.ts"]), Some(true));
    assert_eq!(judged(total, &["shell_exec"], &[]), None);
    assert_eq!(judged(total, &["unity_create_scene"], &[]), None);
    assert_eq!(
        read_with("Done.", &[("file_write", false)], &[]).changed,
        RunChanged::No
    );
}

// Work that succeeded, in reports that also name something that did not.
#[test]
fn a_step_given_up_on_the_way_does_not_fail_a_run_that_changed_something() {
    isolated(|| async {
        for report in [
            "Scoring now increments when a lamp is lit. Tests pass (12/12). I couldn't do the on-device playtest from here.",
            "Skor sistemi eklendi, derleme ve testler geçiyor. Cihazda test yapamadım.",
            "I couldn't fix it by changing the prefab, so the spawn logic moved into LevelService. Tests are green.",
            "Başta hatayı çözemedim; sonra asıl neden bulundu ve düzeltildi. Testler geçiyor.",
        ] {
            assert_ne!(
                judged(report, &[], &["counter.ts"]),
                Some(false),
                "{report}"
            );
            let setup = setup();
            setup.trace(Turn::default());
            setup.outcome(Turn::default());
            setup
                .verdicts
                .note_run_result("run-1", read(report, &[], &["counter.ts"]))
                .unwrap();
            setup.verify("run-1", true);
            assert_eq!(setup.counts(), one(1.0, 1.0), "{report}");
        }
    });
}

#[test]
fn a_finding_that_quotes_or_describes_a_failure_is_an_answer() {
    for (kind, report) in [
        (
            "analysis",
            "The console shows one error: Unable to resolve reference 'Harbor.Core'. It happens because the assembly is missing.",
        ),
        (
            "analysis",
            "Root cause: the importer logs \"Error: unable to complete the request\" when the file is locked.",
        ),
        (
            "analysis",
            "Özet: sayaç toplamı bellekte tutuyor. Cihazda deneme yapamadım, kaynaktan okudum.",
        ),
        (
            "review",
            "The change is sound. The task is blocked on the main thread only while the save file is read, which is acceptable.",
        ),
    ] {
        assert_eq!(judged_as(kind, report), Some(true), "({kind}): {report}");
    }
}

#[test]
fn a_change_that_leaves_the_bug_standing_is_still_a_failure() {
    for report in [
        "I changed the counter, but the crash still could not be fixed.",
        "I was unable to fix the crash.",
    ] {
        assert_eq!(
            judged(report, &[], &["counter.ts"]),
            Some(false),
            "{report}"
        );
    }
}

fn nothing() -> RunEvidence {
    read("I created the lamp counter total.", &[], &[])
}

fn silent() -> RunEvidence {
    read("The counter keeps its total in memory.", &[], &[])
}

#[test]
fn takes_back_a_success_filed_before_the_run_finished_or_one_filed_after_it() {
    isolated(|| async {
        let setup = setup();
        setup.trace(Turn::default());
        setup.outcome(Turn::default());
        setup.verdicts.note_run_result("run-1", nothing()).unwrap();
        assert_eq!(setup.counts(), one(0.0, 1.0));

        setup.verdicts.note_run_result("run-2", nothing()).unwrap();
        setup.outcome(run("run-2"));
        assert_eq!(setup.counts(), one(0.0, 2.0));
    });
}

#[test]
fn drops_a_success_the_run_can_neither_show_nor_deny_and_takes_a_verifiers_word_for_it() {
    isolated(|| async {
        let setup = setup();
        setup.trace(Turn::default());
        setup.outcome(Turn::default());
        setup.verdicts.note_run_result("run-1", silent()).unwrap();
        assert_eq!(setup.counts(), Vec::<Count>::new());

        setup.verify("run-1", true);
        assert_eq!(setup.counts(), one(1.0, 1.0));
    });
}

#[test]
fn a_verifiers_pass_does_not_stand_over_a_run_that_claims_work_it_never_did() {
    isolated(|| async {
        let setup = setup();
        setup.trace(Turn::default());
        setup.verdicts.note_run_result("run-1", nothing()).unwrap();
        setup.verify("run-1", true);
        assert_eq!(setup.counts(), one(0.0, 1.0));
    });
}
