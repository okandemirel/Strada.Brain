//! `src/tasks/task-manager.continuation-agent-id.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::rc::Rc;

use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskManager};

use support::{Executor, Stores, goal_tree, js, run};

const GOAL_ROOT: &str = "goal_root";

struct Setup {
    stores: Stores,
    manager: Rc<TaskManager>,
    executor: Rc<Executor>,
}

fn setup(with_tree: bool) -> Setup {
    let stores = Stores::new();
    let (manager, executor) = if with_tree {
        let goals = stores.goals();
        goals
            .upsert_tree(&goal_tree(GOAL_ROOT, false), None)
            .unwrap();
        stores.manager_with(&goals)
    } else {
        stores.manager()
    };
    Setup {
        stores,
        manager,
        executor,
    }
}

impl Setup {
    fn submit(&self, prompt: &str, options: SubmitOptions) -> Task {
        self.manager
            .submit("chat-1", "cli", &js(prompt), options)
            .unwrap()
    }

    fn block(&self, task: &Task) {
        self.manager
            .block(&task.id, &js("Transient failure — blink."))
            .unwrap();
    }

    fn pause(&self, task: &Task) {
        self.manager
            .update_status(&task.id, TaskStatus::Executing)
            .unwrap();
        assert!(self.manager.pause_task(&task.id).unwrap());
    }

    /// Both the enqueued task and its persisted row must name the agent.
    fn expect_agent(&self, child: &Task, index: usize, agent: Option<&str>) {
        let enqueued = self.executor.enqueued.borrow()[index].clone();
        assert_eq!(enqueued.id, child.id);
        assert_eq!(enqueued.agent_id.as_deref(), agent);
        assert_eq!(self.stores.load(&child.id).agent_id.as_deref(), agent);
    }
}

fn agent_a() -> SubmitOptions {
    SubmitOptions {
        agent_id: Some("A".to_owned()),
        ..SubmitOptions::default()
    }
}

fn agent_a_goal() -> SubmitOptions {
    SubmitOptions {
        goal_root_id: Some(GOAL_ROOT.to_owned()),
        ..agent_a()
    }
}

#[test]
fn retry_task_after_a_block() {
    run(async {
        let s = setup(false);
        let task = s.submit("agent A's mission", agent_a());
        assert_eq!(s.stores.load(&task.id).agent_id.as_deref(), Some("A"));
        s.block(&task);

        let retry = s.manager.retry_task(&task.id).unwrap().unwrap();
        s.expect_agent(&retry, 1, Some("A"));
        assert_eq!(retry.parent_id.as_deref(), Some(task.id.as_str()));
    });
}

#[test]
fn resume_task_after_a_pause() {
    run(async {
        let s = setup(false);
        let task = s.submit("agent A's mission", agent_a());
        s.pause(&task);

        let resumed = s.manager.resume_task(&task.id).unwrap().unwrap();
        s.expect_agent(&resumed, 1, Some("A"));
    });
}

#[test]
fn retry_goal_root_replan_goal_root_resume_goal_root_with_a_stored_tree() {
    run(async {
        let s = setup(true);
        let options = SubmitOptions {
            goal_tree: Some(goal_tree(GOAL_ROOT, false)),
            ..agent_a_goal()
        };
        let task = s.submit("agent A's goal", options);
        s.block(&task);

        let retry = s.manager.retry_goal_root(GOAL_ROOT, None).unwrap().unwrap();
        s.expect_agent(&retry, 1, Some("A"));
        assert!(retry.goal_tree.is_some());

        s.block(&retry);
        let replan = s
            .manager
            .replan_goal_root(GOAL_ROOT, &[js("x")])
            .unwrap()
            .unwrap();
        s.expect_agent(&replan, 2, Some("A"));

        s.pause(&replan);
        let resumed = s.manager.resume_goal_root(GOAL_ROOT).unwrap().unwrap();
        s.expect_agent(&resumed, 3, Some("A"));
        assert!(resumed.goal_tree.is_some());
    });
}

#[test]
fn retry_goal_root_resume_goal_root_without_a_stored_tree_replay_fallbacks() {
    run(async {
        let s = setup(false);
        let task = s.submit("agent A's goal", agent_a_goal());
        s.block(&task);

        let retry = s.manager.retry_goal_root(GOAL_ROOT, None).unwrap().unwrap();
        s.expect_agent(&retry, 1, Some("A"));
        assert!(retry.goal_tree.is_none());

        s.pause(&retry);
        let resumed = s.manager.resume_goal_root(GOAL_ROOT).unwrap().unwrap();
        s.expect_agent(&resumed, 2, Some("A"));
        assert!(resumed.goal_tree.is_none());
    });
}

#[test]
fn replan_goal_root_without_a_stored_tree() {
    run(async {
        let s = setup(false);
        let task = s.submit("agent A's goal", agent_a_goal());
        s.block(&task);

        let replan = s
            .manager
            .replan_goal_root(GOAL_ROOT, &[js("x")])
            .unwrap()
            .unwrap();
        s.expect_agent(&replan, 1, Some("A"));
    });
}

#[test]
fn does_not_invent_attribution_a_task_without_an_agent_id_continues_without_one() {
    run(async {
        let s = setup(true);
        let plain = s.submit("a person's chat task", SubmitOptions::default());
        s.block(&plain);
        let retry = s.manager.retry_task(&plain.id).unwrap().unwrap();
        s.expect_agent(&retry, 1, None);

        let options = SubmitOptions {
            goal_root_id: Some(GOAL_ROOT.to_owned()),
            goal_tree: Some(goal_tree(GOAL_ROOT, false)),
            ..SubmitOptions::default()
        };
        let goal = s.submit("a person's goal", options);
        s.block(&goal);
        let goal_retry = s.manager.retry_goal_root(GOAL_ROOT, None).unwrap().unwrap();
        s.expect_agent(&goal_retry, 3, None);
    });
}
