//! `src/agents/autonomy/control-loop-tracker.test.ts`.

#![allow(clippy::unwrap_used)]

mod review_common;

use std::cell::Cell;
use std::rc::Rc;

use review_common::{agent_state, js, review_task, verification};
use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskCriticality};
use sb_verify::agents::autonomy::constants::{StallClass, stall_class_of};
use sb_verify::agents::autonomy::control_loop_tracker::*;
use sb_verify::agents::autonomy::verifier_pipeline::*;

const CLARIFY: ControlLoopGateKind = ControlLoopGateKind::ClarificationInternalContinue;
const VISIBILITY: ControlLoopGateKind = ControlLoopGateKind::VisibilityInternalContinue;
const REFLECT: ControlLoopGateKind = ControlLoopGateKind::ReflectionContinue;
const VERIFY: ControlLoopGateKind = ControlLoopGateKind::VerifierContinue;
const REPLAN: ControlLoopGateKind = ControlLoopGateKind::VerifierReplan;

const THRESHOLD: u32 = ControlLoopTracker::READ_ONLY_STALL_THRESHOLD;
const LIMIT: u32 = ControlLoopTracker::READ_ONLY_STREAK_LIMIT;

fn gated(
    tracker: &mut ControlLoopTracker,
    kind: ControlLoopGateKind,
    reason: &str,
    gate: Option<&str>,
    iteration: u32,
) -> Option<ControlLoopTrigger> {
    tracker
        .record_gate(ControlLoopGateEvent {
            kind,
            reason: Some(js(reason)),
            gate: gate.map(js),
            iteration: f64::from(iteration),
        })
        .unwrap()
}

fn record(
    tracker: &mut ControlLoopTracker,
    kind: ControlLoopGateKind,
    reason: &str,
    iteration: u32,
) -> Option<ControlLoopTrigger> {
    gated(tracker, kind, reason, None, iteration)
}

fn why(trigger: &Option<ControlLoopTrigger>) -> Option<&str> {
    trigger.as_ref().map(|t| t.reason.as_str())
}

fn fingerprint(trigger: &Option<ControlLoopTrigger>) -> Option<&str> {
    trigger.as_ref().map(|t| t.fingerprint.as_str())
}

fn run(tracker: &mut ControlLoopTracker, tool: &str) {
    tracker.mark_tool_execution(Some(tool), None, None);
}

fn exec(tracker: &mut ControlLoopTracker, tool: &str, call: &str) {
    tracker.mark_tool_execution(Some(tool), Some(&js(call)), None);
}

fn polled(tracker: &mut ControlLoopTracker, tool: &str, call: &str, result: &str) {
    tracker.mark_tool_execution(Some(tool), Some(&js(call)), Some(&js(result)));
}

fn config() -> ControlLoopConfig {
    ControlLoopConfig::default()
}

/// `{ staleAnalysisThreshold: 100 }`.
fn calm() -> ControlLoopTracker {
    ControlLoopTracker::new(ControlLoopConfig {
        stale_analysis_threshold: Some(100.0),
        ..config()
    })
}

/// A calm tracker on a clock the test moves.
fn clocked(start: f64) -> (ControlLoopTracker, Rc<Cell<f64>>) {
    let clock = Rc::new(Cell::new(start));
    let read = Rc::clone(&clock);
    let tracker = ControlLoopTracker::new(ControlLoopConfig {
        stale_analysis_threshold: Some(100.0),
        now: Some(Box::new(move || read.get())),
        ..config()
    });
    (tracker, clock)
}

fn isolated(fingerprint: f64, density: f64, stale: f64) -> ControlLoopTracker {
    ControlLoopTracker::new(ControlLoopConfig {
        same_fingerprint_threshold: Some(fingerprint),
        gate_density_threshold: Some(density),
        stale_analysis_threshold: Some(stale),
        ..config()
    })
}

#[test]
fn triggers_when_the_same_fingerprint_repeats_within_the_short_window() {
    let mut t = ControlLoopTracker::new(ControlLoopConfig {
        stale_analysis_threshold: Some(100.0),
        same_fingerprint_threshold: Some(3.0),
        ..config()
    });
    let mut at = |i| {
        gated(
            &mut t,
            VERIFY,
            "Still need runtime replay",
            Some("[VERIFIER PIPELINE: CONTINUE REQUIRED]"),
            i,
        )
    };
    assert!(at(1).is_none());
    assert!(at(3).is_none());
    let trigger = at(6).unwrap();
    assert_eq!(trigger.reason, "same_fingerprint_repeated");
    assert_eq!(trigger.same_fingerprint_count, 3);
}

#[test]
fn resets_its_window_after_clean_verification() {
    let mut t = calm();
    let at = |t: &mut ControlLoopTracker, i| {
        gated(
            t,
            CLARIFY,
            "Need more local evidence",
            Some("keep working"),
            i,
        )
    };
    at(&mut t, 1);
    at(&mut t, 4);
    t.mark_verification_clean(5.0);
    assert!(at(&mut t, 9).is_none());
}

#[test]
fn escalates_the_recovery_episode_counter_after_each_recovery_attempt() {
    let mut t = ControlLoopTracker::new(ControlLoopConfig {
        stale_analysis_threshold: Some(100.0),
        same_fingerprint_threshold: Some(3.0),
        ..config()
    });
    let at = |t: &mut ControlLoopTracker, i| {
        gated(
            t,
            VISIBILITY,
            "Draft still deflects to the user",
            Some("keep internal"),
            i,
        )
    };
    at(&mut t, 1);
    at(&mut t, 2);
    let first = at(&mut t, 3).unwrap();
    assert_eq!(t.mark_recovery_attempt(&first.fingerprint), 1);
    at(&mut t, 10);
    at(&mut t, 11);
    assert_eq!(at(&mut t, 12).unwrap().recovery_episode, 1);
}

#[test]
fn uses_custom_fingerprint_threshold_from_config() {
    let mut t = ControlLoopTracker::new(ControlLoopConfig {
        same_fingerprint_threshold: Some(6.0),
        same_fingerprint_window: Some(20.0),
        gate_density_threshold: Some(100.0),
        stale_analysis_threshold: Some(100.0),
        ..config()
    });
    for i in 1..=5 {
        assert!(record(&mut t, VERIFY, "test", i).is_none());
    }
    assert!(record(&mut t, VERIFY, "test", 6).is_some());
}

#[test]
fn default_fingerprint_threshold_stays_at_15_for_generic_reflection_gates() {
    let mut t = calm();
    for i in 1..=14 {
        assert!(record(&mut t, REFLECT, "test", i).is_none());
    }
    assert!(record(&mut t, REFLECT, "test", 15).is_some());
}

#[test]
fn uses_a_tighter_default_fingerprint_threshold_for_repeated_internal_review_gates() {
    let mut t = calm();
    assert!(record(&mut t, VERIFY, "Need runtime replay", 1).is_none());
    assert!(record(&mut t, VERIFY, "Need runtime replay", 2).is_none());
    let trigger = record(&mut t, VERIFY, "Need runtime replay", 3).unwrap();
    assert_eq!(trigger.reason, "same_fingerprint_repeated");
    assert_eq!(trigger.same_fingerprint_count, 3);
}

#[test]
fn exposes_maxrecoveryepisodes_from_config() {
    let t = ControlLoopTracker::new(ControlLoopConfig {
        max_recovery_episodes: Some(10.0),
        ..config()
    });
    assert_eq!(t.max_recovery_episodes(), 10.0);
}

#[test]
fn triggers_stale_analysis_loop_after_consecutive_gates_without_tool_execution() {
    let mut t = ControlLoopTracker::default();
    let reason = "Clarification review kept the task internal.";
    for i in 1..=2 {
        assert!(record(&mut t, CLARIFY, reason, i).is_none());
    }
    let trigger = record(&mut t, CLARIFY, reason, 3).unwrap();
    assert_eq!(trigger.reason, "stale_analysis_loop");
    assert_eq!(trigger.same_fingerprint_count, 3);
}

#[test]
fn resets_stale_analysis_counter_on_marktoolexecution_with_mutation_tool() {
    let mut t = isolated(100.0, 100.0, 3.0);
    record(&mut t, CLARIFY, "test", 1);
    record(&mut t, CLARIFY, "test", 2);
    run(&mut t, "file_write");
    assert!(record(&mut t, CLARIFY, "test", 3).is_none());
    assert!(record(&mut t, CLARIFY, "test", 4).is_none());
    let trigger = record(&mut t, CLARIFY, "test", 5);
    assert_eq!(why(&trigger), Some("stale_analysis_loop"));
}

#[test]
fn does_not_reset_stale_analysis_counter_on_read_only_tool_execution() {
    let mut t = isolated(100.0, 100.0, 3.0);
    record(&mut t, CLARIFY, "test", 1);
    record(&mut t, CLARIFY, "test", 2);
    for tool in ["file_read", "grep_search", "list_directory"] {
        run(&mut t, tool);
    }
    let trigger = record(&mut t, CLARIFY, "test", 3);
    assert_eq!(why(&trigger), Some("stale_analysis_loop"));
}

#[test]
fn resets_stale_analysis_counter_on_markverificationclean() {
    let mut t = ControlLoopTracker::default();
    record(&mut t, CLARIFY, "test", 1);
    record(&mut t, CLARIFY, "test", 2);
    t.mark_verification_clean(3.0);
    assert!(record(&mut t, CLARIFY, "test", 4).is_none());
    assert!(record(&mut t, CLARIFY, "test", 5).is_none());
}

#[test]
fn stale_analysis_triggers_before_fingerprint_matching_when_threshold_is_lower() {
    let mut t = ControlLoopTracker::new(ControlLoopConfig {
        same_fingerprint_threshold: Some(5.0),
        stale_analysis_threshold: Some(3.0),
        ..config()
    });
    record(&mut t, CLARIFY, "same reason every time", 1);
    record(&mut t, CLARIFY, "same reason every time", 2);
    let trigger = record(&mut t, CLARIFY, "same reason every time", 3);
    assert_eq!(why(&trigger), Some("stale_analysis_loop"));
}

#[test]
fn incrementtextonlygate_increments_counter_without_recording_gate_event() {
    let mut t = calm();
    t.increment_text_only_gate();
    t.increment_text_only_gate();
    assert_eq!(t.get_consecutive_text_only_gates(), 2);
    assert!(record(&mut t, CLARIFY, "test", 1).is_none());
}

#[test]
fn getconsecutivetextonlygates_returns_current_counter_value() {
    let mut t = ControlLoopTracker::default();
    assert_eq!(t.get_consecutive_text_only_gates(), 0);
    t.increment_text_only_gate();
    assert_eq!(t.get_consecutive_text_only_gates(), 1);
    run(&mut t, "file_edit");
    assert_eq!(t.get_consecutive_text_only_gates(), 0);
}

#[test]
fn custom_staleanalysisthreshold_from_config() {
    let mut t = isolated(100.0, 100.0, 5.0);
    for i in 1..=4 {
        assert!(record(&mut t, CLARIFY, "test", i).is_none());
    }
    let trigger = record(&mut t, CLARIFY, "test", 5);
    assert_eq!(why(&trigger), Some("stale_analysis_loop"));
}

#[test]
fn mixed_gate_kinds_still_accumulate_stale_analysis_counter() {
    let mut t = ControlLoopTracker::new(ControlLoopConfig {
        same_fingerprint_threshold: Some(100.0),
        gate_density_threshold: Some(100.0),
        ..config()
    });
    let kinds = [CLARIFY, VISIBILITY, VERIFY, REPLAN];
    for i in 1..=2 {
        assert!(record(&mut t, kinds[i % 4], &format!("test {i}"), i as u32).is_none());
    }
    let trigger = record(&mut t, REPLAN, "test 3", 3);
    assert_eq!(why(&trigger), Some("stale_analysis_loop"));
}

#[test]
fn triggers_read_only_stall_after_consecutive_read_only_tool_calls_without_mutations() {
    let mut t = calm();
    for _ in 0..THRESHOLD {
        run(&mut t, "file_read");
    }
    let trigger = record(&mut t, VERIFY, "Still checking files", 10).unwrap();
    assert_eq!(trigger.fingerprint, "read_only_stall");
    assert_eq!(trigger.same_fingerprint_count, THRESHOLD as usize);
    let rule = format!("repeated the same read-only call {THRESHOLD} times");
    assert!(trigger.reason.contains(&rule), "{}", trigger.reason);
}

#[test]
fn does_not_call_eight_distinct_reads_a_stall_when_a_gate_is_recorded() {
    let mut t = calm();
    for i in 0..THRESHOLD {
        let offset = i * 200;
        let call = format!("file_read:{{\"path\":\"docs/GDD.md\",\"offset\":{offset}}}");
        exec(&mut t, "file_read", &call);
    }
    let trigger = record(&mut t, VERIFY, "Still checking files", 10);
    assert_ne!(fingerprint(&trigger), Some("read_only_stall"));
}

#[test]
fn a_recovery_restarts_the_read_only_clock_as_well_as_the_count() {
    let (mut t, now) = clocked(0.0);
    for i in 0..3 {
        exec(&mut t, "file_read", &format!("file_read:a{i}"));
    }
    t.mark_recovery_attempt("verifier_continue:x");
    now.set(now.get() + ControlLoopTracker::READ_ONLY_STALL_MS + 60_000.0);
    for i in 0..ControlLoopTracker::READ_ONLY_TIME_MIN_CALLS {
        exec(&mut t, "file_read", &format!("file_read:b{i}"));
    }
    assert_eq!(t.read_only_stall(), None);
}

#[test]
fn a_streak_of_distinct_read_only_calls_is_reported_at_read_only_streak_limit_and_re_arms_for_the_next_streak()
 {
    let mut t = calm();
    for i in 0..LIMIT - 1 {
        exec(
            &mut t,
            "vault_search",
            &format!("vault_search:{{\"query\":\"q{i}\"}}"),
        );
    }
    assert_eq!(t.take_unreported_read_only_stall(), None);
    exec(&mut t, "file_read", "file_read:{\"path\":\"a.cs\"}");
    let first = t.take_unreported_read_only_stall().unwrap();
    assert_eq!(first.calls, LIMIT);
    assert!(first.reason.contains("consecutive read-only tool calls"));
    assert_eq!(t.take_unreported_read_only_stall(), None);
    for i in 0..LIMIT - 1 {
        exec(
            &mut t,
            "file_read",
            &format!("file_read:{{\"path\":\"b{i}.cs\"}}"),
        );
    }
    assert_eq!(t.take_unreported_read_only_stall(), None);
    exec(&mut t, "grep_search", "grep_search:{\"pattern\":\"x\"}");
    assert_eq!(t.take_unreported_read_only_stall().unwrap().calls, LIMIT);
}

#[test]
fn a_read_only_streak_is_also_a_stall_by_time() {
    let (mut t, clock) = clocked(1_000_000.0);
    let tick = |ms: f64| clock.set(clock.get() + ms);
    for i in 0..ControlLoopTracker::READ_ONLY_TIME_MIN_CALLS {
        exec(
            &mut t,
            "file_read",
            &format!("file_read:{{\"path\":\"f{i}.cs\"}}"),
        );
        tick(4.6 * 60_000.0);
    }
    assert_eq!(t.take_unreported_read_only_stall(), None);
    tick(2.0 * 60_000.0);
    exec(&mut t, "grep_search", "grep_search:{\"pattern\":\"z\"}");
    let stall = t.take_unreported_read_only_stall().unwrap();
    assert_eq!(
        stall.calls,
        ControlLoopTracker::READ_ONLY_TIME_MIN_CALLS + 1
    );
    assert!(
        ["15", "16"].iter().any(|m| stall.reason.contains(&format!(
            "spent {m} minutes on 4 consecutive read-only tool calls"
        ))),
        "{}",
        stall.reason
    );
    for i in 0..6 {
        exec(
            &mut t,
            "file_read",
            &format!("file_read:{{\"path\":\"g{i}.cs\"}}"),
        );
    }
    assert_eq!(t.take_unreported_read_only_stall(), None);
    exec(&mut t, "file_edit", "file_edit:{\"path\":\"h.cs\"}");
    tick(30.0 * 60_000.0);
    for i in 0..6 {
        exec(
            &mut t,
            "file_read",
            &format!("file_read:{{\"path\":\"i{i}.cs\"}}"),
        );
    }
    assert_eq!(t.take_unreported_read_only_stall(), None);
}

#[test]
fn fewer_than_read_only_time_min_calls_reads_are_not_a_stall_however_long_they_take() {
    let (mut t, clock) = clocked(0.0);
    exec(&mut t, "file_read", "file_read:{\"path\":\"log.txt\"}");
    clock.set(clock.get() + 40.0 * 60_000.0);
    exec(&mut t, "file_read", "file_read:{\"path\":\"a.cs\"}");
    assert_eq!(t.take_unreported_read_only_stall(), None);
    exec(&mut t, "file_read", "file_read:{\"path\":\"b.cs\"}");
    assert_eq!(t.take_unreported_read_only_stall().unwrap().calls, 3);
}

#[test]
fn counts_the_streaks_a_run_has_been_told_about_and_a_change_resets_the_count() {
    let mut t = calm();
    assert_eq!(t.get_read_only_streak_reports(), 0);
    for round in 1..=2 {
        for i in 0..LIMIT {
            let call = format!("file_read:{{\"path\":\"r{round}-{i}\"}}");
            exec(&mut t, "file_read", &call);
        }
        assert!(t.take_unreported_read_only_stall().is_some());
        assert_eq!(t.get_read_only_streak_reports(), round);
    }
    exec(&mut t, "file_write", "file_write:{\"path\":\"x\"}");
    // After two stall episodes a single write no longer resets the level.
    assert_eq!(t.get_read_only_streak_reports(), 2);
    t.mark_verification_clean(1.0);
    assert_eq!(t.get_read_only_streak_reports(), 0);
}

#[test]
fn restricttoprogresstools_keeps_only_tools_that_change_the_project_and_leaves_a_list_without_any_alone()
 {
    let tools = [
        "file_read",
        "vault_search",
        "file_write",
        "unity_generate_sprite",
        "shell_exec",
    ];
    assert_eq!(
        restrict_to_progress_tools(&tools, |t| t),
        ["file_write", "unity_generate_sprite"]
    );
    let read_only = ["file_read", "grep_search"];
    assert_eq!(restrict_to_progress_tools(&read_only, |t| t), read_only);
}

#[test]
fn a_shell_grep_does_not_end_a_read_only_streak_a_file_write_does() {
    let mut t = calm();
    for i in 0..10 {
        exec(
            &mut t,
            "file_read",
            &format!("file_read:{{\"path\":\"f{i}\"}}"),
        );
    }
    exec(
        &mut t,
        "shell_exec",
        "shell_exec:{\"command\":\"grep -r foo .\"}",
    );
    for i in 0..LIMIT - 11 {
        exec(
            &mut t,
            "vault_search",
            &format!("vault_search:{{\"query\":\"q{i}\"}}"),
        );
    }
    assert_eq!(t.take_unreported_read_only_stall().unwrap().calls, LIMIT);
    for i in 0..5 {
        exec(
            &mut t,
            "file_read",
            &format!("file_read:{{\"path\":\"g{i}\"}}"),
        );
    }
    exec(&mut t, "file_write", "file_write:{\"path\":\"new.cs\"}");
    for i in 0..LIMIT - 1 {
        exec(
            &mut t,
            "file_read",
            &format!("file_read:{{\"path\":\"h{i}\"}}"),
        );
    }
    assert_eq!(t.take_unreported_read_only_stall(), None);
}

#[test]
fn does_not_trigger_read_only_stall_below_threshold() {
    let mut t = calm();
    for _ in 0..THRESHOLD - 1 {
        run(&mut t, "file_read");
    }
    let trigger = record(&mut t, VERIFY, "test", 10);
    assert_ne!(fingerprint(&trigger), Some("read_only_stall"));
}

#[test]
fn resets_read_only_counter_on_mutation_tool_execution() {
    let mut t = calm();
    for _ in 0..6 {
        run(&mut t, "grep_search");
    }
    assert_eq!(t.get_consecutive_read_only_tool_calls(), 6);
    run(&mut t, "file_write");
    assert_eq!(t.get_consecutive_read_only_tool_calls(), 0);
}

fn five_reads() -> ControlLoopTracker {
    let mut t = ControlLoopTracker::default();
    for _ in 0..5 {
        run(&mut t, "file_read");
    }
    assert_eq!(t.get_consecutive_read_only_tool_calls(), 5);
    t
}

#[test]
fn resets_read_only_counter_on_markverificationclean() {
    let mut t = five_reads();
    t.mark_verification_clean(10.0);
    assert_eq!(t.get_consecutive_read_only_tool_calls(), 0);
}

#[test]
fn resets_read_only_counter_on_markrecoveryattempt() {
    let mut t = five_reads();
    t.mark_recovery_attempt("read_only_stall");
    assert_eq!(t.get_consecutive_read_only_tool_calls(), 0);
}

#[test]
fn hadmutationssincelastreset_returns_false_initially() {
    assert!(!ControlLoopTracker::default().had_mutations_since_last_reset());
}

#[test]
fn hadmutationssincelastreset_returns_true_after_mutation_tool() {
    let mut t = ControlLoopTracker::default();
    run(&mut t, "file_edit");
    assert!(t.had_mutations_since_last_reset());
}

#[test]
fn hadmutationssincelastreset_stays_false_after_read_only_tool() {
    let mut t = ControlLoopTracker::default();
    run(&mut t, "file_read");
    run(&mut t, "grep_search");
    assert!(!t.had_mutations_since_last_reset());
}

#[test]
fn hadmutationssincelastreset_resets_on_markverificationclean() {
    let mut t = ControlLoopTracker::default();
    run(&mut t, "file_write");
    assert!(t.had_mutations_since_last_reset());
    t.mark_verification_clean(10.0);
    assert!(!t.had_mutations_since_last_reset());
}

#[test]
fn hadmutationssincelastreset_true_even_after_read_only_calls_follow_a_mutation() {
    let mut t = ControlLoopTracker::default();
    for tool in ["file_write", "file_read", "grep_search"] {
        run(&mut t, tool);
    }
    assert!(t.had_mutations_since_last_reset());
}

#[test]
fn getconsecutivereadonlytoolcalls_returns_current_counter_value() {
    let mut t = ControlLoopTracker::default();
    assert_eq!(t.get_consecutive_read_only_tool_calls(), 0);
    for (tool, count) in [
        ("file_read", 1),
        ("grep_search", 2),
        // A shell grep does not end a read-only streak.
        ("shell_exec", 3),
        ("file_write", 0),
    ] {
        run(&mut t, tool);
        assert_eq!(t.get_consecutive_read_only_tool_calls(), count, "{tool}");
    }
}

/// The same call, over and over: what a spin looks like.
fn read_same(t: &mut ControlLoopTracker, times: u32) {
    for _ in 0..times {
        exec(t, "learning_stats", "learning_stats:{}");
    }
}

/// Distinct targets: what reading a document looks like.
fn read_distinct(t: &mut ControlLoopTracker, times: u32) {
    for i in 0..times {
        exec(t, "file_read", &format!("file_read:{{\"path\":\"p{i}\"}}"));
    }
}

#[test]
fn answers_the_stall_question_without_a_gate_being_raised() {
    let mut t = ControlLoopTracker::default();
    read_same(&mut t, 8);
    assert_eq!(t.read_only_stall().unwrap().calls, 8);
}

#[test]
fn stays_quiet_below_the_threshold() {
    let mut t = ControlLoopTracker::default();
    read_same(&mut t, 7);
    assert_eq!(t.read_only_stall(), None);
}

#[test]
fn a_mutation_clears_it() {
    let mut t = ControlLoopTracker::default();
    read_same(&mut t, 20);
    run(&mut t, "file_write");
    assert_eq!(t.read_only_stall(), None);
}

#[test]
fn reports_once_per_episode_rather_than_on_every_call_after() {
    let mut t = ControlLoopTracker::default();
    read_same(&mut t, 10);
    assert!(t.take_unreported_read_only_stall().is_some());
    read_same(&mut t, 5);
    assert_eq!(
        t.take_unreported_read_only_stall(),
        None,
        "reported the same stall twice"
    );
}

#[test]
fn reports_again_after_the_run_makes_progress_and_stalls_anew() {
    let mut t = ControlLoopTracker::default();
    read_same(&mut t, 10);
    t.take_unreported_read_only_stall();
    run(&mut t, "file_write");
    read_same(&mut t, 10);
    assert_eq!(t.take_unreported_read_only_stall().unwrap().calls, 10);
}

#[test]
fn stays_quiet_while_distinct_targets_are_being_read() {
    let mut t = ControlLoopTracker::default();
    read_distinct(&mut t, LIMIT - 1);
    assert_eq!(
        t.read_only_stall(),
        None,
        "called an ordinary document read a stall"
    );
}

#[test]
fn catches_the_same_call_repeated() {
    let mut t = ControlLoopTracker::default();
    read_same(&mut t, 8);
    let reason = sb_js::to_lower_case(&t.read_only_stall().unwrap().reason);
    assert!(
        reason.contains("repeated the same read-only call"),
        "{reason}"
    );
}

#[test]
fn still_catches_a_streak_long_enough_that_its_content_cannot_excuse_it() {
    let mut t = ControlLoopTracker::default();
    read_distinct(&mut t, 60);
    assert_eq!(t.read_only_stall().unwrap().calls, 60);
}

#[test]
fn a_changed_target_restarts_the_repetition_count() {
    let mut t = ControlLoopTracker::default();
    read_same(&mut t, 7);
    exec(&mut t, "file_read", "file_read:{\"path\":\"other\"}");
    read_same(&mut t, 7);
    assert_eq!(t.read_only_stall(), None);
}

#[test]
fn one_write_between_two_streaks_no_longer_buys_a_fresh_level_1_the_second_stall_speaks_at_level_2()
{
    let mut t = calm();
    let read = |t: &mut ControlLoopTracker| {
        for i in 0..LIMIT {
            exec(t, "file_read", &format!("file_read:{i}"));
        }
    };
    read(&mut t);
    assert!(t.take_unreported_read_only_stall().is_some());
    assert_eq!(t.get_read_only_streak_reports(), 1);
    exec(&mut t, "file_write", "file_write:x");
    assert_eq!(
        t.get_read_only_streak_reports(),
        0,
        "the write resets the streak count"
    );
    read(&mut t);
    assert!(t.take_unreported_read_only_stall().is_some());
    assert_eq!(
        t.get_read_only_streak_reports(),
        2,
        "second episode: level 2, tools restricted"
    );
    assert_eq!(t.get_stall_episodes(), 2);
    t.mark_verification_clean(1.0);
    assert_eq!(t.get_stall_episodes(), 0);
}

const SUMMARY: &str = "Static verifier checks still require more work.";

/// A real gate from the verifier pipeline: each arrives with the same generic summary.
fn verifier_gate(build_gate: Option<&str>, conformance_gate: Option<&str>) -> String {
    let mut state = agent_state("Build the apiary game", Vec::new());
    state.iteration = 2.0;
    state.plan = Some(js("Implement the modules"));
    let mut verification = verification(&["Assets/Scripts/Hive.cs"], None, None);
    if build_gate.is_some() {
        verification.pending_files = vec!["Assets/Scripts/Hive.cs".to_owned()];
        verification.has_compilable_changes = true;
    }
    let build_gate = build_gate.map(js);
    let conformance_gate = conformance_gate.map(js);
    let plan = plan_verifier_pipeline(&VerifierPipelineParams {
        prompt: &js("Build the apiary game"),
        draft: &js("All done.\nDONE"),
        state: &state,
        task: &review_task(
            "implementation",
            TaskComplexity::Moderate,
            TaskCriticality::Medium,
        ),
        verification_state: &verification,
        build_verification_gate: build_gate.as_ref(),
        conformance_gate: conformance_gate.as_ref(),
        log_entries: &[],
        chat_id: "chat-aut12",
        task_started_at_ms: sb_rt::date_now() - 1000.0,
        build_tools_available: None,
        available_tool_names: None,
        project_path: None,
        tools_root: None,
    })
    .unwrap();
    assert_eq!(plan.summary, SUMMARY);
    plan.gate.unwrap().to_string_lossy()
}

#[test]
fn different_gates_with_edits_between_them_are_not_a_repeated_gate_loop() {
    let mut t = ControlLoopTracker::default();
    let gates = [
        verifier_gate(
            Some("[VERIFICATION REQUIRED] Compile the changed scripts."),
            None,
        ),
        verifier_gate(
            None,
            Some("[STRADA MODULE INCOMPLETE] The Hive module has no system."),
        ),
        verifier_gate(
            None,
            Some("[STRADA TEST ASSEMBLY EMPTY] The test assembly holds no tests."),
        ),
        verifier_gate(
            None,
            Some("[STRADA FILE TOO LONG] HiveSystem.cs is over the limit."),
        ),
    ];
    let mut iteration = 1;
    for gate in &gates {
        assert!(gated(&mut t, VERIFY, SUMMARY, Some(gate), iteration).is_none());
        for i in 0..3 {
            exec(&mut t, "file_edit", &format!("file_edit:{iteration}:{i}"));
        }
        iteration += 4;
    }
}

#[test]
fn the_same_gate_three_times_is_still_a_loop_whatever_happened_between() {
    let mut t = ControlLoopTracker::default();
    let gate = verifier_gate(
        None,
        Some("[STRADA MODULE INCOMPLETE] The Hive module has no system."),
    );
    let mut trigger = None;
    for iteration in [1, 5, 9] {
        trigger = gated(&mut t, VERIFY, SUMMARY, Some(&gate), iteration);
        exec(&mut t, "file_edit", &format!("file_edit:{iteration}"));
    }
    let trigger = trigger.unwrap();
    assert_eq!(trigger.reason, "same_fingerprint_repeated");
    assert_eq!(trigger.same_fingerprint_count, 3);
}

#[test]
fn classifies_checks_as_neutral_project_writers_as_progress_and_inspections_as_reading() {
    assert_eq!(
        stall_class_of("unity_scene_build", None),
        StallClass::Progress
    );
    assert_eq!(stall_class_of("file_write", None), StallClass::Progress);
    for verifier in [
        "unity_playmode_verify",
        "dotnet_test",
        "dotnet_build",
        "unity_verify_change",
        "unity_compile_status",
        "unity_test_run",
        "unity_build_player",
    ] {
        assert_eq!(
            stall_class_of(verifier, None),
            StallClass::Neutral,
            "{verifier}"
        );
    }
    for inspection in [
        "unity_console_read",
        "unity_test_results",
        "csharp_symbol_search",
        "file_read",
        "shell_exec",
    ] {
        assert_eq!(
            stall_class_of(inspection, None),
            StallClass::Reading,
            "{inspection}"
        );
    }
    // A writer no list names is progress on the registry's word, but only a Unity tool.
    let import = "unity_import_asset_package";
    assert_eq!(stall_class_of(import, Some(false)), StallClass::Progress);
    assert_eq!(stall_class_of(import, None), StallClass::Reading);
    assert_eq!(
        stall_class_of("memory_store", Some(false)),
        StallClass::Reading
    );
    assert_eq!(
        stall_class_of("vault_sync", Some(false)),
        StallClass::Reading
    );
}

#[test]
fn fifteen_minutes_of_scene_building_and_playmode_verification_is_not_a_read_only_streak() {
    let (mut t, clock) = clocked(0.0);
    exec(
        &mut t,
        "unity_scene_build",
        "unity_scene_build:{\"scene\":\"Main\"}",
    );
    exec(
        &mut t,
        "unity_scene_build",
        "unity_scene_build:{\"scene\":\"Menu\"}",
    );
    for _ in 0..10 {
        clock.set(clock.get() + 2.0 * 60_000.0);
        exec(&mut t, "unity_playmode_verify", "unity_playmode_verify:{}");
        assert_eq!(
            t.take_unreported_read_only_stall(),
            None,
            "after {} min",
            clock.get() / 60_000.0
        );
    }
    assert!(clock.get() >= ControlLoopTracker::READ_ONLY_STALL_MS);
    assert_eq!(t.get_consecutive_read_only_tool_calls(), 0);
    let trigger = record(&mut t, VERIFY, "verify", 12);
    assert_ne!(fingerprint(&trigger), Some("read_only_stall"));
}

#[test]
fn a_verifier_neither_ends_a_real_reading_streak_nor_extends_it() {
    let mut t = calm();
    for i in 0..5 {
        exec(
            &mut t,
            "file_read",
            &format!("file_read:{{\"path\":\"a{i}\"}}"),
        );
    }
    exec(&mut t, "dotnet_test", "dotnet_test:{}");
    assert_eq!(t.get_consecutive_read_only_tool_calls(), 5);
}

#[test]
fn an_mcp_writer_the_registry_declares_ends_the_streak() {
    let mut t = ControlLoopTracker::new(ControlLoopConfig {
        stale_analysis_threshold: Some(100.0),
        tool_metadata: Some(Box::new(|name| {
            (name == "unity_import_asset_package").then_some(false)
        })),
        ..config()
    });
    for i in 0..5 {
        exec(
            &mut t,
            "file_read",
            &format!("file_read:{{\"path\":\"a{i}\"}}"),
        );
    }
    exec(
        &mut t,
        "unity_import_asset_package",
        "unity_import_asset_package:{}",
    );
    assert_eq!(t.get_consecutive_read_only_tool_calls(), 0);
    assert!(t.had_mutations_since_last_reset());
}

const POLL: &str = "unity_compile_status:{}";
const IDLE: &str = "ok:Compilation idle. 0 errors.";

#[test]
fn the_same_check_same_input_same_result_eight_times_in_a_row_is_a_stall() {
    let mut t = calm();
    for i in 1..THRESHOLD {
        polled(&mut t, "unity_compile_status", POLL, IDLE);
        assert_eq!(t.read_only_stall(), None, "after {i} polls");
    }
    polled(&mut t, "unity_compile_status", POLL, IDLE);
    let stall = t.take_unreported_read_only_stall().unwrap();
    assert_eq!(stall.calls, THRESHOLD);
    assert!(stall.reason.contains("same check"));
    assert_eq!(t.take_unreported_read_only_stall(), None);
    assert_eq!(t.get_stall_episodes(), 1);
}

#[test]
fn a_poll_whose_answer_changes_never_adds_up() {
    let mut t = calm();
    for i in 0..20 {
        let result = if i % 2 == 0 { "ok:Compiling…" } else { IDLE };
        polled(&mut t, "unity_compile_status", POLL, result);
    }
    assert_eq!(t.read_only_stall(), None);
}

#[test]
fn a_write_between_polls_starts_the_count_over() {
    let mut t = calm();
    for round in 0..4 {
        for _ in 0..THRESHOLD - 1 {
            polled(&mut t, "unity_compile_status", POLL, IDLE);
        }
        let call = format!("file_edit:{{\"path\":\"Assets/A{round}.cs\"}}");
        exec(&mut t, "file_edit", &call);
    }
    assert_eq!(t.read_only_stall(), None);
}

#[test]
fn the_same_check_with_different_input_or_with_no_result_reported_is_not_counted() {
    let mut t = calm();
    for i in 0..20 {
        let call = format!("dotnet_test:{{\"filter\":\"Suite{i}\"}}");
        polled(&mut t, "dotnet_test", &call, "ok:Passed!");
        exec(&mut t, "unity_playmode_verify", "unity_playmode_verify:{}");
    }
    assert_eq!(t.read_only_stall(), None);
}

#[test]
fn rounds_the_minutes_of_a_stall_as_the_engine_does() {
    let (mut t, clock) = clocked(0.0);
    for i in 0..ControlLoopTracker::READ_ONLY_TIME_MIN_CALLS {
        exec(&mut t, "file_read", &format!("file_read:{i}"));
    }
    // An odd whole number past 2^52: adding a half would move it to the next one.
    clock.set(270_215_977_642_229_830_000.0);
    let stall = t.take_unreported_read_only_stall().unwrap();
    assert!(
        stall
            .reason
            .starts_with("Agent spent 4503599627370497 minutes on "),
        "{}",
        stall.reason
    );
}
