//! `src/tasks/restart-resume.test.ts`: a restart is not a stop order.

#![allow(clippy::unwrap_used)]

mod executor_fakes;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use executor_fakes::{Fake, Wallet, advance, bare_not_cooling, virtual_run, with};
use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::jsre::RegExp;
use sb_tasks::tasks::background_executor::BackgroundExecutor;

struct Harness {
    executor: BackgroundExecutor,
    fake: Rc<Fake>,
}

impl Harness {
    fn rearm(&self) {
        self.executor.schedule_keep_alive_rearm_for_tests();
    }

    fn keep_alive(&self, task: &Task, reason: &str, spend_attempt: Option<bool>) -> bool {
        self.executor
            .schedule_mission_keep_alive_for_tests(task, reason, spend_attempt, false)
            .unwrap()
    }

    fn spent(&self) -> Option<f64> {
        self.executor.mission_retries_for_tests("mission:task_1")
    }

    fn set_spent(&self, spent: f64) {
        self.executor
            .set_mission_retries_for_tests("mission:task_1", spent);
    }

    fn retried(&self) -> Vec<String> {
        self.fake.ids("retry_task")
    }

    fn resumed(&self) -> Vec<String> {
        self.fake.ids("resume_task")
    }

    fn blocks(&self) -> Vec<String> {
        self.fake.texts("block")
    }

    fn notices(&self) -> String {
        self.fake.texts("append_task_notice").join(" ")
    }

    fn wallet(&self, probe: impl Fn() -> Result<bool, AppError> + 'static) {
        self.executor
            .set_unified_budget_manager(Rc::new(Wallet(Rc::new(probe))));
    }

    fn retry_answers(&self, answer: impl Fn() -> Result<Option<Task>, AppError> + 'static) {
        self.fake
            .handle(|h| h.retry_task = Some(Rc::new(move |_, _| answer())));
    }
}

/// `lineageRootTaskId = (t) => t.id` and `isLineageCancelled = () => cancelled`.
fn stubbed(fake: Rc<Fake>, cancelled: bool) -> Harness {
    let executor = bare_not_cooling(fake.clone());
    executor.stub_methods(|m| {
        m.lineage_root_task_id = Some(Rc::new(|t| t.id.clone()));
        m.is_lineage_cancelled = Some(cancelled);
    });
    Harness { executor, fake }
}

/// A person's blocked mission.
fn mission(id: &str, prompt: &str) -> Task {
    with(id, |t| t.prompt = prompt.into())
}

fn blocked(id: &str, prompt: &str, result: &str) -> Task {
    with(id, |t| {
        t.prompt = prompt.into();
        t.result = Some(result.into());
    })
}

fn matches(text: &str, pattern: &str) -> bool {
    RegExp::from_str(pattern, "")
        .unwrap()
        .test(&text.encode_utf16().collect::<Vec<_>>())
}

const BUILD: &str = "Mission: build the game";
const PREAMBLE: &str = "Mission: build the game described in the design document below, following the project's module pattern and the standing instructions in full. ";

// Tasks a restart paused are resumed by the re-arm pass.

fn paused_row(id: &str, prompt: &str) -> Task {
    with(id, |t| {
        t.prompt = prompt.into();
        t.status = TaskStatus::Paused;
        t.error = Some("Task interrupted by system restart. Resume is available from the monitor and will continue from the saved plan.".into());
    })
}

fn paused_harness(paused: Vec<Task>, live: Vec<Task>, cancelled: bool) -> Harness {
    let fake = Fake::new(Vec::new());
    fake.handle(|h| {
        h.list_paused_by_restart = Some(Rc::new(move |_| paused.clone()));
        h.list_tasks = Some(Rc::new(move |_, _| live.clone()));
        h.get_status = Some(Rc::new(|_, _| None));
    });
    stubbed(fake, cancelled)
}

async fn resumed_after_rearm(paused: Vec<Task>) -> Vec<String> {
    let h = paused_harness(paused, Vec::new(), false);
    h.rearm();
    advance(95_000.0 + 60_000.0).await;
    h.resumed()
}

#[test]
fn two_missions_that_share_a_preamble_are_still_two_missions_codex_2026_09_11_o_13() {
    virtual_run(async {
        let preamble = "Mission: follow the standing instructions in full. ".repeat(4);
        let mut one = paused_row("task_1", &format!("{preamble} build the art pipeline"));
        one.goal_root_id = Some("goal_a".to_owned());
        let mut two = paused_row("task_2", &format!("{preamble} fix the input module"));
        two.goal_root_id = Some("goal_b".to_owned());

        assert_eq!(
            resumed_after_rearm(vec![one, two]).await,
            ["task_1", "task_2"]
        );
    });
}

#[test]
fn two_missions_with_the_same_160_character_head_and_no_goal_id_are_still_two_missions_audit_02_6()
{
    virtual_run(async {
        let head = PREAMBLE.repeat(2);
        assert!(head.encode_utf16().count() > 160);
        let one = paused_row(
            "task_1",
            &format!("{head}\n\nGame A: a match-three puzzle."),
        );
        let two = paused_row("task_2", &format!("{head}\n\nGame B: a tower defence."));
        assert_eq!(
            resumed_after_rearm(vec![one, two]).await,
            ["task_1", "task_2"]
        );
    });
}

#[test]
fn while_the_same_mission_under_a_retrys_progress_block_is_still_one_mission_guard() {
    virtual_run(async {
        let one = paused_row("task_1", BUILD);
        let two = paused_row(
            "task_2",
            &format!(
                "{BUILD}\n\nPREVIOUS ATTEMPT PROGRESS (verify before redoing any of it):\nFiles the previous attempt already created/modified:\n- Assets/A.cs"
            ),
        );
        assert_eq!(resumed_after_rearm(vec![one, two]).await, ["task_1"]);
    });
}

#[test]
fn resumes_the_paused_mission_90_s_after_boot() {
    virtual_run(async {
        let h = paused_harness(vec![paused_row("task_1", BUILD)], Vec::new(), false);
        h.rearm();
        advance(89_000.0).await;
        assert!(h.resumed().is_empty());
        advance(2_000.0).await;
        assert_eq!(h.resumed(), ["task_1"]);
    });
}

#[test]
fn does_not_resume_when_the_mission_already_continues_under_another_live_task_with_the_same_prompt()
{
    virtual_run(async {
        let mut live = mission("task_9", BUILD);
        live.status = TaskStatus::Executing;
        let h = paused_harness(vec![paused_row("task_1", BUILD)], vec![live], false);
        h.rearm();
        advance(95_000.0).await;
        assert!(h.resumed().is_empty());
    });
}

#[test]
fn leaves_a_cancelled_lineage_alone_and_resumes_every_distinct_mission_in_a_chat_codex_2026_09_11_m_10()
 {
    virtual_run(async {
        let h = paused_harness(vec![paused_row("task_1", BUILD)], Vec::new(), true);
        h.rearm();
        advance(95_000.0).await;
        assert!(h.resumed().is_empty());
        // Two different unfinished missions in one chat are both continued.
        let second = paused_harness(
            vec![
                paused_row("task_1", BUILD),
                paused_row("task_2", "Mission: other"),
            ],
            Vec::new(),
            false,
        );
        second.rearm();
        advance(95_000.0 + 60_000.0).await;
        assert_eq!(second.resumed(), ["task_1", "task_2"]);
    });
}

// A blocked mission without a retry marker is re-armed too, and a restart does not spend a
// mission retry.

/// The harness whose manager lists `rows` as recoverable, its row reads answering nothing.
fn harness(rows: Vec<Task>) -> Harness {
    let fake = Fake::new(Vec::new());
    fake.handle(|h| {
        h.list_recoverable_tasks = Some(Rc::new(move |_| rows.clone()));
        h.get_status = Some(Rc::new(|_, _| None));
        h.find_lineage_root_id = Some(Rc::new(|_, _| None));
    });
    let h = stubbed(fake, false);
    h.executor.stub_methods(|m| m.no_lineage_tip = true);
    h
}

fn reads(h: &Harness, rows: Vec<Task>) {
    h.fake.handle(|m| {
        m.get_status = Some(Rc::new(move |_, id| {
            rows.iter().find(|r| r.id == id).cloned()
        }));
    });
}

const UNAVAILABLE: &str =
    "Blocked: [goal_1] blocked:provider_unavailable  Skipped: dependency failed";

#[test]
fn retries_a_mission_blocked_with_a_plain_reason_from_attempt_1() {
    virtual_run(async {
        let h = harness(vec![blocked("task_1", "Mission: build", UNAVAILABLE)]);
        h.rearm();
        advance(90_000.0 + 31_000.0).await;
        assert_eq!(h.retried(), ["task_1"]);
        assert!(matches(&h.blocks()[0], r"Auto-retry 1\/10"));
    });
}

#[test]
fn two_blocked_missions_with_the_same_160_character_head_are_both_re_armed_audit_02_6() {
    virtual_run(async {
        let head = PREAMBLE.repeat(2);
        let row = |id: &str, tail: &str| blocked(id, &format!("{head}\n\n{tail}"), UNAVAILABLE);
        let h = harness(vec![
            row("task_1", "Game A: a match-three puzzle."),
            row("task_2", "Game B: a tower defence."),
        ]);
        h.rearm();
        advance(90_000.0 + 31_000.0 + 60_000.0).await;
        assert_eq!(h.retried(), ["task_1", "task_2"]);
    });
}

#[test]
fn leaves_a_mission_that_is_waiting_on_a_person_alone() {
    virtual_run(async {
        let h = harness(vec![blocked(
            "task_1",
            "Mission: build",
            "Paused on a question for you. Reply here with your answer and the work continues.",
        )]);
        h.rearm();
        advance(90_000.0 + 31_000.0).await;
        assert!(h.retried().is_empty());
    });
}

fn blocked_at(attempt: u32, carry: u32) -> Task {
    blocked(
        "task_1",
        BUILD,
        &format!(
            "Transient failure — keep-alive re-armed after restart. Auto-retry {attempt}/10 in ~600s. Restart re-arm — failure retries still at {carry}/10."
        ),
    )
}

/// A row of the mission as the restart reader finds it.
fn row_of(id: &str, status: TaskStatus, result: &str, parent: Option<&str>) -> Task {
    with(id, |t| {
        t.prompt = BUILD.into();
        t.status = status;
        t.result = (!result.is_empty()).then(|| result.into());
        t.parent_id = parent.map(str::to_owned);
    })
}

#[test]
fn carries_the_failure_count_instead_of_walking_it_up_one_per_boot_and_still_resubmits() {
    virtual_run(async {
        let h = harness(vec![blocked_at(9, 8)]);
        h.rearm();
        advance(90_000.0 + 1_000.0).await;
        assert!(h.blocks()[0].contains("Restart re-arm — failure retries still at 8/10."));
        assert_eq!(h.spent(), Some(8.0));
        // The re-arm is only worth anything if the mission actually goes back in.
        advance(601_000.0).await;
        assert_eq!(h.retried(), ["task_1"]);
    });
}

#[test]
fn a_shutdown_notice_does_not_replenish_the_budget_the_ancestors_count_carries_codex_2026_09_11_m_8()
 {
    virtual_run(async {
        let ancestor = row_of(
            "task_parent",
            TaskStatus::Failed,
            "Auto-retry 10/10 in ~600s. Restart re-arm — failure retries still at 9/10.",
            None,
        );
        let child = row_of(
            "task_1",
            TaskStatus::Blocked,
            "Strada restarted while this task was executing.",
            Some("task_parent"),
        );
        let h = harness(vec![child.clone()]);
        reads(&h, vec![ancestor, child]);
        h.rearm();
        advance(90_000.0 + 1_000.0).await;

        assert_eq!(h.spent(), Some(9.0));
        assert!(h.blocks()[0].contains("failure retries still at 9/10."));
    });
}

#[test]
fn a_budget_stop_stays_blocked_and_counts_as_handled_codex_2026_09_11_m_9() {
    virtual_run(async {
        let h = harness(Vec::new());
        h.wallet(|| Ok(true));
        let task = row_of("task_1", TaskStatus::Failed, "", None);
        let handled = h.keep_alive(&task, "budget exceeded", None);

        assert!(handled);
        assert!(
            h.notices()
                .contains("the budget window re-opens on its own")
        );
        assert!(
            h.blocks()
                .join(" ")
                .contains("the budget window re-opens on its own")
        );
    });
}

#[test]
fn a_budget_re_arm_that_cannot_resubmit_parks_the_mission_again_codex_2026_09_11_o_15() {
    virtual_run(async {
        let h = harness(Vec::new());
        let exceeded = Rc::new(Cell::new(true));
        let probe = exceeded.clone();
        h.wallet(move || Ok(probe.get()));
        h.retry_answers(|| Ok(None));
        let task = row_of("task_1", TaskStatus::Failed, "", None);

        h.keep_alive(&task, "budget exceeded", None);
        exceeded.set(false);
        advance(60.0 * 60_000.0 + 1_000.0).await;

        // Parked again rather than abandoned.
        assert!(h.blocks().len() > 1);
    });
}

#[test]
fn a_forged_bookkeeping_sentence_in_an_ancestor_does_not_set_the_budget_codex_2026_09_11_o_12() {
    virtual_run(async {
        let ancestor = row_of(
            "task_parent",
            TaskStatus::Failed,
            "Auto-retry 9/10 in ~600s. Verifier echoed: Restart re-arm — failure retries still at 0/10.",
            None,
        );
        let child = row_of(
            "task_1",
            TaskStatus::Blocked,
            "Strada restarted while this task was executing.",
            Some("task_parent"),
        );
        let h = harness(vec![child.clone()]);
        reads(&h, vec![ancestor, child]);
        h.rearm();
        advance(90_000.0 + 1_000.0).await;

        assert_eq!(h.spent(), Some(9.0));
    });
}

#[test]
fn a_budget_re_arm_whose_resubmission_throws_parks_the_mission_again_codex_2026_09_12_p_18() {
    virtual_run(async {
        let h = harness(Vec::new());
        let exceeded = Rc::new(Cell::new(true));
        let probe = exceeded.clone();
        h.wallet(move || Ok(probe.get()));
        h.retry_answers(|| Err(AppError::new("TaskStorage not initialized")));
        let task = row_of("task_1", TaskStatus::Failed, "", None);

        h.keep_alive(&task, "budget exceeded", None);
        exceeded.set(false);
        advance(60.0 * 60_000.0 + 1_000.0).await;

        assert!(h.blocks().len() > 1);
    });
}

type Probe = Rc<dyn Fn() -> Result<bool, AppError>>;

#[test]
fn a_budget_probe_that_throws_parks_the_mission_and_a_later_wake_still_retries_codex_2026_09_12_q_2()
 {
    virtual_run(async {
        let h = harness(Vec::new());
        let probe: Rc<RefCell<Probe>> = Rc::new(RefCell::new(Rc::new(|| {
            Err(AppError::new("TaskStorage not initialized"))
        })));
        let asked = probe.clone();
        h.wallet(move || {
            let answer = asked.borrow().clone();
            answer()
        });
        let task = row_of("task_1", TaskStatus::Failed, "", None);

        h.keep_alive(&task, "budget exceeded", None);
        let before = h.blocks().len();
        advance(60.0 * 60_000.0 + 1_000.0).await;

        // The unanswerable probe parked the mission again...
        assert!(h.blocks().len() > before);
        assert!(h.retried().is_empty());

        // ...and the next wake, with the budget readable again, resumes it.
        *probe.borrow_mut() = Rc::new(|| Ok(false));
        advance(60.0 * 60_000.0 + 1_000.0).await;

        assert_eq!(h.retried(), ["task_1"]);
    });
}

#[test]
fn an_escalation_records_itself_so_the_caller_does_not_overwrite_it_codex_2026_09_11_o_14() {
    virtual_run(async {
        let h = harness(Vec::new());
        h.set_spent(10.0);
        let task = row_of("task_1", TaskStatus::Failed, "", None);
        let kept = h.keep_alive(&task, "blocked:provider_unavailable", None);
        assert!(!kept);
        assert!(h.notices().contains("MISSION STOPPED"));
        assert!(h.executor.keep_alive_escalated_for_tests());
    });
}

#[test]
fn does_not_escalate_a_real_failure_that_is_still_under_the_cap() {
    virtual_run(async {
        let h = harness(Vec::new());
        h.set_spent(3.0);
        let task = row_of("task_1", TaskStatus::Failed, "", None);
        let kept = h.keep_alive(&task, "compile failed: CS1002", None);
        assert!(kept);
        assert!(!h.notices().contains("MISSION STOPPED"));
        assert!(matches(&h.blocks()[0], r"Auto-retry 4\/10"));
        assert!(!h.blocks()[0].contains("Restart re-arm"));
        assert_eq!(h.spent(), Some(4.0));
    });
}

#[test]
fn a_continuation_during_the_backoff_does_not_refill_the_budget_e_4() {
    virtual_run(async {
        let h = harness(Vec::new());
        h.set_spent(8.0);
        let task = row_of("task_1", TaskStatus::Blocked, "", None);
        let other = row_of("task_2", TaskStatus::Executing, "", None);
        h.fake
            .handle(|m| m.list_tasks = Some(Rc::new(move |_, _| vec![other.clone()])));
        h.keep_alive(&task, "worker crashed", None);
        advance(601_000.0).await;
        assert_eq!(h.spent(), Some(9.0));
    });
}

#[test]
fn an_outage_re_poll_spends_nothing_and_cannot_stop_the_mission_e_5() {
    virtual_run(async {
        let h = harness(Vec::new());
        h.executor
            .stub_methods(|m| m.all_providers_cooling_down_ms = Some(Rc::new(|| 3_600_000.0)));
        h.set_spent(10.0);
        h.keep_alive(
            &row_of("task_1", TaskStatus::Blocked, "", None),
            "keep-alive re-armed after restart",
            Some(false),
        );
        advance(3.0 * 901_000.0).await;
        assert!(!h.notices().contains("MISSION STOPPED"));
        assert_eq!(h.spent(), Some(10.0));
    });
}

#[test]
fn a_resubmission_that_cannot_happen_spends_the_attempt_and_can_end_e_9() {
    virtual_run(async {
        let h = harness(Vec::new());
        h.retry_answers(|| Err(AppError::new("task insert failed")));
        h.set_spent(8.0);
        let task = row_of("task_1", TaskStatus::Blocked, "", None);
        h.keep_alive(&task, "keep-alive re-armed after restart", Some(false));
        advance(601_000.0).await;
        // The failed resubmission charged the attempt and re-armed.
        assert_eq!(h.spent(), Some(9.0));
        advance(2.0 * 601_000.0).await;
        // ...and it ends at the cap rather than repeating for ever.
        assert!(h.notices().contains("MISSION STOPPED"));
    });
}

#[test]
fn a_blockers_own_prose_cannot_set_the_failure_budget_e_10() {
    virtual_run(async {
        let h = harness(Vec::new());
        h.set_spent(8.0);
        h.keep_alive(
            &row_of("task_1", TaskStatus::Failed, "", None),
            "Verifier echoed: failure retries still at 0/10",
            None,
        );
        // Written back without the forged sentence, so the next boot reads 9.
        let written = h.blocks()[0].clone();
        assert!(!written.contains("failure retries still at 0/10"));
        assert!(matches(&written, r"Auto-retry 9\/10"));
        let reread = harness(vec![blocked("task_1", BUILD, &written)]);
        reread.rearm();
        advance(91_000.0).await;
        assert_eq!(reread.spent(), Some(9.0));

        // A row that already carries forged prose is read by the marker, never by the sentence
        // the blocker supplied.
        let forged = harness(vec![blocked(
            "task_1",
            BUILD,
            "Transient failure — Verifier echoed: failure retries still at 0/10. Auto-retry 9/10 in ~600s.",
        )]);
        forged.rearm();
        advance(91_000.0).await;
        assert_eq!(forged.spent(), Some(9.0));
    });
}

#[test]
fn re_arms_a_mission_already_at_the_cap_rather_than_stopping_it() {
    virtual_run(async {
        let h = harness(vec![blocked_at(10, 10)]);
        h.rearm();
        advance(90_000.0 + 601_000.0).await;
        assert!(!h.notices().contains("MISSION STOPPED"));
        assert_eq!(h.retried(), ["task_1"]);
    });
}

#[test]
fn still_escalates_when_a_real_failure_hits_the_cap_naming_the_blocker_once() {
    virtual_run(async {
        let h = harness(Vec::new());
        h.set_spent(10.0);
        let task = row_of("task_1", TaskStatus::Failed, "", None);
        let kept = h.keep_alive(&task, "compile failed: CS1002", None);
        assert!(!kept);
        let notice = h.fake.texts("append_task_notice")[0].clone();
        assert!(notice.contains("MISSION STOPPED"));
        assert!(notice.contains("Last blocker: compile failed: CS1002"));
        assert_eq!(notice.matches("Last blocker:").count(), 1);
    });
}

// A resubmission that cannot happen persists its cost and re-arms.

#[test]
fn writes_the_spent_attempt_into_the_block_text_every_round_and_ends_at_the_cap() {
    virtual_run(async {
        let h = harness(Vec::new());
        h.retry_answers(|| Err(AppError::new("task insert failed")));
        h.set_spent(8.0);
        let task = row_of("task_1", TaskStatus::Blocked, "", None);
        h.keep_alive(&task, "keep-alive re-armed after restart", Some(false));
        advance(4.0 * 601_000.0).await;
        let mut re = RegExp::from_str(r"Auto-retry (\d+)\/10", "").unwrap();
        let carried: Vec<String> = h
            .blocks()
            .iter()
            .filter_map(|b| {
                let units: Vec<u16> = b.encode_utf16().collect();
                let (from, to) = re.exec(&units)?.captures.get(1).copied().flatten()?;
                Some(String::from_utf16_lossy(&units[from..to]))
            })
            .collect();
        // 9 for the restart re-arm itself, 9 again for the first charged attempt, 10 for the
        // next one, and then the cap reports instead of blocking again.
        assert_eq!(carried, ["9", "9", "10"]);
        assert!(h.notices().contains("MISSION STOPPED"));
        // ...and the restart reader sees the spent count, not the carried one.
        assert!(
            !h.blocks()
                .last()
                .unwrap()
                .contains("failure retries still at 8/10")
        );
    });
}

// A mission stopped by the budget comes back when the window drains.

const STOPPED_ON_BUDGET: &str = "Transient failure — worker crashed. Auto-retry 4/10 in ~600s.\n\nMISSION STOPPED — needs you. Budget limit reached after 4 automatic retries — stopping is the contract, not a crash. Last blocker: worker crashed (the budget window re-opens on its own)";
const STOPPED_FOR_GOOD: &str = "Transient failure — worker crashed. Auto-retry 10/10 in ~600s.\n\nMISSION STOPPED — needs you. Persistently failing after 10 automatic retries; this needs a human decision before work can continue. Last blocker: worker crashed";

fn budget_harness(rows: Vec<Task>, exceeded: bool) -> Harness {
    let h = harness(rows);
    h.wallet(move || Ok(exceeded));
    h
}

#[test]
fn re_arms_it_once_the_budget_is_back_and_leaves_it_alone_while_the_wall_stands() {
    virtual_run(async {
        let on_budget = || vec![blocked("task_1", BUILD, STOPPED_ON_BUDGET)];
        let drained = budget_harness(on_budget(), false);
        drained.rearm();
        advance(91_000.0).await;
        assert!(drained.blocks().join(" ").contains("Auto-retry"));

        // While the wall stands the mission is left exactly as it is.
        let still_walled = budget_harness(on_budget(), true);
        still_walled.rearm();
        advance(91_000.0).await;
        assert!(still_walled.blocks().is_empty());
        assert_eq!(still_walled.fake.count("append_task_notice"), 0);

        // A stop that needs a person is still left alone, budget or not.
        let human = budget_harness(vec![blocked("task_1", BUILD, STOPPED_FOR_GOOD)], false);
        human.rearm();
        advance(91_000.0).await;
        assert!(human.blocks().is_empty());
    });
}

#[test]
fn writes_the_marker_that_makes_the_next_boot_able_to_tell_the_two_apart() {
    virtual_run(async {
        let h = budget_harness(Vec::new(), true);
        let task = row_of("task_1", TaskStatus::Failed, "", None);
        h.keep_alive(&task, "worker crashed", None);
        let notice = h.fake.texts("append_task_notice")[0].clone();
        assert!(notice.contains("MISSION STOPPED"));
        assert!(notice.contains("budget window re-opens on its own"));

        // A stop that is not about the budget carries no such promise.
        let ordinary = budget_harness(Vec::new(), false);
        ordinary.set_spent(10.0);
        ordinary.keep_alive(&task, "compile failed: CS1002", None);
        let notice = ordinary.fake.texts("append_task_notice")[0].clone();
        assert!(notice.contains("MISSION STOPPED"));
        assert!(!notice.contains("budget window re-opens on its own"));
    });
}
