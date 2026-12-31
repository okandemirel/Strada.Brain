//! `src/tasks/blocked-goal-notice.test.ts`: a stopped goal is blocked once, after what happens
//! next is decided.

#![allow(clippy::unwrap_used)]

mod executor_fakes;

use std::rc::Rc;

use executor_fakes::{Fake, bare_not_cooling, task, virtual_run, with};
use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_tasks::tasks::background_executor::BackgroundExecutor;
use sb_tasks::tasks::pending_question::CAMPAIGN_QUESTION_NOTICE;

const STOPPED: &str =
    "Steps finished: 0 of 2.\n\nCould not finish \"Sort the recipe cards\" (boom)";
const RETRY: &str = "Retrying automatically now (automatic retry 1); finished steps are kept.";
const BOOM: &str = "goal_a failed on deepseek: boom";
const ASKED: &str = "goal_a blocked on deepseek: blocked:ask_user";
const NOT_STARTED: &str = "The automatic retry above could not be started";

type Submit = Result<Option<Task>, AppError>;

struct Harness {
    executor: BackgroundExecutor,
    manager: Rc<Fake>,
}

/// The task the goal ran for; its origin is neither a person nor the daemon.
fn stopped_task() -> Task {
    with("task_1", |t| {
        t.prompt = "Sort the recipe cards and rebuild the index.".into();
        t.origin = None;
    })
}

fn harness_with(tip_status: Option<TaskStatus>, submit: Option<fn() -> Submit>) -> Harness {
    let manager = Fake::new(Vec::new());
    manager.handle(|h| {
        h.find_latest_lineage_task = Some(Rc::new(move |_, _| {
            tip_status.map(|status| with("task_tip", |t| t.status = status))
        }));
        h.get_status = Some(Rc::new(|_, _| None));
        h.goal_root = submit.map(|submit| Rc::new(move |_: &Fake| submit()) as _);
    });
    let executor = bare_not_cooling(manager.clone());
    executor.stub_methods(|m| {
        m.lineage_root_task_id = Some(Rc::new(|_| "task_root".to_owned()));
    });
    Harness { executor, manager }
}

fn harness() -> Harness {
    harness_with(None, None)
}

impl Harness {
    fn resume_for(&self, outcome: &str, stopped: &Task) {
        self.executor
            .auto_resume_blocked_goal_for_tests(stopped, "goal_root", 0.0, &[outcome], STOPPED)
            .unwrap();
    }

    fn resume_with(&self, outcome: &str) {
        self.resume_for(outcome, &stopped_task());
    }

    fn resume(&self) {
        self.resume_with(BOOM);
    }

    fn blocks(&self) -> Vec<(String, String)> {
        let calls = self.manager.calls_of("block").into_iter();
        calls.map(|c| (c.id, c.text)).collect()
    }

    fn count(&self, method: &str) -> usize {
        self.manager.count(method)
    }

    /// `toHaveBeenCalledWith(task.id, stringContaining(said))`.
    fn noticed(&self, said: &str) -> bool {
        let calls = self.manager.calls_of("append_task_notice");
        calls
            .iter()
            .any(|c| c.id == "task_1" && c.text.contains(said))
    }

    fn clear(&self, method: &str) {
        self.manager
            .calls
            .borrow_mut()
            .retain(|c| c.method != method);
    }
}

fn stopped_as_it_is() -> [(String, String); 1] {
    [("task_1".to_owned(), STOPPED.to_owned())]
}

#[test]
fn a_replay_says_it_is_retrying_and_is_written_before_the_retry_is_submitted() {
    virtual_run(async {
        let h = harness();
        h.resume();

        assert_eq!(
            h.blocks(),
            [("task_1".to_owned(), format!("{STOPPED}\n\n{RETRY}"))]
        );
        assert_eq!(h.manager.ids("retry_goal_root"), ["goal_root"]);
        assert!(h.manager.position("block", 0) < h.manager.position("retry_goal_root", 0));
    });
}

#[test]
fn a_round_that_finished_nothing_new_is_planned_again_and_the_block_says_that_instead() {
    virtual_run(async {
        let h = harness();
        h.resume();
        h.resume();

        let said = format!(
            "{STOPPED}\n\nThe last retry finished no new step, so the unfinished work is being planned again automatically (new plan 1); finished steps are kept."
        );
        assert_eq!(h.blocks()[1], ("task_1".to_owned(), said));
        assert_eq!(h.count("replan_goal_root"), 1);
        assert!(h.manager.position("block", 1) < h.manager.position("replan_goal_root", 0));
    });
}

#[test]
fn promises_no_retry_when_it_waits_on_a_person_stops_or_the_lineage_was_cancelled() {
    virtual_run(async {
        // A question: blocked as it is, then the notice that asks for the answer.
        let asked = harness();
        asked.resume_with(ASKED);
        assert_eq!(asked.blocks(), stopped_as_it_is());
        assert!(asked.noticed("Paused on a question"));

        // Three rounds without progress spend the budget; the fourth is blocked as it is, then
        // the stop notice.
        let spent = harness();
        for _ in 0..3 {
            spent.resume();
        }
        spent.clear("block");
        spent.resume();
        assert_eq!(spent.blocks(), stopped_as_it_is());
        assert!(spent.noticed("Goal stopped after"));
        assert_eq!(spent.count("retry_goal_root"), 1);
        assert_eq!(spent.count("replan_goal_root"), 2);

        // A cancelled lineage: blocked as it is, and nothing resubmitted.
        let cancelled = harness_with(Some(TaskStatus::Cancelled), None);
        cancelled.resume();
        assert_eq!(cancelled.blocks(), stopped_as_it_is());
        assert_eq!(cancelled.count("retry_goal_root"), 0);
        assert_eq!(cancelled.count("replan_goal_root"), 0);
    });
}

#[test]
fn a_step_that_asked_through_its_own_answer_is_a_question_too_nothing_is_replayed_or_replanned() {
    virtual_run(async {
        let h = harness();
        h.resume_with("goal_a blocked on deepseek: blocked:question — Seeds or seasons?");

        assert_eq!(h.count("retry_goal_root"), 0);
        assert_eq!(h.count("replan_goal_root"), 0);
        assert!(h.noticed("Paused on a question"));
    });
}

#[test]
fn asks_for_no_reply_where_none_is_read_a_campaign_sprint_a_daemons_own_goal() {
    virtual_run(async {
        let sprint = harness();
        let mut stopped = stopped_task();
        stopped.campaign_id = Some("campaign-1".to_owned());
        sprint.resume_for(ASKED, &stopped);
        assert_eq!(
            sprint.manager.ids("append_task_notice"),
            [task("task_1").id]
        );
        assert_eq!(
            sprint.manager.texts("append_task_notice"),
            [CAMPAIGN_QUESTION_NOTICE]
        );

        let daemon = harness();
        let mut stopped = stopped_task();
        stopped.origin = Some(TaskOrigin::Daemon);
        daemon.resume_for(ASKED, &stopped);
        assert_eq!(daemon.count("block"), 1);
        assert_eq!(daemon.count("append_task_notice"), 0);
    });
}

#[test]
fn tells_the_user_when_the_promised_retry_was_not_submitted_null_or_error_replay_and_replan_alike()
{
    virtual_run(async {
        let submits: [fn() -> Submit; 2] = [|| Ok(None), || Err(AppError::new("storage closed"))];
        for submit in submits {
            let replay = harness_with(None, Some(submit));
            replay.resume();
            assert_eq!(replay.count("retry_goal_root"), 1);
            assert_eq!(replay.count("append_task_notice"), 1);
            assert!(replay.noticed(NOT_STARTED));

            let replan = harness_with(None, Some(submit));
            replan.resume();
            replan.clear("append_task_notice");
            replan.resume();
            assert_eq!(replan.count("replan_goal_root"), 1);
            assert!(replan.noticed(NOT_STARTED));
        }
    });
}

#[test]
fn adds_no_note_when_the_retry_was_submitted() {
    virtual_run(async {
        let h = harness();
        h.resume();
        assert_eq!(h.count("append_task_notice"), 0);
    });
}

#[test]
fn still_returns_when_the_notice_itself_cannot_be_written() {
    virtual_run(async {
        let h = harness_with(None, Some(|| Ok(None)));
        h.manager.handle(|m| {
            m.append_task_notice = Some(Rc::new(|_, _| Err(AppError::new("closed"))));
        });
        // `resume` unwraps: nothing comes out of it.
        h.resume();
        assert_eq!(h.count("append_task_notice"), 1);
    });
}
