//! Inputs no other test of the crate holds, with what the original answers to them.

#![allow(clippy::unwrap_used)]

mod sup1_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::supervisor::supervisor_types::NodeStatus;
use sb_orchestrate::supervisor::required_evidence::arg_satisfies;
use sb_rt::{Task, set_timeout, start};
use sup1_support::*;

/// `"filter" in parsed` is true of an array: it inherits the method.
#[test]
fn an_argument_list_does_not_show_an_unfiltered_run() {
    let shows = |args: &str| arg_satisfies(&args.into(), "unfiltered", &"true".into());
    for args in [
        "[]",
        "[1]",
        "[null]",
        r#"["filter"]"#,
        r#"[{"filter":"x"}]"#,
    ] {
        assert!(!shows(args), "{args}");
    }
    assert!(shows("{}"));
    assert!(shows(r#"{"mode":"play"}"#));
}

/// Which nodes run when `a` and `b` go on from one promise, `b` failing `late` ticks after `a`
/// gives its slot to `c`.
fn launched(late: usize) -> String {
    let log: Rc<RefCell<String>> = Rc::default();
    let ran = log.clone();
    run(async move {
        let gate: Task<()> = Task::pending();
        let open = gate.clone();
        let execute = executor(move |node, _| {
            ran.borrow_mut().push_str(&node.id);
            let gate = gate.clone();
            async move {
                gate.await;
                if node.id != "b" {
                    return Ok(ok(&node.id));
                }
                for _ in 0..late {
                    start(async {}).await;
                }
                Ok(result("b", NodeStatus::Failed, ""))
            }
        });
        set_timeout(1.0, move || open.settle(()));
        let nodes = ["a", "b", "c"].map(|id| tagged(id, id, "claude", &[]));
        dispatch(
            &dispatcher(execute, config(2.0, 60_000.0, 1.0)),
            nodes.to_vec(),
        )
        .await;
    });
    log.take()
}

/// A freed slot reaches the waiting node two ticks later: a failure counted by then spends the
/// budget, a later one does not hold the node back.
#[test]
fn a_waiting_node_launches_two_ticks_after_the_slot_is_free() {
    let all: Vec<String> = (0..5).map(launched).collect();
    assert_eq!(all, ["ab", "ab", "abc", "abc", "abc"]);
}
