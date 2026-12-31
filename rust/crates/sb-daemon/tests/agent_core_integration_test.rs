//! `agent-core-integration.test.ts`.
//!
//! `isTickInFlight`, `getDeferredCount` and `getRuntimeOverrides` are left out (W9-05); what they
//! showed is seen in the calls the loop goes on to make.

#![allow(clippy::unwrap_used)]

mod agent_core_support;

use std::rc::Rc;

use agent_core_support::rig::{
    Retriever, Rig, Setup, Source, advance_ms, block, obs, once, quiet, repeating, run,
};
use sb_contracts::daemon::daemon_events::{DaemonEvent, TriggerFiredEvent};
use sb_contracts::tasks::types::TaskStatus;
use sb_daemon::agent_core::agent_core_types::{ActionType, PartialAgentCoreConfig};
use sb_daemon::agent_core::observation_engine::ObservationEngine;
use sb_daemon::agent_core::observation_types::{AgentObservation, ObservationSource as S};
use sb_daemon::agent_core::observers::trigger_observer::{
    FiredMetadata, TriggerObserver, TriggerRegistryRef,
};
use sb_daemon::agent_core::reasoning_prompt::parse_reasoning_response;
use sb_js::JsString;
use sb_rt::{Bus, Task};

const EXECUTE: &str = r#"{"action":"execute","goal":"Fix build","reasoning":"broken"}"#;
const WAIT: &str = r#"{"action":"wait","reasoning":"noted"}"#;

fn build(priority: f64) -> Vec<AgentObservation> {
    vec![obs(S::Build, "Build failed", priority)]
}

fn mock(items: Vec<AgentObservation>, decision: &str) -> Rig {
    Rig::with(repeating(items), decision)
}

fn config(rig: Vec<Rc<Source>>, change: impl FnOnce(&mut PartialAgentCoreConfig)) -> Rig {
    let mut setup = Setup {
        sources: rig
            .into_iter()
            .map(|s| s as Rc<dyn sb_daemon::agent_core::observation_types::Observer>)
            .collect(),
        ..Setup::default()
    };
    change(&mut setup.config);
    Rig::new(setup)
}

fn retrieving(source: Rc<Source>, decision: &str, retriever: &Rc<Retriever>) -> Rig {
    let rig = Rig::new(Setup {
        sources: vec![source],
        retriever: Some(retriever.clone()),
        ..Setup::default()
    });
    rig.llm.says(decision);
    rig
}

fn submitted(rig: &Rig) -> (String, String, JsString, Option<String>, Option<String>) {
    rig.tasks.submits.borrow()[0].clone()
}

fn daemon_submit(goal: &str) -> (String, String, JsString, Option<String>, Option<String>) {
    (
        "agent-core".to_owned(),
        "daemon".to_owned(),
        goal.into(),
        Some("daemon".to_owned()),
        None,
    )
}

#[test]
fn full_tick_observe_orient_decide_act_execute() {
    run(async {
        let rig = mock(build(80.0), EXECUTE);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 1);
        assert_eq!(submitted(&rig), daemon_submit("Fix build"));
    });
}

#[test]
fn skips_tick_when_budget_floor_reached_pct_at_or_above_090() {
    run(async {
        let rig = mock(build(80.0), EXECUTE);
        rig.budget.pct.set(0.95);
        rig.tick().await;
        assert_eq!((rig.llm.calls(), rig.submits()), (0, 0));
    });
}

#[test]
fn skips_tick_within_rate_limiting_window() {
    run(async {
        let rig = config(vec![repeating(build(80.0))], |c| {
            c.min_reasoning_interval_ms = Some(60_000.0);
        });
        rig.llm.says(EXECUTE);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 0);
    });
}

#[test]
fn skips_tick_when_top_observation_priority_is_below_threshold() {
    run(async {
        let rig = mock(vec![obs(S::User, "Idle heartbeat", 10.0)], EXECUTE);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 0);
    });
}

#[test]
fn second_tick_returns_immediately_when_first_tick_is_in_flight() {
    run(async {
        // A second source would give the second tick something to reason about.
        let rig = mock(build(80.0), WAIT);
        let held = Task::pending();
        *rig.llm.held.borrow_mut() = Some(held.clone());
        let first = sb_rt::start(rig.core.tick());
        rig.engine.inject(obs(S::Git, "another thing", 80.0));
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 1);

        *rig.llm.held.borrow_mut() = None;
        held.settle(());
        first.await;
        // The flight is over: the next tick reasons again.
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 2);
    });
}

#[test]
fn action_execute_calls_submit() {
    run(async {
        let rig = mock(
            build(80.0),
            r#"{"action":"execute","goal":"Run tests","reasoning":"tests needed"}"#,
        );
        rig.tick().await;
        assert_eq!(submitted(&rig), daemon_submit("Run tests"));
    });
}

#[test]
fn action_wait_has_no_side_effects() {
    run(async {
        let rig = mock(
            build(80.0),
            r#"{"action":"wait","reasoning":"nothing urgent"}"#,
        );
        rig.tick().await;
        assert_eq!(
            (rig.llm.calls(), rig.submits(), rig.sent().len()),
            (1, 0, 0)
        );
    });
}

#[test]
fn action_notify_sends_on_the_operators_chat() {
    run(async {
        let rig = mock(
            build(80.0),
            r#"{"action":"notify","message":"Build is green","reasoning":"informing"}"#,
        );
        rig.core.on_user_activity(Some("op-chat"));
        rig.tick().await;
        assert_eq!(rig.sent(), [("op-chat".into(), "Build is green".into())]);
        assert_eq!(rig.submits(), 0);
    });
}

#[test]
fn action_escalate_sends_the_question_with_its_prefix_on_the_operators_chat() {
    run(async {
        let rig = mock(
            build(80.0),
            r#"{"action":"escalate","question":"Should I deploy?","reasoning":"need approval"}"#,
        );
        rig.core.on_user_activity(Some("op-chat"));
        rig.tick().await;
        assert_eq!(
            rig.sent(),
            [(
                "op-chat".into(),
                "[Agent needs input] Should I deploy?".into()
            )]
        );
        assert_eq!(rig.submits(), 0);
    });
}

fn suppressed(decision: &str) {
    let decision = decision.to_owned();
    run(async move {
        let rig = Rig::with(
            once(vec![obs(S::Git, "65 uncommitted change(s) detected", 80.0)]),
            &decision,
        );
        rig.tasks.foreground.set(1.0);
        rig.core.on_user_activity(Some("op-chat"));
        rig.tick().await;
        assert!(rig.sent().is_empty());
        assert_eq!(rig.submits(), 0);
        assert_eq!(rig.held_back(), ["git"]);
    });
}

#[test]
fn suppresses_notify_while_a_foreground_user_task_is_active_and_defers_the_observation() {
    suppressed(
        r#"{"action":"notify","message":"There are many local changes.","reasoning":"informing"}"#,
    );
}

#[test]
fn suppresses_escalate_while_a_foreground_user_task_is_active_and_defers_the_observation() {
    suppressed(
        r#"{"action":"escalate","question":"Should I review the diff now?","reasoning":"need approval"}"#,
    );
}

#[test]
fn instinct_insights_appear_in_the_prompt_passed_to_provider_chat() {
    run(async {
        let retriever = Rc::new(Retriever {
            insights: vec!["Always run lint before commit", "Prefer incremental builds"],
            ids: vec!["inst-1", "inst-2"],
            ..Retriever::default()
        });
        let rig = retrieving(repeating(build(80.0)), EXECUTE, &retriever);
        rig.tick().await;
        assert!(*retriever.asked.borrow() > 0);
        let prompt = rig.llm.prompt(0);
        for part in [
            "Always run lint before commit",
            "Prefer incremental builds",
            "Learned Patterns",
        ] {
            assert!(prompt.contains(part), "{part}");
        }
    });
}

#[test]
fn returns_without_calling_provider_when_observations_are_empty() {
    run(async {
        let rig = mock(Vec::new(), EXECUTE);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 0);
    });
}

#[test]
fn observation_engine_inject_adds_synthetic_observation_to_next_collect() {
    run(async {
        let engine = ObservationEngine::new();
        engine.register(repeating(Vec::new()));
        engine.inject(obs(S::TaskOutcome, "Agent task succeeded: Fix build", 40.0));
        let collected = engine.collect();
        assert_eq!(collected.len(), 1);
        assert_eq!(collected[0].source, S::TaskOutcome);
        assert!(collected[0].summary.to_string_lossy().contains("succeeded"));
        assert_eq!(engine.collect().len(), 0);
    });
}

fn outcome(decision: &str, ids: Vec<&'static str>, status: TaskStatus, records: Vec<(&str, bool)>) {
    let decision = decision.to_owned();
    let records: Vec<(String, bool)> = records.iter().map(|(i, s)| ((*i).to_owned(), *s)).collect();
    run(async move {
        let retriever = Rc::new(Retriever {
            insights: if ids.is_empty() {
                Vec::new()
            } else {
                vec!["Use staging first"]
            },
            ids,
            ..Retriever::default()
        });
        let rig = retrieving(once(build(80.0)), &decision, &retriever);
        rig.tick().await;
        assert_eq!(rig.submits(), 1);

        rig.tasks.set_status("task_1", status);
        rig.engine.inject(obs(S::Trigger, "Cron", 80.0));
        rig.llm.says(WAIT);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 2);
        assert_eq!(*retriever.recorded.borrow(), records);
    });
}

#[test]
fn check_completed_tasks_injects_outcome_observation_when_tracked_task_completes() {
    outcome(
        r#"{"action":"execute","goal":"Deploy feature","reasoning":"ready"}"#,
        vec!["inst-a", "inst-b"],
        TaskStatus::Completed,
        vec![("inst-a", true), ("inst-b", true)],
    );
}

#[test]
fn check_completed_tasks_records_failure_when_tracked_task_fails() {
    outcome(
        r#"{"action":"execute","goal":"Run tests","reasoning":"tests needed"}"#,
        vec!["inst-c"],
        TaskStatus::Failed,
        vec![("inst-c", false)],
    );
}

#[test]
fn does_not_call_record_outcome_when_no_instincts_were_matched() {
    outcome(
        r#"{"action":"execute","goal":"Cleanup","reasoning":"housekeeping"}"#,
        Vec::new(),
        TaskStatus::Completed,
        Vec::new(),
    );
}

#[test]
fn action_batch_submits_compound_goal_with_matched_observation_context() {
    run(async {
        let a = obs(S::Build, "Build failed in module A", 80.0);
        let b = obs(S::Test, "Tests failing in module A", 75.0);
        let decision = format!(
            r#"{{"action":"batch","batchObservationIds":["{}","{}"],"goal":"Fix module A build and tests","reasoning":"related issues"}}"#,
            a.id, b.id
        );
        let rig = mock(vec![a, b], &decision);
        rig.tick().await;
        assert_eq!(rig.submits(), 1);
        let goal = &rig.prompts_submitted()[0];
        for part in [
            "Fix module A build and tests",
            "Build failed in module A",
            "Tests failing in module A",
        ] {
            assert!(goal.contains(part), "{goal}");
        }
    });
}

fn two_modules() -> (AgentObservation, AgentObservation) {
    (
        obs(S::Build, "Broken module A", 80.0),
        obs(S::Build, "Broken module B", 79.0),
    )
}

#[test]
fn a_goal_for_one_failure_does_not_acknowledge_the_others() {
    run(async {
        let (a, b) = two_modules();
        let rig = Rig::with(
            once(vec![a, b]),
            r#"{"action":"execute","goal":"Fix module A","reasoning":"first"}"#,
        );
        rig.tick().await;
        assert_eq!(rig.held_back().len(), 2);
    });
}

#[test]
fn and_a_decision_that_names_its_observation_consumes_only_that_one() {
    run(async {
        let (a, b) = two_modules();
        let decision = format!(
            r#"{{"action":"execute","goal":"Fix module B","batchObservationIds":["{}"],"reasoning":"B first"}}"#,
            b.id
        );
        let rig = Rig::with(once(vec![a, b]), &decision);
        rig.tick().await;
        advance_ms(65 * 60_000);
        let left: Vec<String> = rig
            .engine
            .collect()
            .iter()
            .filter(|o| o.source == S::Build)
            .map(|o| o.summary.to_string_lossy())
            .collect();
        assert_eq!(left, ["Broken module A"]);
    });
}

#[test]
fn a_decision_that_cannot_be_carried_out_is_charged_not_celebrated() {
    run(async {
        // The original reads the private round counter; the charge shows as the loop giving up
        // on a provider that keeps answering this way.
        let rig = Rig::with(
            once(vec![obs(S::Build, "Broken module A", 80.0)]),
            r#"{"action":"execute","reasoning":"no goal"}"#,
        );
        for _ in 0..8 {
            rig.tick().await;
            advance_ms(2 * 60_000);
        }
        assert_eq!(rig.submits(), 0);
        assert!(rig.llm.calls() < 8, "{}", rig.llm.calls());
    });
}

#[test]
fn action_defer_defers_the_observation_and_it_re_appears_after_timeout() {
    run(async {
        let rig = Rig::with(
            once(vec![obs(S::Build, "Non-urgent build warning", 60.0)]),
            r#"{"action":"defer","deferMinutes":10,"reasoning":"not urgent now"}"#,
        );
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 1);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 1);
        advance_ms(10 * 60_000);
        rig.llm.says(r#"{"action":"wait","reasoning":"ok now"}"#);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 2);
        assert!(rig.llm.prompt(1).contains("Non-urgent build warning"));
        assert!(rig.held_back().is_empty());
    });
}

#[test]
fn action_adjust_changes_runtime_priority_threshold_and_reasoning_interval() {
    run(async {
        let rig = Rig::with(
            once(build(80.0)),
            r#"{"action":"adjust","adjustments":{"priorityThreshold":50,"reasoningIntervalMs":15000},"reasoning":"tuning parameters"}"#,
        );
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 1);
        rig.llm.says(WAIT);

        // The new threshold: 45 is over the configured 30 and under the model's 50.
        advance_ms(61_000);
        rig.engine.inject(obs(S::FileWatch, "a small thing", 45.0));
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 1);
        rig.engine.inject(obs(S::FileWatch, "a larger thing", 50.0));
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 2);

        // The new interval: nothing before 15 s have passed.
        advance_ms(14_999);
        rig.engine.inject(obs(S::Git, "something new", 80.0));
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 2);
        advance_ms(1);
        rig.engine.inject(obs(S::Git, "something else", 80.0));
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 3);
    });
}

#[test]
fn adjust_priority_threshold_100_is_capped_a_failed_task_outcome_still_reaches_the_llm() {
    run(async {
        let rig = Rig::with(
            once(build(80.0)),
            r#"{"action":"adjust","adjustments":{"priorityThreshold":100},"reasoning":"go quiet"}"#,
        );
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 1);
        rig.engine
            .inject(obs(S::TaskOutcome, "Agent task failed: Fix build", 80.0));
        rig.llm.says(WAIT);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 2);
    });
}

fn demoted_then_back(adjust: &str, source: S, summary: &str, priority: f64) {
    let adjust = adjust.to_owned();
    let summary = summary.to_owned();
    run(async move {
        let rig = Rig::with(once(build(80.0)), &adjust);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 1);
        rig.engine
            .register(once(vec![obs(source, &summary, priority)]));
        rig.llm.says(WAIT);
        rig.tick().await;
        assert_eq!(
            rig.llm.calls(),
            1,
            "not reasoned about while the override holds"
        );
        advance_ms(31 * 60_000);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 2);
        assert!(
            rig.llm.prompt(1).contains(&summary),
            "deferred, not destroyed"
        );
    });
}

#[test]
fn an_llm_raised_threshold_expires_and_the_actionable_batch_it_dropped_comes_back() {
    demoted_then_back(
        r#"{"action":"adjust","adjustments":{"priorityThreshold":100},"reasoning":"go quiet"}"#,
        S::Trigger,
        "Nightly cron fired: rebuild assets",
        60.0,
    );
}

#[test]
fn an_llm_set_negative_source_boost_expires_and_the_observation_it_demoted_comes_back() {
    demoted_then_back(
        r#"{"action":"adjust","adjustments":{"sourceBoost":{"source":"test","delta":-50}},"reasoning":"quiet tests"}"#,
        S::Test,
        "3 tests failed in BoardTests",
        55.0,
    );
}

#[test]
fn a_submitted_goal_that_matched_no_instinct_still_yields_a_task_outcome_observation_when_it_fails()
{
    run(async {
        let rig = Rig::with(once(build(80.0)), EXECUTE);
        rig.tick().await;
        assert_eq!(rig.submits(), 1);
        rig.tasks.set_status("task_1", TaskStatus::Failed);
        rig.llm.says(WAIT);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 2);
        assert!(rig.llm.prompt(1).contains("Agent task failed: Fix build"));
    });
}

#[test]
fn a_batch_goal_with_an_empty_instinct_match_is_followed_up_when_the_task_is_blocked() {
    run(async {
        let a = obs(S::Build, "Build failed", 80.0);
        let b = obs(S::Git, "3 uncommitted files", 30.0);
        let decision = format!(
            r#"{{"action":"batch","goal":"Fix and commit","batchObservationIds":["{}","{}"],"reasoning":"both"}}"#,
            a.id, b.id
        );
        let retriever = Rc::new(Retriever::default());
        let rig = retrieving(once(vec![a, b]), &decision, &retriever);
        rig.tick().await;
        assert_eq!(rig.submits(), 1);
        rig.tasks.set_status("task_1", TaskStatus::Blocked);
        rig.llm.says(WAIT);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 2);
        // The double titles the task with the goal's first 40 units.
        assert!(
            rig.llm
                .prompt(1)
                .contains("Agent task failed: Fix and commit")
        );
        assert!(retriever.recorded.borrow().is_empty());
    });
}

// ── A trigger fire is context, not a second task ───────────────────────────

struct Deploys;

impl TriggerRegistryRef for Deploys {
    fn metadata_of(&self, name: &str) -> Option<FiredMetadata> {
        (name == "deploy-ready").then(|| FiredMetadata {
            r#type: Some("deploy".into()),
            description: Some("Deployment readiness detection".into()),
        })
    }
}

struct Fired {
    rig: Rig,
    bus: Bus<DaemonEvent>,
}

impl Fired {
    fn new(extra: Vec<AgentObservation>, threshold: Option<f64>) -> Self {
        let bus = Bus::<DaemonEvent>::new(|_| {}, sb_rt::date_now);
        let mut setup = Setup {
            sources: vec![
                Rc::new(TriggerObserver::new(Rc::new(Deploys), bus.clone())),
                once(extra),
            ],
            ..Setup::default()
        };
        if threshold.is_some() {
            setup.config.min_observation_priority = threshold;
        }
        Self {
            rig: Rig::new(setup),
            bus,
        }
    }

    fn fire(&self, task_id: Option<&str>) {
        self.bus
            .emit(&DaemonEvent::DaemonTriggerFired(TriggerFiredEvent {
                trigger_name: "deploy-ready".to_owned(),
                task_id: task_id.map(str::to_owned),
                timestamp: sb_rt::date_now(),
            }));
    }

    /// Answers with `json`, `{source}` replaced by that source's id in the prompt.
    fn answers(&self, json: &str) {
        let json = json.to_owned();
        *self.rig.llm.answer.borrow_mut() = Some(Box::new(move |prompt| {
            let mut out = json.clone();
            for source in ["trigger", "build"] {
                let line = format!("- [{source}] (id: ");
                if let Some(rest) = prompt.lines().find_map(|l| l.strip_prefix(&line)) {
                    let id = rest.split(',').next().unwrap();
                    out = out.replace(&format!("{{{source}}}"), id);
                }
            }
            out
        }));
    }
}

fn failure() -> AgentObservation {
    obs(S::Build, "Build failed with 2 pending file(s)", 85.0)
}

/// Refused: nothing is submitted and only the build failure comes back.
fn refused(fired: &Fired) {
    assert_eq!(fired.rig.submits(), 0);
    let held: Vec<_> = fired
        .rig
        .held_back()
        .into_iter()
        .filter(|s| *s != "user")
        .collect();
    assert_eq!(held, ["build"]);
}

#[test]
fn an_approval_only_deploy_fire_answered_with_execute_submits_nothing() {
    run(async {
        let fired = Fired::new(Vec::new(), None);
        fired.answers(r#"{"action":"execute","goal":"Deploy the build that is ready","reasoning":"deployment readiness detected"}"#);
        fired.fire(None);
        fired.rig.tick().await;
        assert_eq!((fired.rig.llm.calls(), fired.rig.submits()), (1, 0));
    });
}

#[test]
fn a_fire_whose_task_is_already_running_named_by_execute_or_batch_submits_nothing() {
    for action in ["execute", "batch"] {
        run(async move {
            let fired = Fired::new(Vec::new(), None);
            fired.answers(&format!(
                r#"{{"action":"{action}","goal":"Run the nightly check","batchObservationIds":["{{trigger}}"],"reasoning":"it fired"}}"#
            ));
            fired.fire(Some("task_first01"));
            fired.rig.tick().await;
            assert_eq!(fired.rig.submits(), 0, "{action}");
        });
    }
}

#[test]
fn the_prompt_says_which_observation_is_informational_and_real_work_beside_a_fire_is_still_done() {
    run(async {
        let fired = Fired::new(vec![failure()], None);
        fired.answers(r#"{"action":"execute","goal":"Fix the build","batchObservationIds":["{build}"],"reasoning":"broken"}"#);
        fired.fire(Some("task_first01"));
        fired.rig.tick().await;
        let prompt = fired.rig.llm.prompt(0);
        let line = |start: &str| {
            prompt
                .lines()
                .find(|l| l.starts_with(start))
                .unwrap()
                .to_owned()
        };
        assert!(line("- [trigger]").contains("informational"));
        assert!(!line("- [build]").contains("informational"));
        assert_eq!(fired.rig.prompts_submitted(), ["Fix the build"]);
    });
}

#[test]
fn but_a_goal_naming_only_the_fire_is_refused_and_the_failure_beside_it_comes_back() {
    run(async {
        let fired = Fired::new(vec![failure()], None);
        fired.answers(r#"{"action":"execute","goal":"Deploy now","batchObservationIds":["{trigger}"],"reasoning":"ready"}"#);
        fired.fire(None);
        fired.rig.tick().await;
        refused(&fired);
    });
}

#[test]
fn a_goal_that_names_nothing_in_a_batch_holding_a_fire_and_a_real_failure_is_refused() {
    for answer in [
        r#"{"action":"execute","goal":"Deploy now","reasoning":"ready"}"#,
        r#"{"action":"execute","goal":"Deploy now","batchObservationIds":["obs-not-in-this-batch"],"reasoning":"ready"}"#,
        r#"{"action":"batch","goal":"Deploy now","batchObservationIds":["obs-not-in-this-batch"],"reasoning":"ready"}"#,
    ] {
        run(async move {
            let fired = Fired::new(vec![failure()], None);
            fired.answers(answer);
            fired.fire(None);
            fired.rig.tick().await;
            refused(&fired);
        });
    }
}

#[test]
fn and_still_refused_when_the_fire_scores_under_the_threshold() {
    let ways: [(Option<f64>, Option<&str>); 3] = [
        (Some(70.0), None),
        (None, Some(r#"{"priorityThreshold":75}"#)),
        (
            None,
            Some(r#"{"sourceBoost":{"source":"trigger","delta":-40}}"#),
        ),
    ];
    for (threshold, adjust) in ways {
        run(async move {
            let warmup = adjust
                .map(|_| vec![obs(S::Git, "3 uncommitted change(s)", 50.0)])
                .unwrap_or_default();
            let fired = Fired::new(warmup, threshold);
            if let Some(adjust) = adjust {
                fired.answers(&format!(
                    r#"{{"action":"adjust","adjustments":{adjust},"reasoning":"tune"}}"#
                ));
                fired.rig.tick().await;
            }
            fired.answers(r#"{"action":"execute","goal":"Deploy now","reasoning":"ready"}"#);
            fired.rig.engine.inject(failure());
            fired.fire(None);
            let before = fired.rig.llm.calls();
            fired.rig.tick().await;
            assert_eq!(fired.rig.llm.calls(), before + 1);
            refused(&fired);
        });
    }
}

#[test]
fn naming_only_ids_outside_the_batch_answers_nothing_in_it() {
    for action in ["execute", "batch"] {
        run(async move {
            let rig = Rig::with(
                once(vec![failure()]),
                &format!(
                    r#"{{"action":"{action}","goal":"Fix the build","batchObservationIds":["obs-not-in-this-batch"],"reasoning":"broken"}}"#
                ),
            );
            rig.tick().await;
            assert_eq!(rig.submits(), 0, "{action}");
            assert_eq!(rig.held_back(), ["build"]);
        });
    }
}

#[test]
fn beside_even_a_quiet_informational_report_a_goal_names_what_it_answers_or_waits_one_round() {
    let idle = || quiet(obs(S::User, "User has been idle for 20 minutes", 10.0));
    run(async move {
        // Named: submitted at once, and the report is not requeued.
        let failed = failure();
        let decision = format!(
            r#"{{"action":"execute","goal":"Fix the build","batchObservationIds":["{}"],"reasoning":"broken"}}"#,
            failed.id
        );
        let rig = Rig::with(once(vec![failed, idle()]), &decision);
        rig.tick().await;
        assert_eq!(rig.prompts_submitted(), ["Fix the build"]);
        assert!(rig.held_back().is_empty());
    });
    run(async move {
        // Unnamed: refused, and the failure comes back alone a minute later.
        let rig = Rig::with(
            once(vec![failure(), idle()]),
            r#"{"action":"execute","goal":"Fix the build","reasoning":"broken"}"#,
        );
        rig.tick().await;
        assert_eq!(rig.submits(), 0);
        advance_ms(61_000);
        rig.tick().await;
        assert_eq!(rig.prompts_submitted(), ["Fix the build"]);
        assert!(
            !rig.llm
                .prompt(1)
                .lines()
                .any(|l| l.starts_with("- [user] (id: "))
        );
    });
}

// ── parseReasoningResponse ─────────────────────────────────────────────────

fn parsed(text: &str) -> sb_daemon::agent_core::agent_core_types::ActionDecision {
    parse_reasoning_response(Some(&JsString::from(text)))
}

#[test]
fn parses_valid_json_block_with_execute_action() {
    let d = parsed(&block(
        r#"{"action":"execute","goal":"Fix tests","reasoning":"tests failing"}"#,
    ));
    assert_eq!(d.action, ActionType::Execute);
    assert_eq!(d.goal.unwrap().to_string_lossy(), "Fix tests");
    assert_eq!(d.reasoning.to_string_lossy(), "tests failing");
}

#[test]
fn returns_wait_on_malformed_json() {
    assert_eq!(parsed(&block("{action: broken}")).action, ActionType::Wait);
}

#[test]
fn returns_wait_on_null_input() {
    assert_eq!(parse_reasoning_response(None).action, ActionType::Wait);
}

#[test]
fn returns_wait_on_empty_string() {
    assert_eq!(parsed("").action, ActionType::Wait);
}

#[test]
fn returns_wait_on_unknown_action_type() {
    assert_eq!(
        parsed(r#"{"action":"explode","reasoning":"boom"}"#).action,
        ActionType::Wait
    );
}

#[test]
fn parses_bare_json_no_code_fence() {
    let d = parsed(r#"{"action":"notify","message":"hello","reasoning":"greet"}"#);
    assert_eq!(d.action, ActionType::Notify);
    assert_eq!(d.message.unwrap().to_string_lossy(), "hello");
}
