//! `src/supervisor/liveness-signal.test.ts`.
#![allow(clippy::unwrap_used)]

mod sup1_support;

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::supervisor::supervisor_types::NodeStatus;
use sb_orchestrate::supervisor::supervisor_dispatcher::SupervisorDispatcher;
use sup1_support::*;

fn pinged(
    status: NodeStatus,
    parallel: f64,
    root_id: Option<&str>,
) -> (Rc<SupervisorDispatcher>, Rc<Cell<usize>>) {
    let pings = Rc::new(Cell::new(0));
    let counted = pings.clone();
    let mut opts = options(
        executor(move |n, _| async move { Ok(result(&n.id, status, "done")) }),
        config(parallel, 5000.0, 3.0),
    );
    opts.on_liveness = Some(Rc::new(move || counted.set(counted.get() + 1)));
    opts.root_id = root_id.map(str::to_string);
    (Rc::new(SupervisorDispatcher::new(opts)), pings)
}

#[test]
fn pings_on_node_transitions_so_a_working_wave_is_not_judged_idle() {
    run(async {
        let (d, pings) = pinged(NodeStatus::Ok, 2.0, None);
        dispatch(
            &d,
            vec![
                tagged("A", "task A", "mock", &[]),
                tagged("B", "task B", "mock", &["A"]),
            ],
        )
        .await;
        assert!(pings.get() >= 2);
    });
}

#[test]
fn still_pings_when_a_node_fails() {
    run(async {
        let (d, pings) = pinged(NodeStatus::Failed, 1.0, None);
        dispatch(&d, vec![tagged("A", "task A", "mock", &[])]).await;
        assert!(pings.get() > 0);
    });
}

#[test]
fn pings_with_no_monitor_attached_the_path_the_watchdog_actually_kills() {
    run(async {
        let (with_monitor, with_pings) = pinged(NodeStatus::Ok, 1.0, Some("root-1"));
        dispatch(&with_monitor, vec![tagged("A", "task A", "mock", &[])]).await;
        let (headless, headless_pings) = pinged(NodeStatus::Ok, 1.0, None);
        dispatch(&headless, vec![tagged("A", "task A", "mock", &[])]).await;
        assert_eq!(headless_pings.get(), with_pings.get());
        assert!(headless_pings.get() > 0);
    });
}

#[test]
fn runs_unchanged_when_no_liveness_hook_is_supplied() {
    run(async {
        let d = dispatcher(
            executor(|n, _| async move { Ok(ok(&n.id)) }),
            config(1.0, 5000.0, 3.0),
        );
        let results = dispatch(&d, vec![tagged("A", "task A", "mock", &[])]).await;
        assert_eq!(results.len(), 1);
    });
}
