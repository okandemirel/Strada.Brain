//! `src/supervisor/__tests__/node-time-budget.test.ts`. The original calls the private
//! `withDeadlineNotice`; here the notice is read off the node a dispatch hands the executor,
//! with no measured turn pace so the budget is the configured one.
#![allow(clippy::unwrap_used)]

mod sup1_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_goals::supervisor::supervisor_types::TaggedGoalNode;
use sup1_support::*;

async fn received(node: TaggedGoalNode, timeout_ms: f64) -> TaggedGoalNode {
    let seen: Rc<RefCell<Vec<TaggedGoalNode>>> = Rc::default();
    let log = seen.clone();
    let mut settings = config(1.0, timeout_ms, 3.0);
    settings.turn_pace_ms = Some(Rc::new(|| None));
    let d = dispatcher(
        executor(move |node, _| {
            log.borrow_mut().push(node.clone());
            async move { Ok(ok(&node.id)) }
        }),
        settings,
    );
    dispatch(&d, vec![node]).await;
    seen.take().swap_remove(0)
}

fn notice(node: &TaggedGoalNode) -> String {
    node.time_budget_notice.as_ref().unwrap().to_string_lossy()
}

#[test]
fn states_the_budget_in_the_task_the_node_receives() {
    run(async {
        let node = tagged("n1", "Reconcile the tide-gauge readings", "mock", &[]);
        let with_budget = received(node, 3_600_000.0).await;
        // The visible label stays exactly as planned; the budget rides in its own field.
        assert_eq!(with_budget.task, js("Reconcile the tide-gauge readings"));
        let notice = notice(&with_budget);
        assert!(notice.contains("TIME BUDGET:"));
        assert!(notice.contains("60 minutes"));
        assert!(notice.contains("smallest complete increment"));
    });
}

#[test]
fn does_not_append_the_notice_twice_across_retries() {
    run(async {
        let node = tagged("n1", "Do the thing", "mock", &[]);
        let once = received(node, 600_000.0).await;
        let twice = received(once.clone(), 600_000.0).await;
        assert_eq!(twice.time_budget_notice, once.time_budget_notice);
        assert_eq!(notice(&once).matches("TIME BUDGET:").count(), 1);
        assert!(notice(&once).contains("10 minutes"));
    });
}
