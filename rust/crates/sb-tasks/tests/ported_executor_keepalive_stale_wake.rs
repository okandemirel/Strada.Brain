//! `src/tasks/keepalive-stale-wake.test.ts`: a scheduled continuation is read when its timer
//! fires; its mission may have been cancelled, retried or finished since.

#![allow(clippy::unwrap_used)]

mod executor_fakes;

use std::rc::Rc;

use executor_fakes::{Fake, advance, bare, virtual_run, with};
use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_goals::tasks::checkpoint_replay::{ReplayStart, ReplayTasks, replay_by_hand};
use sb_tasks::tasks::background_executor::BackgroundExecutor;

const HOUR: f64 = 60.0 * 60_000.0;

struct Harness {
    task: Task,
    executor: BackgroundExecutor,
    manager: Rc<Fake>,
}

fn harness(cooling_ms: f64) -> Harness {
    let task = with("task_1", |_| {});
    let manager = Fake::new(vec![task.clone()]);
    manager.handle(|h| {
        h.find_latest_lineage_task = Some(Rc::new(|f, _| f.rows.borrow().last().cloned()));
        h.list_recoverable_tasks = Some(Rc::new(|f| {
            let rows = f.rows.borrow();
            rows.iter()
                .filter(|r| r.status == TaskStatus::Blocked)
                .cloned()
                .collect()
        }));
    });
    let executor = bare(manager.clone());
    executor.stub_methods(|m| {
        m.all_providers_cooling_down_ms = Some(Rc::new(move || cooling_ms));
        m.lineage_root_task_id = Some(Rc::new(|_| "task_1".to_owned()));
        m.budget_still_walls = Some(false);
    });
    Harness {
        task,
        executor,
        manager,
    }
}

impl Harness {
    fn keep_alive(&self, reason: &str, budget_wait: bool) {
        self.executor
            .schedule_mission_keep_alive_for_tests(&self.task, reason, None, budget_wait)
            .unwrap();
    }
}

fn later_attempt(h: &Harness, status: TaskStatus, result: Option<&str>) {
    h.manager.rows.borrow_mut().push(with("task_2", |t| {
        t.status = status;
        t.parent_id = Some("task_1".to_owned());
        t.result = result.map(Into::into);
    }));
}

type Move = fn(&Harness);

const CANCELLED: Move = |h| {
    h.manager
        .edit("task_1", |t| t.status = TaskStatus::Cancelled)
};
const SET_ASIDE: Move = |h| h.manager.edit("task_1", |t| t.status = TaskStatus::Failed);
const RESUMED: Move = |h| {
    h.manager
        .edit("task_1", |t| t.status = TaskStatus::Executing)
};
const LATER_COMPLETED: Move = |h| later_attempt(h, TaskStatus::Completed, None);
const LATER_RUNNING: Move = |h| later_attempt(h, TaskStatus::Executing, None);
const LATER_PARKED: Move = |h| {
    later_attempt(h, TaskStatus::Blocked, Some("Auto-retry 2/10 in ~60s."));
};

fn the_backoff_timer_does_nothing(since_parked: Move) {
    virtual_run(async move {
        let h = harness(0.0);
        h.keep_alive("transient", false);
        since_parked(&h);
        advance(HOUR).await;
        assert_eq!(h.manager.count("retry_task"), 0);
        assert_eq!(h.manager.count("block"), 1);
    });
}

fn the_budget_window_timer_does_nothing(since_parked: Move) {
    virtual_run(async move {
        let h = harness(0.0);
        h.keep_alive("budget", true);
        since_parked(&h);
        let parked = h.manager.count("block");
        advance(3.0 * HOUR).await;
        assert_eq!(h.manager.count("retry_task"), 0);
        assert_eq!(h.manager.count("block"), parked);
    });
}

macro_rules! since_parked {
    ($backoff:ident, $budget:ident, $moved:ident) => {
        #[test]
        fn $backoff() {
            the_backoff_timer_does_nothing($moved);
        }

        #[test]
        fn $budget() {
            the_budget_window_timer_does_nothing($moved);
        }
    };
}

since_parked!(
    the_backoff_timer_does_nothing_when_the_user_cancelled_it,
    the_budget_window_timer_does_nothing_when_the_user_cancelled_it,
    CANCELLED
);
since_parked!(
    the_backoff_timer_does_nothing_when_a_manual_retry_set_the_row_aside,
    the_budget_window_timer_does_nothing_when_a_manual_retry_set_the_row_aside,
    SET_ASIDE
);
since_parked!(
    the_backoff_timer_does_nothing_when_it_was_resumed_and_is_running,
    the_budget_window_timer_does_nothing_when_it_was_resumed_and_is_running,
    RESUMED
);
since_parked!(
    the_backoff_timer_does_nothing_when_a_later_attempt_completed,
    the_budget_window_timer_does_nothing_when_a_later_attempt_completed,
    LATER_COMPLETED
);
since_parked!(
    the_backoff_timer_does_nothing_when_a_later_attempt_is_running,
    the_budget_window_timer_does_nothing_when_a_later_attempt_is_running,
    LATER_RUNNING
);
since_parked!(
    the_backoff_timer_does_nothing_when_a_later_attempt_parked_with_its_own_retry,
    the_budget_window_timer_does_nothing_when_a_later_attempt_parked_with_its_own_retry,
    LATER_PARKED
);

#[test]
fn does_not_park_a_cancelled_mission_again_when_the_providers_are_still_cooling() {
    virtual_run(async {
        let h = harness(8.0 * HOUR);
        h.keep_alive("All providers are in cooldown", false);
        h.manager
            .edit("task_1", |t| t.status = TaskStatus::Cancelled);
        advance(HOUR).await;
        assert_eq!(h.manager.count("block"), 1);
        assert_eq!(h.manager.count("retry_task"), 0);
    });
}

/// Two unrelated missions: the second is re-armed 45 s after the first.
fn two_missions() -> Harness {
    let h = harness(0.0);
    let mission = |id: &str, prompt: &str, updated: f64| {
        with(id, |t| {
            t.prompt = prompt.into();
            t.updated_at = updated;
        })
    };
    *h.manager.rows.borrow_mut() = vec![
        mission("task_a", "first mission", 2.0),
        mission("task_b", "second mission", 1.0),
    ];
    h.executor
        .stub_methods(|m| m.lineage_root_task_id = Some(Rc::new(|t| t.id.clone())));
    h.manager.handle(|m| {
        m.find_latest_lineage_task = Some(Rc::new(|f, id| f.row(id)));
    });
    h
}

fn blocked_second(h: &Harness) -> bool {
    h.manager.ids("block").iter().any(|id| id == "task_b")
}

#[test]
fn does_not_re_arm_after_a_restart_a_mission_cancelled_while_it_waited_its_turn() {
    virtual_run(async {
        let h = two_missions();
        h.executor.schedule_keep_alive_rearm_for_tests();
        advance(91_000.0).await;
        h.manager
            .edit("task_b", |t| t.status = TaskStatus::Cancelled);
        advance(46_000.0).await;

        assert!(!blocked_second(&h));
    });
}

// A replay by hand holds the row while it runs. A timer that fires meanwhile must neither start
// a second run nor be lost: the replay may still fail.

type Carried = sb_rt::Task<Result<bool, AppError>>;

async fn replaying(h: &Harness, id: &str) -> Carried {
    let carried: Carried = sb_rt::Task::pending();
    let handed = carried.clone();
    let tasks: Rc<dyn ReplayTasks> = h.manager.clone();
    replay_by_hand(tasks, id.to_owned(), move || async move {
        Ok(ReplayStart::Resumed { carried: handed })
    })
    .await
    .unwrap();
    carried
}

async fn settle(carried: &Carried, value: bool) {
    carried.settle(Ok(value));
    advance(0.0).await;
}

fn waits_and_retries_once_the_replay_has_failed(reason: &'static str, budget_wait: bool) {
    virtual_run(async move {
        let h = harness(0.0);
        h.keep_alive(reason, budget_wait);
        let replay = replaying(&h, "task_1").await;
        advance(3.0 * HOUR).await;
        assert_eq!(h.manager.count("retry_task"), 0);

        settle(&replay, false).await;
        advance(HOUR).await;
        assert_eq!(h.manager.count("retry_task"), 1);
    });
}

fn is_dropped_once_the_replay_has_completed(reason: &'static str, budget_wait: bool) {
    virtual_run(async move {
        let h = harness(0.0);
        h.keep_alive(reason, budget_wait);
        let replay = replaying(&h, "task_1").await;
        advance(HOUR).await;

        settle(&replay, true).await;
        advance(3.0 * HOUR).await;
        assert_eq!(h.manager.count("retry_task"), 0);
    });
}

#[test]
fn the_backoff_timer_waits_and_retries_once_the_replay_has_failed() {
    waits_and_retries_once_the_replay_has_failed("transient", false);
}

#[test]
fn the_budget_window_timer_waits_and_retries_once_the_replay_has_failed() {
    waits_and_retries_once_the_replay_has_failed("budget", true);
}

#[test]
fn the_backoff_timer_is_dropped_once_the_replay_has_completed() {
    is_dropped_once_the_replay_has_completed("transient", false);
}

#[test]
fn the_budget_window_timer_is_dropped_once_the_replay_has_completed() {
    is_dropped_once_the_replay_has_completed("budget", true);
}

#[test]
fn the_same_for_a_restart_re_arm_still_waiting_its_turn() {
    virtual_run(async {
        let h = two_missions();
        h.executor.schedule_keep_alive_rearm_for_tests();
        advance(91_000.0).await;
        let replay = replaying(&h, "task_b").await;
        advance(10.0 * 60_000.0).await;
        assert!(!blocked_second(&h));

        settle(&replay, false).await;
        advance(60_000.0).await;
        assert!(blocked_second(&h));
    });
}
