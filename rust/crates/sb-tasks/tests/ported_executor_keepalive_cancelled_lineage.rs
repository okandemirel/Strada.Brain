//! `src/tasks/keepalive-cancelled-lineage.test.ts`: a deliberate stop outranks a keep-alive.

#![allow(clippy::unwrap_used)]

mod executor_fakes;

use std::rc::Rc;

use executor_fakes::{Fake, advance, bare_not_cooling, task, virtual_run, with};
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_tasks::tasks::background_executor::BackgroundExecutor;

fn lineage_root(executor: &BackgroundExecutor, root: &'static str) {
    executor.stub_methods(|m| m.lineage_root_task_id = Some(Rc::new(move |_| root.to_owned())));
}

fn tip(status: TaskStatus, reason: Option<TaskCancelReason>) -> Task {
    with("task_tip", |t| {
        t.status = status;
        t.cancel_reason = reason;
    })
}

fn harness(tip_status: TaskStatus) -> (BackgroundExecutor, Rc<Fake>) {
    let fake = Fake::new(Vec::new());
    fake.handle(|h| {
        h.find_latest_lineage_task = Some(Rc::new(move |_, _| Some(tip(tip_status, None))));
    });
    let executor = bare_not_cooling(fake.clone());
    lineage_root(&executor, "task_root");
    (executor, fake)
}

fn keep_alive(executor: &BackgroundExecutor, row: &Task) {
    executor
        .schedule_mission_keep_alive_for_tests(row, "transient", None, false)
        .unwrap();
}

/// Rows the manager reads, and the newest of them.
fn lineage(
    rows: Vec<Task>,
    newest: &'static str,
    root: &'static str,
) -> (BackgroundExecutor, Rc<Fake>) {
    let fake = Fake::new(rows);
    fake.handle(|h| {
        h.find_latest_lineage_task = Some(Rc::new(move |f, _| f.row(newest)));
        h.find_lineage_root_id = Some(Rc::new(move |_, _| Some(root.to_owned())));
    });
    let executor = bare_not_cooling(fake.clone());
    lineage_root(&executor, root);
    (executor, fake)
}

fn row(id: &str, status: TaskStatus, parent: Option<&str>) -> Task {
    with(id, |t| {
        t.status = status;
        t.parent_id = parent.map(str::to_owned);
    })
}

fn superseded(mut row: Task) -> Task {
    row.cancel_reason = Some(TaskCancelReason::Superseded);
    row
}

#[test]
fn abandons_the_retry_when_the_lineage_tip_was_cancelled() {
    virtual_run(async {
        let (executor, fake) = harness(TaskStatus::Cancelled);
        keep_alive(&executor, &task("task_1"));
        advance(15.0 * 60_000.0).await;

        assert_eq!(fake.count("retry_task"), 0);
        assert_eq!(executor.mission_retries_len_for_tests(), 0);
    });
}

#[test]
fn the_goal_auto_resume_abandons_a_cancelled_lineage_too() {
    virtual_run(async {
        let (executor, fake) = harness(TaskStatus::Cancelled);
        executor
            .auto_resume_blocked_goal_for_tests(
                &task("task_1"),
                "goal_1",
                0.0,
                &["node failed"],
                "",
            )
            .unwrap();

        assert_eq!(fake.count("replan_goal_root"), 0);
        assert_eq!(fake.count("retry_goal_root"), 0);
    });
}

#[test]
fn a_cancel_anywhere_in_the_ancestry_retires_the_lineage() {
    virtual_run(async {
        // The tip is alive: a tip-only guard sees nothing wrong here.
        let (executor, fake) = lineage(
            vec![
                row("task_new", TaskStatus::Blocked, Some("task_mid")),
                row("task_mid", TaskStatus::Blocked, Some("task_root")),
                row("task_root", TaskStatus::Cancelled, None),
            ],
            "task_new",
            "task_root",
        );
        keep_alive(&executor, &fake.row("task_new").unwrap());
        advance(15.0 * 60_000.0).await;

        assert_eq!(fake.count("retry_task"), 0);
    });
}

#[test]
fn an_ancestor_the_campaign_cancelled_only_to_resubmit_superseded_is_history_not_a_stop_order() {
    virtual_run(async {
        let (executor, fake) = lineage(
            vec![
                row("task_new", TaskStatus::Blocked, Some("task_prev")),
                superseded(row("task_prev", TaskStatus::Cancelled, Some("task_root"))),
                superseded(row("task_root", TaskStatus::Cancelled, None)),
            ],
            "task_new",
            "task_root",
        );
        keep_alive(&executor, &fake.row("task_new").unwrap());
        advance(15.0 * 60_000.0).await;

        assert_eq!(fake.count("retry_task"), 1);
    });
}

#[test]
fn a_superseded_cancel_on_the_tip_itself_still_abandons_the_retry_only_ancestors_are_history() {
    virtual_run(async {
        let (executor, fake) = harness(TaskStatus::Cancelled);
        fake.handle(|h| {
            h.find_latest_lineage_task = Some(Rc::new(|_, _| {
                Some(tip(
                    TaskStatus::Cancelled,
                    Some(TaskCancelReason::Superseded),
                ))
            }));
        });
        keep_alive(&executor, &task("task_tip"));
        advance(15.0 * 60_000.0).await;
        assert_eq!(fake.count("retry_task"), 0);
    });
}

#[test]
fn a_task_that_was_itself_superseded_does_not_re_arm_its_successor_is_the_live_tip() {
    virtual_run(async {
        let (executor, fake) = lineage(
            vec![
                superseded(row("task_old", TaskStatus::Cancelled, None)),
                row("task_next", TaskStatus::Blocked, Some("task_old")),
            ],
            "task_next",
            "task_old",
        );
        keep_alive(&executor, &fake.row("task_old").unwrap());
        advance(15.0 * 60_000.0).await;
        assert_eq!(fake.count("retry_task"), 0);
    });
}

#[test]
fn still_retries_when_the_lineage_tip_is_merely_blocked() {
    virtual_run(async {
        let (executor, fake) = harness(TaskStatus::Blocked);
        keep_alive(&executor, &task("task_1"));
        advance(15.0 * 60_000.0).await;

        assert!(fake.count("retry_task") > 0);
    });
}
