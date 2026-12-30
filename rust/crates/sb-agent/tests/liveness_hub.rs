//! `agents/liveness-hub.test.ts`, and the two small helpers of the unit.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::rc::Rc;

use sb_agent::agents::liveness_hub::{
    LivenessListener, notify_task_liveness, subscribe_task_liveness, with_liveness_heartbeat,
};
use sb_agent::agents::orchestrator_free_helpers::reject_when_aborted;
use sb_agent::agents::tool_call_cancel::cancelled_tool_result;
use sb_js::json::Value;
use sb_rt::{AbortController, AbortReason, Task, Thrown, run, sleep, start, use_virtual_time};

fn counter() -> (LivenessListener, Rc<Cell<u32>>) {
    let count = Rc::new(Cell::new(0));
    let seen = count.clone();
    let listener: LivenessListener = Rc::new(move || {
        seen.set(seen.get() + 1);
        Ok(())
    });
    (listener, count)
}

fn timed(body: impl std::future::Future<Output = ()> + 'static) {
    run(async move {
        use_virtual_time();
        body.await;
    })
    .unwrap();
}

#[test]
fn relays_activity_to_the_subscriber_for_the_same_chat_id() {
    timed(async {
        let (listener, seen) = counter();
        let unsubscribe = subscribe_task_liveness("chat-a", listener);
        notify_task_liveness("chat-a");
        assert_eq!(seen.get(), 1);
        unsubscribe();
    });
}

#[test]
fn does_not_relay_across_chat_ids() {
    timed(async {
        let (listener, seen) = counter();
        let unsubscribe = subscribe_task_liveness("chat-a", listener);
        notify_task_liveness("chat-b");
        assert_eq!(seen.get(), 0);
        unsubscribe();
    });
}

#[test]
fn throttles_bursts_to_one_notification_per_interval_then_re_arms() {
    timed(async {
        let (listener, seen) = counter();
        let unsubscribe = subscribe_task_liveness("chat-a", listener);
        for _ in 0..3 {
            notify_task_liveness("chat-a");
        }
        assert_eq!(seen.get(), 1);
        sleep(21_000.0).await;
        notify_task_liveness("chat-a");
        assert_eq!(seen.get(), 2);
        unsubscribe();
    });
}

#[test]
fn stops_relaying_after_unsubscribe() {
    timed(async {
        let (listener, seen) = counter();
        subscribe_task_liveness("chat-a", listener)();
        notify_task_liveness("chat-a");
        assert_eq!(seen.get(), 0);
    });
}

#[test]
fn a_throwing_listener_does_not_break_the_notifier_or_other_listeners() {
    timed(async {
        let bad: LivenessListener = Rc::new(|| Err(Thrown("boom".to_owned())));
        let (good, seen) = counter();
        let unsubscribe_bad = subscribe_task_liveness("chat-a", bad);
        let unsubscribe_good = subscribe_task_liveness("chat-a", good);
        notify_task_liveness("chat-a");
        assert_eq!(seen.get(), 1);
        unsubscribe_bad();
        unsubscribe_good();
    });
}

#[test]
fn throttle_state_resets_when_the_last_subscriber_for_a_chat_leaves() {
    timed(async {
        let (first, _) = counter();
        let unsubscribe = subscribe_task_liveness("chat-a", first);
        notify_task_liveness("chat-a");
        unsubscribe();
        let (second, seen) = counter();
        let unsubscribe = subscribe_task_liveness("chat-a", second);
        notify_task_liveness("chat-a");
        assert_eq!(seen.get(), 1);
        unsubscribe();
    });
}

#[test]
fn a_heartbeat_ticks_at_once_and_on_every_interval_until_the_call_settles() {
    timed(async {
        let (listener, ticks) = counter();
        let (extra, extras) = counter();
        let unsubscribe = subscribe_task_liveness("chat-hb", listener);
        let pending: Task<String> = Task::pending();
        let call = pending.clone();
        let running = start(with_liveness_heartbeat(
            "chat-hb".to_owned(),
            move || async move { call.await },
            Some(extra),
            30_000.0,
        ));
        sb_rt::yield_now().await;
        assert_eq!(extras.get(), 1);
        sleep(95_000.0).await;
        assert!(ticks.get() >= 3);
        assert_eq!(extras.get(), 4);
        pending.settle("done".to_owned());
        assert_eq!(running.await, "done");
        let after = ticks.get();
        sleep(120_000.0).await;
        assert_eq!(ticks.get(), after);
        unsubscribe();
    });
}

#[test]
fn an_abort_rejects_with_the_reason_before_and_after_it_happens() {
    timed(async {
        let controller = AbortController::new();
        let waiting = reject_when_aborted(controller.signal());
        controller.abort(AbortReason::Aborted);
        assert!(waiting.await.is_error());
        assert!(reject_when_aborted(controller.signal()).await.is_error());
    });
}

#[test]
fn a_cancelled_call_is_answered_as_not_run() {
    let result = cancelled_tool_result(Value::from("c2"));
    assert_eq!(result.tool_call_id, Value::from("c2"));
    assert_eq!(
        result.content.to_string_lossy(),
        "Not run: the task was cancelled before this call started."
    );
    assert_eq!(result.is_error, Some(true));
}
