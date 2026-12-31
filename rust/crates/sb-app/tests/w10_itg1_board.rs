//! `background-executor.test.ts`, "who sees the board": the two owner-only cases, with the
//! executor, the real monitor bridge and two identified portal sockets.
#![allow(
    clippy::unwrap_used,
    dead_code,
    clippy::disallowed_methods,
    clippy::string_slice
)]

#[path = "../../sb-tasks/tests/bg/mod.rs"]
mod bg;
#[path = "../../sb-web/tests/common/mod.rs"]
mod common;
#[path = "../../sb-tasks/tests/executor_fakes/mod.rs"]
mod executor_fakes;

use std::cell::Cell;
use std::future::Future;
use std::rc::Rc;

use common::web::{Setup, TestPortal, connect_profile};
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::goals::types::GoalTree;
use sb_js::JsString;
use sb_web::dashboard::monitor_bridge::MonitorBridge;

const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

/// The sockets are real, so the clock is too: the channel's idle sweep would otherwise keep
/// a virtual one running for ever.
fn real_time(body: impl Future<Output = ()> + 'static) {
    let dir = tempfile::TempDir::new().unwrap();
    let log = dir.path().join("cases.log");
    sb_log::create_logger("off", log.to_str().unwrap()).unwrap();
    let done = Rc::new(Cell::new(false));
    let flag = done.clone();
    sb_rt::run(async move {
        body.await;
        flag.set(true);
    })
    .unwrap();
    assert!(done.get(), "the case did not run to its end");
}

fn secret_goal_tree() -> GoalTree {
    let mut tree = bg::goal_tree();
    tree.task_description = JsString::from("Rotate the secret payment key");
    let ids: Vec<_> = tree.nodes.iter().map(|(id, _)| id.clone()).collect();
    let mut first = tree.nodes.get(&ids[1]).unwrap().clone();
    first.task = JsString::from("Revoke the secret key in StoreManager");
    tree.nodes.set(ids[1].clone(), first);
    let mut second = tree.nodes.get(&ids[2]).unwrap().clone();
    second.task = JsString::from("Ship the secret patch");
    tree.nodes.set(ids[2].clone(), second);
    tree
}

struct Seen {
    alice_canvas: String,
    bob_canvas: usize,
    bob_sees: String,
}

/// Runs one task of chat-alice with the portal listening; `settled` is the manager call that
/// ends it.
async fn run_with_portal(mocks: &bg::Mocks, tree: GoalTree, settled: &'static str) -> Seen {
    let portal = TestPortal::new(Setup::default());
    let bus = WorkspaceBus::new(|_| {}, sb_rt::date_now);
    let channel = portal.channel.clone();
    let bridge = MonitorBridge::new(
        bus.clone(),
        Rc::new(move |frame: String| {
            channel.broadcast_raw(&frame);
            Ok(())
        }),
    );
    bridge.start();
    let alice = connect_profile(&portal.channel, portal.port, Some(A)).await;
    let bob = connect_profile(&portal.channel, portal.port, Some(B)).await;

    let manager = bg::manager();
    let executor = mocks.executor(&manager);
    executor.set_workspace_bus(bus);
    let task = bg::task_with(|t| {
        t.chat_id = "chat-alice".into();
        t.conversation_id = Some(A.into());
        t.goal_tree = Some(tree);
    });
    let _submitted = bg::enqueue(&executor, task);
    bg::wait_for(settled, || manager.count(settled) > 0).await;
    executor.shutdown().await.unwrap();
    alice.ws.sync().await;
    bob.ws.sync().await;
    let seen = Seen {
        alice_canvas: serde_json::to_string(&alice.ws.of_type("canvas:agent_draw")).unwrap(),
        bob_canvas: bob.ws.of_type("canvas:agent_draw").len(),
        bob_sees: serde_json::to_string(&bob.ws.messages()).unwrap(),
    };
    bridge.stop();
    seen
}

#[test]
fn draws_the_board_and_its_completion_for_the_owner_only() {
    real_time(async {
        let tree = secret_goal_tree();
        let mocks = bg::Mocks::new();
        let decomposed_tree = tree.clone();
        mocks.admit.answer_with(move |params| {
            if let Some(decomposed) = &params.on_goal_decomposed
                && let Err(error) = decomposed(decomposed_tree.clone())
            {
                return std::future::ready(Err(error));
            }
            let mut result = bg::supervisor_result("done", 0.0);
            result.total_nodes = 2.0;
            result.succeeded = 2.0;
            std::future::ready(Ok(bg::supervised(result)))
        });

        let seen = run_with_portal(&mocks, tree, "complete").await;

        assert!(seen.alice_canvas.contains("Rotate the secret payment key"));
        assert!(seen.alice_canvas.contains("Ship the secret patch"));
        assert!(seen.alice_canvas.contains("Status: completed"));
        assert_eq!(seen.bob_canvas, 0);
        assert!(!seen.bob_sees.contains("secret"));
    });
}

#[test]
fn draws_a_failed_board_for_the_owner_only() {
    real_time(async {
        let mocks = bg::Mocks::new();
        mocks.runner.reject("the secret vault refused the key");

        let seen = run_with_portal(&mocks, secret_goal_tree(), "fail").await;

        assert!(
            seen.alice_canvas
                .contains("Blocked: the secret vault refused the key"),
            "{}",
            seen.alice_canvas
        );
        assert_eq!(seen.bob_canvas, 0);
        assert!(!seen.bob_sees.contains("secret"));
    });
}
