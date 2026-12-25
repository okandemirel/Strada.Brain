//! `agents/unity-editor-lock.test.ts`. The original drives the queue through the orchestrator
//! (W8); here each caller is what the orchestrator wraps in the lock.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::*;
use sb_rt::{Task, start};
use sb_workspace::agents::unity_editor_lock::*;

type Log = Rc<RefCell<Vec<String>>>;

async fn settle() {
    for _ in 0..5 {
        sb_rt::sleep(0.0).await;
    }
}

/// A tool that reports when it entered and left the editor, and holds it open.
fn call(name: &str, tag: &'static str, log: &Log, gate: Task<()>) -> Task<String> {
    let (name, log) = (name.to_owned(), log.clone());
    start(async move {
        with_unity_editor_lock(
            name,
            move || async move {
                log.borrow_mut().push(format!("enter:{tag}"));
                gate.await;
                log.borrow_mut().push(format!("leave:{tag}"));
                format!("verified {tag}")
            },
            None,
        )
        .await
    })
}

#[test]
fn batch_mode_runs_on_a_leases_own_project_copy_queue_too() {
    for name in [
        "unity_playthrough",
        "unity_scene_build",
        "unity_build_player",
        "unity_prerender_frames",
        "unity_install_player",
    ] {
        assert!(is_unity_editor_exclusive_tool(name), "{name}");
    }
    assert!(!is_unity_editor_exclusive_tool("unity_scene_analyze"));
    assert!(!is_unity_editor_exclusive_tool("file_read"));
}

#[test]
fn a_second_unity_verify_change_waits_for_the_first_to_finish() {
    run(async {
        let log = Log::default();
        let (a, b) = (Task::pending(), Task::pending());
        let first = call("unity_verify_change", "A", &log, a.clone());
        settle().await;
        let second = call("unity_verify_change", "B", &log, b.clone());
        settle().await;
        assert_eq!(*log.borrow(), ["enter:A"]);
        a.settle(());
        settle().await;
        assert_eq!(*log.borrow(), ["enter:A", "leave:A", "enter:B"]);
        b.settle(());
        assert_eq!(first.await, "verified A");
        assert_eq!(second.await, "verified B");
        assert_eq!(*log.borrow(), ["enter:A", "leave:A", "enter:B", "leave:B"]);
    });
}

#[test]
fn a_failing_holder_releases_the_editor_to_the_next_caller() {
    run(async {
        let log = Log::default();
        let inner = log.clone();
        let first = start(async move {
            with_unity_editor_lock(
                "unity_compile_check".to_owned(),
                move || async move {
                    inner.borrow_mut().push("enter:boom".to_owned());
                    Err::<String, String>("editor crashed".to_owned())
                },
                None,
            )
            .await
        });
        let gate = Task::pending();
        let second = call("unity_compile_check", "N", &log, gate.clone());
        settle().await;
        assert_eq!(*log.borrow(), ["enter:boom", "enter:N"]);
        gate.settle(());
        assert_eq!(first.await, Err("editor crashed".to_owned()));
        assert_eq!(second.await, "verified N");
    });
}

#[test]
fn a_non_editor_tool_is_not_queued_behind_the_editor() {
    // The orchestrator asks this before it takes the lock.
    assert!(is_unity_editor_exclusive_tool("unity_playmode_verify"));
    assert!(!is_unity_editor_exclusive_tool("file_read"));
}
