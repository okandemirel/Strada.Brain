//! `src/tasks/auto-resume.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::collections::HashSet;

use sb_js::JsString;
use sb_tasks::tasks::auto_resume::{
    AutoResumeDecision, AutoResumeState, GoalResumeKind, GoalResumeNext, MAX_AUTO_REPLANS,
    MAX_AUTO_RESUMES, MissionAction, decide_auto_resume, decide_mission_keep_alive,
    strip_retry_machinery, with_goal_resume,
};

fn decide(attempts: f64, replans: f64, previous: f64, succeeded: f64) -> AutoResumeDecision {
    decide_auto_resume(
        AutoResumeState {
            attempts,
            replans,
            previous_succeeded: previous,
        },
        succeeded,
    )
}

fn action(decision: &AutoResumeDecision) -> &'static str {
    decision.action.as_str()
}

fn strip(text: &str) -> String {
    strip_retry_machinery(&text.into()).to_string()
}

#[test]
fn retries_the_first_block_even_when_nothing_succeeded() {
    assert_eq!(action(&decide(0.0, 0.0, 0.0, 0.0)), "resume");
}

#[test]
fn carries_on_while_rounds_are_still_completing_new_nodes() {
    assert_eq!(action(&decide(1.0, 0.0, 1.0, 3.0)), "resume");
}

#[test]
fn stops_when_a_round_completed_nothing_new() {
    let decision = decide(2.0, 0.0, 3.0, 3.0);

    assert_eq!(action(&decision), "replan");
    assert!(decision.reason.contains("no new nodes"));
}

#[test]
fn stops_when_a_round_went_backwards() {
    assert_eq!(action(&decide(1.0, 0.0, 4.0, 2.0)), "replan");
}

#[test]
fn stops_at_the_hard_cap_however_well_it_is_going() {
    let decision = decide(MAX_AUTO_RESUMES, 0.0, 1.0, 99.0);

    assert_eq!(action(&decision), "stop");
    assert!(decision.reason.contains("so a person can look"));
}

#[test]
fn always_says_why_in_both_directions() {
    for decision in [decide(0.0, 0.0, 0.0, 0.0), decide(9.0, 9.0, 0.0, 0.0)] {
        assert!(decision.reason.encode_utf16().count() > 10);
    }
}

#[test]
fn stops_once_replanning_has_also_stopped_producing_anything() {
    assert_eq!(action(&decide(2.0, MAX_AUTO_REPLANS, 2.0, 2.0)), "stop");
}

#[test]
fn prefers_replaying_while_progress_is_still_being_made() {
    assert_eq!(action(&decide(1.0, 1.0, 2.0, 5.0)), "resume");
}

#[test]
fn says_which_of_the_three_it_chose_and_why_every_time() {
    let mut seen = HashSet::new();
    for (attempts, replans, previous) in [(0.0, 0.0, 0.0), (1.0, 0.0, 3.0), (9.0, 9.0, 3.0)] {
        let decision = decide(attempts, replans, previous, 3.0);
        seen.insert(action(&decision));
        assert!(decision.reason.encode_utf16().count() > 10);
    }

    assert!(seen.len() > 1);
}

#[test]
fn keeps_retrying_with_capped_exponential_backoff_under_the_cap() {
    let first = decide_mission_keep_alive(0.0, false);
    assert!(matches!(first.action, MissionAction::Retry));
    assert_eq!(first.backoff_ms, 30_000.0);
    assert_eq!(decide_mission_keep_alive(3.0, false).backoff_ms, 240_000.0);
    assert!(matches!(
        decide_mission_keep_alive(9.0, false).action,
        MissionAction::Retry
    ));
}

#[test]
fn caps_the_backoff_at_ten_minutes() {
    assert_eq!(decide_mission_keep_alive(8.0, false).backoff_ms, 600_000.0);
}

#[test]
fn escalates_to_a_visible_report_once_retries_are_spent() {
    let decision = decide_mission_keep_alive(10.0, false);
    assert!(matches!(decision.action, MissionAction::Report));
    let reason = decision.report_reason.unwrap().to_lowercase();
    assert!(reason.contains("needs a human"));
}

#[test]
fn stops_immediately_on_budget_and_says_so_honestly() {
    let decision = decide_mission_keep_alive(1.0, true);
    assert!(matches!(decision.action, MissionAction::Report));
    let reason = decision.report_reason.unwrap().to_lowercase();
    assert!(reason.contains("budget"));
}

#[test]
fn removes_every_sentence_the_keep_alive_writes_and_keeps_the_works_own_words() {
    assert_eq!(
        strip(
            "Transient failure — worker crashed. Auto-retry 9/10 in ~600s. Restart re-arm — failure retries still at 8/10."
        ),
        "worker crashed."
    );
    assert_eq!(
        strip("Reaped: no progress signal for 60 minutes. Pending migrations now 3."),
        "Pending migrations now 3."
    );
}

#[test]
fn leaves_a_real_report_alone() {
    let report = "Stage two delivered: 9 migrations applied, measured pendingMigrations 0.";
    assert_eq!(strip(report), report);
}

#[test]
fn removes_the_schedulers_re_arm_reason_and_leaves_nothing_when_that_is_all_there_was() {
    assert_eq!(
        strip(
            "Transient failure — keep-alive re-armed after restart. Auto-retry 9/10 in ~600s. Restart re-arm — failure retries still at 8/10."
        ),
        ""
    );
    assert_eq!(
        strip("could not resubmit after backoff — keep-alive re-armed after restart"),
        ""
    );
    assert_eq!(strip("Reaped: no progress signal for 60 minutes."), "");
    assert_eq!(
        strip("Transient failure — keep-alive re-armed after restart. Compile error CS0246."),
        "Compile error CS0246."
    );
}

const STOPPED: &str =
    "Steps finished: 0 of 2.\n\nCould not finish \"Sort the recipe cards\" (boom)";
const EN: &str = "Group the recipes by season and fix the index.";
const TR: &str = "Tarifleri mevsime göre grupla ve dizini düzelt.";

fn resumed(next: Option<(GoalResumeKind, f64)>, request: &str) -> String {
    let next = next.map(|(action, attempt)| GoalResumeNext { action, attempt });
    with_goal_resume(&STOPPED.into(), next, &JsString::from(request)).to_string()
}

#[test]
fn adds_one_sentence_for_a_replay_and_one_for_a_fresh_plan_in_the_requests_language() {
    assert_eq!(
        resumed(Some((GoalResumeKind::Resume, 1.0)), EN),
        format!(
            "{STOPPED}\n\nRetrying automatically now (automatic retry 1); finished steps are kept."
        )
    );
    assert_eq!(
        resumed(Some((GoalResumeKind::Replan, 2.0)), EN),
        format!(
            "{STOPPED}\n\nThe last retry finished no new step, so the unfinished work is being planned again \
             automatically (new plan 2); finished steps are kept."
        )
    );
    assert_eq!(
        resumed(Some((GoalResumeKind::Resume, 3.0)), TR),
        format!(
            "{STOPPED}\n\nİş otomatik olarak yeniden deneniyor (otomatik deneme 3); tamamlanan adımlar korunuyor."
        )
    );
    assert_eq!(
        resumed(Some((GoalResumeKind::Replan, 1.0)), TR),
        format!(
            "{STOPPED}\n\nSon deneme yeni bir adım bitirmediği için kalan iş otomatik olarak yeniden planlanıyor \
             (yeni plan 1); tamamlanan adımlar korunuyor."
        )
    );
}

#[test]
fn adds_nothing_when_the_executor_does_not_pick_the_goal_back_up_itself() {
    assert_eq!(resumed(None, EN), STOPPED);
}

#[test]
fn is_removed_by_strip_retry_machinery_in_every_form_and_the_runs_own_words_stay() {
    for request in [EN, TR] {
        for action in [GoalResumeKind::Resume, GoalResumeKind::Replan] {
            assert_eq!(strip(&resumed(Some((action, 1.0)), request)), STOPPED);
        }
    }
}

const REPLAY_PROMPT: &str = include_str!("../src/tasks/task_manager/replay_prompt.rs");
const CONTINUATION: &str = include_str!("../src/tasks/task_manager/continuation.rs");

#[test]
fn is_stripped_from_the_replay_prompts_checkpoint_which_a_replan_quotes() {
    let (head, tail) = REPLAY_PROMPT.split_once("Last known checkpoint:").unwrap();
    assert!(!head.is_empty());
    let after: String = tail.chars().take(100).collect();
    assert!(after.contains("strip_retry_machinery(&result)"));
}

/// The task manager's part of "is called by priorProgressSummary and the campaign's retry tail".
#[test]
fn prior_progress_summary_and_the_replay_prompt_strip_the_retry_machinery() {
    let (_, body) = CONTINUATION
        .split_once("fn prior_progress_summary")
        .unwrap();
    let summary = body.split("\n    }\n").next().unwrap();
    assert!(summary.contains("strip_retry_machinery("));
    let (head, _) = REPLAY_PROMPT.split_once("Last known failure:").unwrap();
    let mut before: Vec<char> = head.chars().rev().take(400).collect();
    before.reverse();
    let before: String = before.into_iter().collect();
    assert!(before.contains("strip_retry_machinery("));
}

/// The rule part of "counts the tree's completed nodes so a second finished node is progress".
#[test]
fn one_more_completed_node_is_progress_and_the_same_count_is_not() {
    assert_eq!(action(&decide(1.0, 0.0, 1.0, 2.0)), "resume");
    assert_eq!(action(&decide(1.0, 0.0, 1.0, 1.0)), "replan");
}
