//! `daemon/real-tree-guardian.test.ts`.

#![allow(clippy::unwrap_used)]

mod units_dmn2;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::traits::{
    TaskControl, TaskControlSubmitOptions, TaskControlSubmitOptionsSupervisorMode,
};
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::real_tree_guardian::{
    GuardianMessenger, RealTreeGuardian, RealTreeGuardianOptions, RealTreeVerifier, VerifierAnswer,
    compact_compile_detail,
};
use sb_js::JsString;
use units_dmn2::{Calls, Log, advance, matches, string, test};

/// `makeTaskManager()`.
#[derive(Default)]
struct Manager {
    active: Cell<bool>,
    status: Cell<Option<TaskStatus>>,
    submitted: RefCell<Vec<(String, TaskControlSubmitOptions)>>,
    cancelled: RefCell<Vec<String>>,
}

impl Manager {
    fn with(active: bool, status: Option<TaskStatus>) -> Rc<Manager> {
        let manager = Manager::default();
        manager.active.set(active);
        manager.status.set(status);
        Rc::new(manager)
    }

    fn new() -> Rc<Manager> {
        Manager::with(false, None)
    }

    fn submitted(&self) -> usize {
        self.submitted.borrow().len()
    }

    fn prompt(&self, at: usize) -> String {
        self.submitted.borrow()[at].0.clone()
    }

    fn cancelled(&self) -> Vec<String> {
        self.cancelled.borrow().clone()
    }
}

fn task(status: TaskStatus) -> Task {
    Task {
        estimated_cost_usd: None,
        id: "task_fix1".into(),
        chat_id: "daemon".to_owned(),
        channel_type: "daemon".to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: "task".into(),
        status,
        prompt: "".into(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at: 0.0,
        updated_at: 0.0,
        cancel_reason: None,
        completed_at: None,
        parent_id: None,
        origin: None,
        trigger_name: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_tree: None,
        force_shared_planning: None,
        user_content: None,
        attachments: None,
        orchestrator: None,
    }
}

impl TaskControl for Manager {
    fn submit(
        &self,
        _chat_id: String,
        _channel_type: String,
        prompt: String,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        self.submitted.borrow_mut().push((prompt, options.unwrap()));
        Ok(task(TaskStatus::Pending))
    }

    fn get_status(&self, _id: String) -> Result<Option<Task>, AppError> {
        Ok(self.status.get().map(task))
    }

    fn list_active_tasks(&self, _chat_id: String) -> Result<Vec<Task>, AppError> {
        unreachable!("the guardian lists no tasks")
    }

    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        unreachable!("the guardian lists no tasks")
    }

    fn fail(&self, _task_id: String, _error: String) -> Result<(), AppError> {
        unreachable!("the guardian fails no task")
    }

    fn cancel(&self, id: String) -> Result<(), AppError> {
        self.cancelled.borrow_mut().push(id);
        Ok(())
    }

    fn has_active_foreground_tasks(&self) -> Result<bool, AppError> {
        Ok(self.active.get())
    }
}

type Answer = Result<VerifierAnswer, AppError>;

fn answer(ok: bool, ran: Option<bool>, detail: &str) -> Answer {
    Ok(VerifierAnswer {
        ok,
        detail: JsString::from(detail),
        ran,
    })
}

/// A `vi.fn` verifier and how often it was called.
struct Verifier {
    call: RealTreeVerifier,
    calls: Rc<Cell<usize>>,
}

fn verifier(answers: impl FnMut() -> Answer + 'static) -> Verifier {
    let calls: Rc<Cell<usize>> = Rc::default();
    let counted = calls.clone();
    let answers = RefCell::new(answers);
    let call: RealTreeVerifier = Rc::new(move |_root: String| {
        counted.set(counted.get() + 1);
        let answer = (answers.borrow_mut())();
        let out: LocalFuture<'static, Answer> = Box::pin(async move { answer });
        out
    });
    Verifier { call, calls }
}

/// `mockResolvedValue({ ok, ran, detail })`.
fn always(ok: bool, ran: Option<bool>, detail: &'static str) -> Verifier {
    verifier(move || answer(ok, ran, detail))
}

fn options(manager: &Rc<Manager>, verify: &Verifier) -> RealTreeGuardianOptions {
    RealTreeGuardianOptions {
        task_manager: manager.clone(),
        verify: verify.call.clone(),
        play: None,
        project_root: "/p".to_owned(),
        messenger: None,
        chat_id: None,
        interval_ms: None,
        now: None,
        first_check_delay_ms: None,
        write_back_check_delay_ms: None,
    }
}

fn guardian(options: RealTreeGuardianOptions) -> RealTreeGuardian {
    RealTreeGuardian::new(options)
}

#[derive(Clone, Default)]
struct Messages(Calls<String>);

impl Messages {
    fn messenger(&self) -> Option<GuardianMessenger> {
        let kept = self.0.clone();
        Some(Rc::new(move |_chat: String, note: JsString| {
            kept.borrow_mut().push(note.to_string_lossy());
            let sent: LocalFuture<'static, Result<(), AppError>> = Box::pin(async { Ok(()) });
            sent
        }))
    }

    fn all(&self) -> Vec<String> {
        self.0.borrow().clone()
    }

    fn len(&self) -> usize {
        self.0.borrow().len()
    }

    fn naming(&self, part: &str) -> Vec<String> {
        let mut all = self.all();
        all.retain(|m| m.contains(part));
        all
    }
}

/// A clock the test moves.
#[derive(Clone)]
struct Clock(Rc<Cell<f64>>);

impl Clock {
    fn at(t: f64) -> Clock {
        Clock(Rc::new(Cell::new(t)))
    }

    fn pass(&self, ms: f64) {
        self.0.set(self.0.get() + ms);
    }

    fn get(&self) -> f64 {
        self.0.get()
    }

    fn now(&self) -> Option<Rc<dyn Fn() -> f64>> {
        let t = self.0.clone();
        Some(Rc::new(move || t.get()))
    }
}

/// `let n = 0; () => Date.now() + (n++) * 60 * 60_000`.
fn past_every_backoff() -> Option<Rc<dyn Fn() -> f64>> {
    let n = Cell::new(0.0);
    Some(Rc::new(move || {
        let at = sb_rt::date_now() + n.get() * 60.0 * MIN;
        n.set(n.get() + 1.0);
        at
    }))
}

const MIN: f64 = 60_000.0;

async fn tick(guardian: &RealTreeGuardian) {
    guardian.tick(false).await.unwrap();
}

/// `tick({ ignoreForeground: true })`.
async fn check(guardian: &RealTreeGuardian) {
    guardian.tick(true).await.unwrap();
}

fn greens(log: &Log) -> usize {
    log.at("info")
        .iter()
        .filter(|line| string(line, "message").unwrap().contains("tree is green"))
        .count()
}

#[test]
fn does_nothing_while_sprint_work_is_running() {
    test(|_log| async {
        let manager = Manager::with(true, None);
        let verify = always(false, None, "error CS0101");
        let guardian = guardian(options(&manager, &verify));

        tick(&guardian).await;
        assert_eq!(manager.submitted(), 0);
    });
}

#[test]
fn a_verifier_that_cannot_run_is_reported_not_swallowed_warn_with_the_reason_escalate_after_4_blind_ticks_audited_2026_09_02()
 {
    test(|log| async move {
        let manager = Manager::new();
        let messages = Messages::default();
        let detail = "unity_verify_change is not registered — verification skipped";
        let once: Rc<Cell<bool>> = Rc::default();
        let green_once = once.clone();
        let verify = verifier(move || {
            if green_once.replace(false) {
                answer(true, Some(true), "compile ok")
            } else {
                answer(true, Some(false), detail)
            }
        });
        let guardian = guardian(RealTreeGuardianOptions {
            messenger: messages.messenger(),
            ..options(&manager, &verify)
        });

        tick(&guardian).await;
        // The first blind tick is logged with the verifier's own reason.
        assert!(log.at("warn").iter().any(|line| {
            matches(
                &string(line, "message").unwrap(),
                "could not (run|verify)",
                "i",
            ) && string(line, "detail").as_deref() == Some(detail)
                && line.get("consecutive").map(sb_replay::to_number) == Some(1.0)
        }));

        tick(&guardian).await;
        tick(&guardian).await;
        assert_eq!(messages.len(), 0);

        tick(&guardian).await; // 4th consecutive blind tick: escalate once
        assert_eq!(messages.len(), 1);
        assert!(messages.all()[0].contains(detail));
        assert!(messages.all()[0].contains('4'));

        tick(&guardian).await; // 5th: no repeat spam
        assert_eq!(messages.len(), 1);
        assert_eq!(manager.submitted(), 0);

        // A verdict that actually ran resets the streak; a new blind streak reports again.
        once.set(true);
        tick(&guardian).await;
        for _ in 0..4 {
            tick(&guardian).await;
        }
        assert_eq!(messages.len(), 2);
    });
}

#[test]
fn does_nothing_on_a_green_tree() {
    test(|_log| async {
        let manager = Manager::new();
        let verify = always(true, None, "compile ok");
        let guardian = guardian(options(&manager, &verify));

        tick(&guardian).await;
        assert_eq!(manager.submitted(), 0);
    });
}

#[test]
fn on_red_submits_one_lease_free_fix_task_with_the_error_list_then_goes_quiet() {
    test(|_log| async {
        let manager = Manager::new();
        let messages = Messages::default();
        let verify = always(false, None, "LedgerEntry.cs(41,9): error CS0101");
        let guardian = guardian(RealTreeGuardianOptions {
            messenger: messages.messenger(),
            now: Clock::at(0.0).now(),
            ..options(&manager, &verify)
        });

        tick(&guardian).await;
        assert_eq!(manager.submitted(), 1);
        assert!(manager.prompt(0).contains("CS0101"));
        {
            let submitted = manager.submitted.borrow();
            let options = &submitted[0].1;
            assert_eq!(options.workspace_policy.as_deref(), Some("none"));
            assert!(matches!(
                options.supervisor_mode,
                Some(TaskControlSubmitOptionsSupervisorMode::Off)
            ));
            assert_eq!(options.origin.map(|o| o.as_str()), Some("daemon"));
        }
        assert_eq!(messages.len(), 1);

        // Quiet period: a second tick must not submit again even while still red.
        tick(&guardian).await;
        assert_eq!(manager.submitted(), 1);
    });
}

#[test]
fn does_not_stack_a_second_fix_while_the_first_is_still_executing() {
    test(|_log| async {
        let manager = Manager::new();
        let clock = Clock::at(0.0);
        let verify = always(false, None, "error CS");
        let guardian = guardian(RealTreeGuardianOptions {
            now: clock.now(),
            ..options(&manager, &verify)
        });

        tick(&guardian).await;
        assert_eq!(manager.submitted(), 1);

        // Past the quiet period, but the fix is still running.
        clock.pass(11.0 * MIN);
        manager.status.set(Some(TaskStatus::Executing));
        tick(&guardian).await;
        assert_eq!(manager.submitted(), 1);

        // Fix settled; next tick re-verifies (still red, so a second fix).
        manager.status.set(Some(TaskStatus::Completed));
        tick(&guardian).await;
        assert_eq!(manager.submitted(), 2);
    });
}

#[test]
fn note_write_back_verifies_despite_active_foreground_work_and_submits_the_fix_on_red() {
    test(|_log| async {
        let manager = Manager::with(true, None);
        let verify = always(
            false,
            None,
            "error CS0117: 'IModuleBuilder' does not contain a definition for 'RegisterSystem'",
        );
        let guardian = guardian(RealTreeGuardianOptions {
            write_back_check_delay_ms: Some(5_000.0),
            ..options(&manager, &verify)
        });
        // The periodic tick still yields to the sprint.
        tick(&guardian).await;
        assert_eq!(verify.calls.get(), 0);

        guardian.note_write_back("write-back of task_x");
        advance(5_000.0).await;
        assert_eq!(verify.calls.get(), 1);
        assert_eq!(manager.submitted(), 1);
        assert!(manager.prompt(0).contains("RegisterSystem"));
        guardian.stop();
    });
}

#[test]
fn start_looks_once_shortly_after_boot_before_the_first_periodic_tick() {
    test(|_log| async {
        let manager = Manager::with(true, None);
        let verify = always(true, None, "");
        let guardian = guardian(RealTreeGuardianOptions {
            interval_ms: Some(15.0 * MIN),
            first_check_delay_ms: Some(2.0 * MIN),
            ..options(&manager, &verify)
        });
        guardian.start();
        advance(2.0 * MIN + 10.0).await;
        assert_eq!(verify.calls.get(), 1);
        guardian.stop();
    });
}

/// `runSequence(counts)`: a distinct error list each round, like a thrashing repair.
async fn run_sequence(counts: &'static [u32]) -> Vec<String> {
    let manager = Manager::new();
    let messages = Messages::default();
    let mut i = 0;
    let verify = verifier(move || {
        let count = counts[i.min(counts.len() - 1)];
        i += 1;
        answer(
            false,
            Some(true),
            &format!(
                "Headless compile failed with {count} error(s). CS{}",
                1000 + i
            ),
        )
    });
    let guardian = guardian(RealTreeGuardianOptions {
        messenger: messages.messenger(),
        now: past_every_backoff(),
        ..options(&manager, &verify)
    });
    for _ in 0..counts.len() {
        tick(&guardian).await;
    }
    messages.all()
}

#[test]
fn escalates_instead_of_looping_when_the_error_count_never_improves() {
    test(|_log| async {
        let messages = run_sequence(&[9, 14, 14, 12, 15, 11]).await;
        let escalation = messages.iter().find(|m| m.contains("NOT converging"));
        assert!(escalation.unwrap().contains("9 error(s)"));
    });
}

#[test]
fn keeps_working_while_each_attempt_beats_the_last() {
    test(|_log| async {
        // Real progress must never be mistaken for thrashing.
        let messages = run_sequence(&[16, 12, 8, 5, 2]).await;
        assert!(!messages.iter().any(|m| m.contains("NOT converging")));
    });
}

#[test]
fn a_verdict_naming_no_count_leaves_the_old_fingerprint_rule_in_charge() {
    test(|_log| async {
        let manager = Manager::new();
        let messages = Messages::default();
        let verify = always(false, Some(true), "error CS0101: duplicate type");
        let guardian = guardian(RealTreeGuardianOptions {
            messenger: messages.messenger(),
            now: past_every_backoff(),
            ..options(&manager, &verify)
        });
        for _ in 0..5 {
            tick(&guardian).await;
        }
        // Same text every round: the fingerprint guard is the one that fires.
        assert!(!messages.naming("same errors persist").is_empty());
        assert!(messages.naming("NOT converging").is_empty());
    });
}

#[test]
fn notes_a_steady_green_at_most_hourly_but_at_least_hourly() {
    test(|log| async move {
        let manager = Manager::new();
        let messages = Messages::default();
        let clock = Clock::at(1_000_000.0);
        let verify = always(true, Some(true), "0 errors");
        let guardian = guardian(RealTreeGuardianOptions {
            messenger: messages.messenger(),
            now: clock.now(),
            ..options(&manager, &verify)
        });

        tick(&guardian).await;
        assert_eq!(greens(&log), 1);

        // A second tick minutes later must not spam.
        clock.pass(15.0 * MIN);
        tick(&guardian).await;
        assert_eq!(greens(&log), 1);

        // An hour on, it says it is still alive.
        clock.pass(60.0 * MIN);
        tick(&guardian).await;
        assert_eq!(greens(&log), 2);
    });
}

#[test]
fn announces_the_recovery_when_a_red_tree_turns_green() {
    test(|_log| async {
        let manager = Manager::new();
        let messages = Messages::default();
        let green: Rc<Cell<bool>> = Rc::default();
        let is_green = green.clone();
        let verify = verifier(move || {
            if is_green.get() {
                answer(true, Some(true), "0 errors")
            } else {
                answer(false, Some(true), "Headless compile failed with 4 error(s)")
            }
        });
        let t = Cell::new(1_000_000.0);
        let guardian = guardian(RealTreeGuardianOptions {
            messenger: messages.messenger(),
            now: Some(Rc::new(move || {
                t.set(t.get() + 60.0 * MIN);
                t.get()
            })),
            ..options(&manager, &verify)
        });

        tick(&guardian).await; // red
        green.set(true);
        tick(&guardian).await; // green again

        assert!(!messages.naming("compiles again").is_empty());
    });
}

const FOUR: &str = "Headless compile failed with 4 error(s)";
const SEVEN: &str = "Headless compile failed with 7 error(s)";

#[test]
fn cancels_a_fix_task_that_overran_and_counts_it_as_no_progress() {
    test(|_log| async {
        let manager = Manager::with(false, Some(TaskStatus::Executing));
        let clock = Clock::at(1_000_000.0);
        let verify = always(false, Some(true), FOUR);
        let guardian = guardian(RealTreeGuardianOptions {
            now: clock.now(),
            ..options(&manager, &verify)
        });

        tick(&guardian).await; // submits fix task
        clock.pass(10.0 * MIN);
        tick(&guardian).await; // still young: left alone
        assert!(manager.cancelled().is_empty());

        clock.pass(60.0 * MIN); // past the budget
        tick(&guardian).await;
        assert_eq!(manager.cancelled().len(), 1);
    });
}

#[test]
fn leaves_a_fix_task_alone_while_it_is_within_budget() {
    test(|_log| async {
        let manager = Manager::with(false, Some(TaskStatus::Executing));
        let clock = Clock::at(1_000_000.0);
        let verify = always(false, Some(true), FOUR);
        let guardian = guardian(RealTreeGuardianOptions {
            now: clock.now(),
            ..options(&manager, &verify)
        });

        tick(&guardian).await;
        for _ in 0..4 {
            clock.pass(10.0 * MIN);
            tick(&guardian).await;
        }
        // 40 minutes: a real fix deserves the room.
        assert!(manager.cancelled().is_empty());
    });
}

#[test]
fn does_not_spend_the_budget_on_queue_time_a_fix_still_pending_behind_sprint_work_is_neither_cancelled_nor_counted()
 {
    test(|_log| async {
        let manager = Manager::with(true, Some(TaskStatus::Pending));
        let messages = Messages::default();
        let clock = Clock::at(1_000_000.0);
        let verify = always(false, Some(true), SEVEN);
        let guardian = guardian(RealTreeGuardianOptions {
            messenger: messages.messenger(),
            now: clock.now(),
            ..options(&manager, &verify)
        });

        check(&guardian).await; // red: fix submitted, queued behind the sprint
        assert_eq!(manager.submitted(), 1);
        for _ in 0..9 {
            // three hours of write-back checks
            clock.pass(20.0 * MIN);
            check(&guardian).await;
        }
        assert!(manager.cancelled().is_empty());
        assert_eq!(manager.submitted(), 1);
        let snapshot = guardian.snapshot();
        assert_eq!(snapshot.fix_task_id.as_deref(), Some("task_fix1"));
        assert_eq!(snapshot.attempts_without_progress, 0.0);
        assert!(!snapshot.escalated);
        assert!(messages.naming("NOT converging").is_empty());

        // The sprint ends and the fix starts; its budget starts with it.
        manager.status.set(Some(TaskStatus::Executing));
        clock.pass(5_000.0);
        check(&guardian).await;
        clock.pass(40.0 * MIN);
        check(&guardian).await;
        assert!(manager.cancelled().is_empty());

        clock.pass(10.0 * MIN); // 50 minutes seen running: now it overran
        check(&guardian).await;
        assert_eq!(manager.cancelled(), ["task_fix1"]);
    });
}

/// Green once the flag is set, else red with `red`.
fn compiles(flag: &Rc<Cell<bool>>, red: &'static str) -> Verifier {
    let flag = flag.clone();
    verifier(move || {
        if flag.get() {
            answer(true, Some(true), "compile succeeded")
        } else {
            answer(false, Some(true), red)
        }
    })
}

#[test]
fn keeps_verifying_while_the_fix_waits_in_the_queue_red_is_not_counted_green_withdraws_the_fix_and_announces_the_recovery()
 {
    test(|_log| async {
        let manager = Manager::with(true, Some(TaskStatus::Pending));
        let messages = Messages::default();
        let green: Rc<Cell<bool>> = Rc::default();
        let verify = compiles(&green, SEVEN);
        let clock = Clock::at(1_000_000.0);
        let guardian = guardian(RealTreeGuardianOptions {
            messenger: messages.messenger(),
            now: clock.now(),
            ..options(&manager, &verify)
        });

        check(&guardian).await; // red: fix submitted, queued behind the sprint
        for _ in 0..6 {
            // two hours of write-backs that change nothing
            clock.pass(20.0 * MIN);
            check(&guardian).await;
        }
        assert_eq!(verify.calls.get(), 7);
        let snapshot = guardian.snapshot();
        assert_eq!(snapshot.last_verdict.as_str(), "red");
        assert_eq!(snapshot.last_checked_at, clock.get());
        assert_eq!(snapshot.fix_task_id.as_deref(), Some("task_fix1"));
        assert_eq!(snapshot.fix_attempts, 1.0);
        assert_eq!(snapshot.attempts_without_progress, 0.0);
        assert!(!snapshot.escalated);
        assert_eq!(manager.submitted(), 1);
        assert!(manager.cancelled().is_empty());

        green.set(true); // a sprint write-back heals the tree
        clock.pass(20.0 * MIN);
        check(&guardian).await;
        assert_eq!(manager.cancelled(), ["task_fix1"]); // the queued fix is no longer needed
        let snapshot = guardian.snapshot();
        assert_eq!(snapshot.last_verdict.as_str(), "green");
        assert_eq!(snapshot.last_checked_at, clock.get());
        assert_eq!(snapshot.fix_attempts, 0.0);
        assert_eq!(snapshot.fix_task_id, None);
        assert_eq!(messages.naming("compiles again").len(), 1);
        assert_eq!(manager.submitted(), 1);
    });
}

#[test]
fn a_queued_fix_that_starts_while_the_verdict_is_taken_is_not_withdrawn_by_it() {
    test(|_log| async {
        let manager = Manager::with(true, Some(TaskStatus::Pending));
        let green: Rc<Cell<bool>> = Rc::default();
        let is_green = green.clone();
        let sprint = manager.clone();
        let verify = verifier(move || {
            if !is_green.get() {
                return answer(false, Some(true), SEVEN);
            }
            sprint.status.set(Some(TaskStatus::Executing)); // the sprint ended mid-compile
            answer(true, Some(true), "compile succeeded")
        });
        let clock = Clock::at(1_000_000.0);
        let guardian = guardian(RealTreeGuardianOptions {
            now: clock.now(),
            ..options(&manager, &verify)
        });

        check(&guardian).await;
        green.set(true);
        clock.pass(20.0 * MIN);
        check(&guardian).await;
        assert!(manager.cancelled().is_empty());
        let snapshot = guardian.snapshot();
        assert_eq!(snapshot.last_verdict.as_str(), "green");
        assert_eq!(snapshot.fix_task_id.as_deref(), Some("task_fix1"));
    });
}

#[test]
fn counts_an_overrun_once_two_overrunning_fixes_are_two_attempts_the_third_escalates() {
    test(|_log| async {
        let manager = Manager::with(false, Some(TaskStatus::Executing));
        let messages = Messages::default();
        let clock = Clock::at(1_000_000.0);
        let verify = always(false, Some(true), FOUR);
        let guardian = guardian(RealTreeGuardianOptions {
            messenger: messages.messenger(),
            now: clock.now(),
            ..options(&manager, &verify)
        });
        let overrun = async || {
            clock.pass(15.0 * MIN);
            tick(&guardian).await; // first seen running
            clock.pass(50.0 * MIN);
            tick(&guardian).await; // 50 minutes in: taken back, re-verified
        };

        tick(&guardian).await; // red: the first fix
        overrun().await;
        assert_eq!(manager.cancelled().len(), 1);
        assert_eq!(guardian.snapshot().attempts_without_progress, 1.0);
        overrun().await;
        assert_eq!(manager.cancelled().len(), 2);
        assert_eq!(guardian.snapshot().attempts_without_progress, 2.0);
        assert!(messages.naming("NOT converging").is_empty());
        assert_eq!(manager.submitted(), 3);

        overrun().await;
        let escalation = messages.naming("NOT converging");
        assert_eq!(escalation.len(), 1);
        assert!(escalation[0].contains("3 attempts in a row"));
    });
}

const STUCK: &str = "session 1 never ended after 60 actions";

#[test]
fn a_queued_play_fix_is_played_again_not_withdrawn_by_a_green_compile_and_withdrawn_once_the_game_plays()
 {
    test(|_log| async {
        let manager = Manager::with(true, Some(TaskStatus::Pending));
        let playable: Rc<Cell<bool>> = Rc::default();
        let can_play = playable.clone();
        let play = verifier(move || {
            if can_play.get() {
                answer(true, Some(true), "PLAY-THROUGH OK")
            } else {
                answer(false, Some(true), STUCK)
            }
        });
        let clock = Clock::at(1_000_000.0);
        let verify = always(true, Some(true), "compile succeeded");
        let guardian = guardian(RealTreeGuardianOptions {
            play: Some(play.call.clone()),
            now: clock.now(),
            ..options(&manager, &verify)
        });

        check(&guardian).await; // compiles, cannot be played: play fix queued
        assert_eq!(manager.submitted(), 1);
        clock.pass(30.0 * MIN);
        check(&guardian).await; // still unplayable: the queued fix still has work
        assert_eq!(play.calls.get(), 2);
        assert!(manager.cancelled().is_empty());
        assert_eq!(manager.submitted(), 1);
        let snapshot = guardian.snapshot();
        assert_eq!(snapshot.fix_task_id.as_deref(), Some("task_fix1"));
        assert_eq!(snapshot.play_fix_attempts, 1.0);
        assert_eq!(snapshot.last_play_verdict.as_str(), "failed");

        playable.set(true); // a write-back made it playable
        clock.pass(30.0 * MIN);
        check(&guardian).await;
        assert_eq!(play.calls.get(), 3);
        assert_eq!(manager.cancelled(), ["task_fix1"]);
        assert_eq!(guardian.snapshot().fix_task_id, None);
        assert_eq!(guardian.snapshot().last_play_verdict.as_str(), "ok");
        assert_eq!(manager.submitted(), 1);
    });
}

const TWO: &str = "Headless compile failed with 2 error(s)";

#[test]
fn a_queued_play_fix_gives_way_to_a_compile_fix_when_the_tree_stops_compiling() {
    test(|_log| async {
        let manager = Manager::with(true, Some(TaskStatus::Pending));
        let tree = Rc::new(Cell::new(true));
        let verify = compiles(&tree, TWO);
        let play = always(false, Some(true), STUCK);
        let clock = Clock::at(1_000_000.0);
        let guardian = guardian(RealTreeGuardianOptions {
            play: Some(play.call.clone()),
            now: clock.now(),
            ..options(&manager, &verify)
        });

        check(&guardian).await; // play fix queued
        tree.set(false); // a write-back broke the build
        clock.pass(20.0 * MIN);
        check(&guardian).await;
        assert_eq!(manager.cancelled(), ["task_fix1"]);
        assert_eq!(manager.submitted(), 2);
        assert!(manager.prompt(1).contains("does not compile"));
        let snapshot = guardian.snapshot();
        assert_eq!(snapshot.last_verdict.as_str(), "red");
        assert_eq!(snapshot.fix_task_id.as_deref(), Some("task_fix1"));
        assert_eq!(snapshot.fix_attempts, 1.0);
        assert_eq!(snapshot.attempts_without_progress, 0.0);
        assert_eq!(snapshot.play_fix_attempts, 0.0); // the withdrawn play fix never ran
    });
}

#[test]
fn a_play_fix_withdrawn_before_it_ran_is_not_an_attempt_break_heal_cycles_during_a_sprint_never_escalate_the_play_rung()
 {
    test(|_log| async {
        let manager = Manager::with(true, Some(TaskStatus::Pending));
        let messages = Messages::default();
        let tree = Rc::new(Cell::new(true));
        let verify = compiles(&tree, TWO);
        let play = always(false, Some(true), STUCK);
        let clock = Clock::at(1_000_000.0);
        let guardian = guardian(RealTreeGuardianOptions {
            play: Some(play.call.clone()),
            messenger: messages.messenger(),
            now: clock.now(),
            ..options(&manager, &verify)
        });

        check(&guardian).await; // play fix queued
        for _ in 0..4 {
            tree.set(false); // a write-back breaks the build
            clock.pass(20.0 * MIN);
            check(&guardian).await; // the play fix gives way to a compile fix
            tree.set(true); // another heals it
            clock.pass(20.0 * MIN);
            check(&guardian).await; // the compile fix is withdrawn, the game played again
        }

        assert!(messages.naming("cannot be played after").is_empty());
        assert_eq!(manager.submitted(), 9);
        assert_eq!(manager.cancelled().len(), 8);
        let notices = messages.naming("cannot be played — I'm fixing it");
        assert_eq!(notices.len(), 5);
        for notice in notices {
            assert!(notice.contains("attempt 1/3"));
        }
        let snapshot = guardian.snapshot();
        assert_eq!(snapshot.fix_task_id.as_deref(), Some("task_fix1"));
        assert_eq!(snapshot.play_fix_attempts, 1.0);
        assert!(!snapshot.escalated);
    });
}

/// `playRungGuardian()`.
struct PlayRung {
    guardian: RealTreeGuardian,
    tree: Rc<Cell<bool>>,
    manager: Rc<Manager>,
    messages: Messages,
    clock: Clock,
}

impl PlayRung {
    fn new() -> PlayRung {
        let manager = Manager::with(false, Some(TaskStatus::Pending));
        let messages = Messages::default();
        let tree = Rc::new(Cell::new(true));
        let clock = Clock::at(1_000_000.0);
        let verify = compiles(&tree, TWO);
        let play = always(false, Some(true), STUCK);
        let guardian = guardian(RealTreeGuardianOptions {
            play: Some(play.call.clone()),
            messenger: messages.messenger(),
            now: clock.now(),
            ..options(&manager, &verify)
        });
        PlayRung {
            guardian,
            tree,
            manager,
            messages,
            clock,
        }
    }

    /// The fix in the slot leaves the queue, runs, and ends; the tick after it verifies again.
    async fn fix_runs_and_ends(&self) {
        self.manager.status.set(Some(TaskStatus::Executing));
        self.clock.pass(15.0 * MIN);
        tick(&self.guardian).await; // seen running: waited for
        self.manager.status.set(Some(TaskStatus::Completed));
        self.clock.pass(15.0 * MIN);
        tick(&self.guardian).await; // ended: verified again
    }

    /// A write-back check during a sprint: the fix in the slot stays queued.
    async fn write_back_while_queued(&self) {
        self.manager.status.set(Some(TaskStatus::Pending));
        self.clock.pass(20.0 * MIN);
        check(&self.guardian).await;
    }

    fn play_fix_notices(&self) -> Vec<String> {
        self.messages
            .naming("cannot be played — I'm fixing it")
            .iter()
            .map(|m| {
                let units: Vec<u16> = m.encode_utf16().collect();
                let found = sb_js::jsre::RegExp::from_str(r"attempt \d\/\d", "")
                    .unwrap()
                    .exec(&units)
                    .unwrap();
                String::from_utf16_lossy(found.group(&units, 0).unwrap())
            })
            .collect()
    }

    fn play_escalations(&self) -> Vec<String> {
        self.messages.naming("cannot be played after")
    }
}

#[test]
fn a_play_fix_that_ran_still_counts_after_the_next_one_is_withdrawn_the_third_real_attempt_escalates()
 {
    test(|_log| async {
        let g = PlayRung::new();

        tick(&g.guardian).await; // compiles, cannot be played: play fix 1
        g.fix_runs_and_ends().await; // it ran and the game still cannot be played: play fix 2
        assert_eq!(g.guardian.snapshot().play_fix_attempts, 2.0);

        g.tree.set(false); // a sprint write-back breaks the build
        g.write_back_while_queued().await; // play fix 2 never ran: withdrawn for a compile fix
        assert_eq!(g.manager.cancelled().len(), 1);
        assert_eq!(g.guardian.snapshot().play_fix_attempts, 1.0);
        assert_eq!(g.guardian.snapshot().fix_attempts, 1.0);

        g.tree.set(true); // another heals it
        g.write_back_while_queued().await; // the compile fix is withdrawn, the game played again
        assert_eq!(g.manager.cancelled().len(), 2);
        assert_eq!(g.guardian.snapshot().play_fix_attempts, 2.0);

        g.fix_runs_and_ends().await; // the second real attempt: play fix 3
        assert!(g.play_escalations().is_empty());
        g.fix_runs_and_ends().await; // the third real attempt: escalate, submit nothing
        assert_eq!(
            g.play_fix_notices(),
            ["attempt 1/3", "attempt 2/3", "attempt 2/3", "attempt 3/3"]
        );
        assert_eq!(g.play_escalations().len(), 1);
        assert!(g.play_escalations()[0].contains("after 3 autonomous fix attempts"));
        assert_eq!(g.manager.submitted(), 5);
    });
}

#[test]
fn a_play_fix_whose_write_back_broke_the_build_still_counts_once_the_compile_fix_is_withdrawn() {
    test(|_log| async {
        let g = PlayRung::new();

        tick(&g.guardian).await; // compiles, cannot be played: play fix 1
        g.tree.set(false); // its write-back breaks the build
        g.fix_runs_and_ends().await; // it ran: a compile fix is submitted
        assert_eq!(g.manager.submitted(), 2);
        assert!(g.manager.prompt(1).contains("does not compile"));
        assert_eq!(g.guardian.snapshot().play_fix_attempts, 1.0);
        assert_eq!(g.guardian.snapshot().fix_attempts, 1.0);

        g.tree.set(true); // a sprint write-back heals it
        g.write_back_while_queued().await; // the compile fix never ran: withdrawn
        assert_eq!(g.manager.cancelled().len(), 1);
        assert_eq!(g.guardian.snapshot().play_fix_attempts, 2.0);
        assert_eq!(g.guardian.snapshot().fix_attempts, 0.0);
        assert_eq!(g.play_fix_notices(), ["attempt 1/3", "attempt 2/3"]);
    });
}

/// The verifier's JSON verdict of the three cases on the fix prompt.
const VERDICT: &str = r###"{"status":"failed","reason":"Headless compile failed with 1 error(s) (6 compile entries including warnings).","summary":{"compileErrors":1,"compileIssues":6},"compile":{"source":"static_unity_batch","diagnostics":{"errorCount":1,"entries":[{"type":"error","message":"Assets/Modules/LedgerModule/Scripts/Services/LedgerService.cs(27,14): warning CS0108: 'LedgerService.IsInitialized' hides inherited member 'Base.IsInitialized'."},{"type":"error","message":"Assets/Modules/LedgerModule/Scripts/LedgerModuleConfig.cs(22,9): error CS1061: 'IModuleBuilder' does not contain a definition for 'RegisterSystem'"},{"type":"error","message":"Assets/Modules/LedgerModule/Scripts/LedgerModuleConfig.cs(22,9): error CS1061: 'IModuleBuilder' does not contain a definition for 'RegisterSystem'"},{"type":"log","message":"## Script Compilation Error for: Csc Library/Bee/artifacts/9f3c1aD.dag/Game.Modules.Ledger.dll (+1 others)"},{"type":"log","message":"UnityEngine.StackTraceUtility:ExtractStackTrace () (at /Users/bokken/build/output/unity/unity/Runtime/Export/Scripting/StackTrace.cs:35)"},{"type":"log","message":"Assembly for Assembly Definition File 'Assets/Modules/MailboxModule/Tests/Editor/Game.Modules.Mailbox.Editor.Tests.asmdef' will not be compiled, because it has no scripts associated with it."}]}}}"###;

fn compact(detail: &str) -> String {
    compact_compile_detail(&JsString::from(detail))
        .unwrap()
        .to_string_lossy()
}

#[test]
fn names_each_distinct_error_once_marks_the_cs_warning_as_a_warning_and_drops_the_stack_frames_measured_2026_09_08_one_error_arrived_buried_in_thousands_of_characters()
 {
    test(|_log| async {
        let compact = compact(VERDICT);
        assert!(compact.contains("1 distinct error(s):"));
        assert!(compact.contains("error CS1061"));
        assert_eq!(compact.split("error CS1061").count(), 2);
        assert!(matches(
            &compact,
            r"1 warning\(s\)[^\n]*\n- .*warning CS0108",
            ""
        ));
        assert!(!compact.contains("StackTraceUtility"));
        assert!(!compact.contains("Mailbox.Editor.Tests.asmdef"));
        assert!(compact.encode_utf16().count() < 700);
    });
}

#[test]
fn the_submitted_fix_prompt_carries_the_compact_form() {
    test(|_log| async {
        let manager = Manager::new();
        let verify = always(false, None, VERDICT);
        let guardian = guardian(RealTreeGuardianOptions {
            now: Clock::at(0.0).now(),
            ..options(&manager, &verify)
        });
        tick(&guardian).await;
        assert!(manager.prompt(0).contains("1 distinct error(s):"));
        assert!(!manager.prompt(0).contains("StackTraceUtility"));
    });
}

#[test]
fn leaves_prose_and_json_without_an_error_list_untouched() {
    test(|_log| async {
        let prose = "LedgerEntry.cs(41,9): error CS0101";
        assert_eq!(compact(prose), prose);
        let no_list = r#"{"status":"failed","reason":"Headless compile failed with 2 error(s)"}"#;
        assert_eq!(compact(no_list), no_list);
        let no_errors = r#"{"reason":"x","compile":{"diagnostics":{"entries":[{"type":"log","message":"Mono: reloaded"}]}}}"#;
        assert_eq!(compact(no_errors), no_errors);
    });
}

#[test]
fn is_unknown_before_the_first_verdict_and_never_green_by_default() {
    test(|_log| async {
        let manager = Manager::new();
        let verify = always(true, None, "");
        let guardian = guardian(options(&manager, &verify));
        let snapshot = guardian.snapshot();
        assert_eq!(snapshot.last_verdict.as_str(), "unknown");
        assert_eq!(snapshot.last_checked_at, 0.0);
        assert_eq!(snapshot.fix_attempts, 0.0);
        assert!(!snapshot.escalated);
    });
}

#[test]
fn records_the_red_verdict_with_its_count_and_the_fix_task_then_green_after_recovery() {
    test(|_log| async {
        let manager = Manager::new();
        let clock = Clock::at(1_000_000.0);
        let mut answers = VecDeque::from([
            answer(false, Some(true), "3 error(s)\nerror CS0246: missing Foo"),
            answer(true, Some(true), "compile succeeded"),
        ]);
        let verify = verifier(move || answers.pop_front().unwrap());
        let guardian = guardian(RealTreeGuardianOptions {
            now: clock.now(),
            ..options(&manager, &verify)
        });

        tick(&guardian).await;
        let red = guardian.snapshot();
        assert_eq!(red.last_verdict.as_str(), "red");
        assert_eq!(red.last_checked_at, 1_000_000.0);
        assert_eq!(red.last_error_count, Some(3.0));
        assert_eq!(red.best_error_count, Some(3.0));
        assert!(red.fix_task_id.is_some());
        assert_eq!(red.fix_attempts, 1.0);
        assert_eq!(red.max_fix_attempts, 3.0);
        assert!(red.last_detail.to_string_lossy().contains("CS0246"));
        assert!(red.next_verify_at > clock.get());

        // The fix task settles; the quiet period passes; the tree is green again.
        manager.status.set(Some(TaskStatus::Completed));
        clock.pass(11.0 * MIN);
        tick(&guardian).await;
        let green = guardian.snapshot();
        assert_eq!(green.last_verdict.as_str(), "green");
        assert_eq!(green.last_error_count, Some(0.0));
        assert_eq!(green.fix_task_id, None);
        assert_eq!(green.best_error_count, None);
    });
}

#[test]
fn reports_a_verifier_that_could_not_run_as_blind_with_the_streak() {
    test(|_log| async {
        let manager = Manager::new();
        let verify = always(true, Some(false), "bridge down");
        let guardian = guardian(options(&manager, &verify));
        tick(&guardian).await;
        tick(&guardian).await;
        let snapshot = guardian.snapshot();
        assert_eq!(snapshot.last_verdict.as_str(), "blind");
        assert_eq!(snapshot.blind_streak, 2.0);
        assert_eq!(snapshot.last_detail.to_string_lossy(), "bridge down");
    });
}

#[test]
fn on_green_compile_it_plays_once_and_a_failed_play_through_submits_one_fix_task_naming_the_verdict()
 {
    test(|_log| async {
        let manager = Manager::new();
        let play = always(
            false,
            Some(true),
            "session 1 never ended after 60 actions; every frame is flat",
        );
        let verify = always(true, Some(true), "compile succeeded");
        let guardian = guardian(RealTreeGuardianOptions {
            play: Some(play.call.clone()),
            ..options(&manager, &verify)
        });
        tick(&guardian).await;
        assert_eq!(play.calls.get(), 1);
        assert_eq!(manager.submitted(), 1);
        assert!(manager.prompt(0).contains("compiles but CANNOT BE PLAYED"));
        assert!(manager.prompt(0).contains("session 1 never ended"));
        {
            let submitted = manager.submitted.borrow();
            assert_eq!(submitted[0].1.workspace_policy.as_deref(), Some("none"));
            assert!(matches!(
                submitted[0].1.supervisor_mode,
                Some(TaskControlSubmitOptionsSupervisorMode::Off)
            ));
        }
        let snapshot = guardian.snapshot();
        assert_eq!(snapshot.last_verdict.as_str(), "green");
        assert_eq!(snapshot.last_play_verdict.as_str(), "failed");
        assert_eq!(snapshot.play_fix_attempts, 1.0);
    });
}

#[test]
fn an_ok_play_through_submits_nothing_and_is_not_repeated_until_something_changes() {
    test(|_log| async {
        let manager = Manager::new();
        let play = always(true, Some(true), "PLAY-THROUGH OK");
        let clock = Clock::at(1_000_000.0);
        let verify = always(true, Some(true), "compile succeeded");
        let guardian = guardian(RealTreeGuardianOptions {
            play: Some(play.call.clone()),
            now: clock.now(),
            ..options(&manager, &verify)
        });
        tick(&guardian).await;
        clock.pass(60.0 * MIN);
        tick(&guardian).await;
        assert_eq!(play.calls.get(), 1); // nothing changed since
        assert_eq!(manager.submitted(), 0);
        assert_eq!(guardian.snapshot().last_play_verdict.as_str(), "ok");
        guardian.note_write_back("test");
        clock.pass(60.0 * MIN);
        tick(&guardian).await;
        assert_eq!(play.calls.get(), 2); // a write-back earns a new play
    });
}

#[test]
fn a_red_compile_never_reaches_the_play_rung_and_a_blind_play_through_submits_nothing() {
    test(|_log| async {
        let red = Manager::new();
        let play = always(false, Some(true), "x");
        let verify = always(false, Some(true), "error CS0101");
        let first = guardian(RealTreeGuardianOptions {
            play: Some(play.call.clone()),
            ..options(&red, &verify)
        });
        tick(&first).await;
        assert_eq!(play.calls.get(), 0);

        let blind = Manager::new();
        let verify = always(true, Some(true), "compile succeeded");
        let unregistered = always(true, Some(false), "unity_playthrough is not registered");
        let second = guardian(RealTreeGuardianOptions {
            play: Some(unregistered.call.clone()),
            ..options(&blind, &verify)
        });
        tick(&second).await;
        assert_eq!(blind.submitted(), 0);
        assert_eq!(second.snapshot().last_play_verdict.as_str(), "blind");
    });
}

#[test]
fn keeps_play_verification_pending_when_an_attempt_measured_nothing_codex_2026_09_12_ae_12() {
    test(|_log| async {
        let manager = Manager::new();
        let clock = Clock::at(1_000_000.0);
        let mut answers = VecDeque::from([
            answer(true, Some(false), "unity_playthrough is not registered"),
            Err(AppError::new("the editor went away mid-run")),
        ]);
        let play = verifier(move || {
            answers
                .pop_front()
                .unwrap_or_else(|| answer(true, Some(true), "PLAY-THROUGH OK"))
        });
        let verify = always(true, Some(true), "compile succeeded");
        let guardian = guardian(RealTreeGuardianOptions {
            play: Some(play.call.clone()),
            now: clock.now(),
            ..options(&manager, &verify)
        });

        tick(&guardian).await;
        assert_eq!(guardian.snapshot().last_play_verdict.as_str(), "blind");
        // The tool recovers; nothing is written to the project.
        clock.pass(60.0 * MIN);
        tick(&guardian).await;
        assert_eq!(play.calls.get(), 2); // it tried again
        assert_eq!(guardian.snapshot().last_play_verdict.as_str(), "blind"); // and it threw
        clock.pass(60.0 * MIN);
        tick(&guardian).await;
        assert_eq!(play.calls.get(), 3);
        assert_eq!(guardian.snapshot().last_play_verdict.as_str(), "ok");
        assert_eq!(manager.submitted(), 0);

        // A conclusive observation still settles it: no further attempt until something changes.
        clock.pass(60.0 * MIN);
        tick(&guardian).await;
        assert_eq!(play.calls.get(), 3);
    });
}
