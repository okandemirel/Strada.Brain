//! `dashboard/monitor-lifecycle.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]
#![allow(dead_code)]

mod w10_web2_monitor_support;

use sb_web::dashboard::monitor_lifecycle::MonitorLifecycle;
use serde_json::{Value, json};
use w10_web2_monitor_support::*;

fn setup() -> (MonitorLifecycle, Calls) {
    let (bus, calls) = recording_bus();
    (MonitorLifecycle::new(bus), calls)
}

fn all(calls: &Calls) -> Vec<(String, Value)> {
    calls.borrow().clone()
}

fn of(calls: &Calls, name: &str) -> Vec<Value> {
    calls
        .borrow()
        .iter()
        .filter(|(event, _)| event == name)
        .map(|(_, payload)| payload.clone())
        .collect()
}

fn last(calls: &Calls) -> (String, Value) {
    calls.borrow().last().cloned().unwrap()
}

/// The episode root and the card of the `at`th emit.
fn ids(calls: &Calls, at: usize) -> (String, String) {
    let payload = &calls.borrow()[at].1;
    (
        text(&payload["rootId"]).to_owned(),
        text(&payload["nodes"][0]["id"]).to_owned(),
    )
}

fn root(payload: &Value) -> String {
    text(&payload["rootId"]).to_owned()
}

/// `returns an object with the expected methods`
#[test]
fn has_the_expected_methods() {
    // Compiling is the check: the four are methods of the lifecycle.
    let _ = MonitorLifecycle::request_start;
    let _ = MonitorLifecycle::goal_decomposed;
    let _ = MonitorLifecycle::goal_restructured;
    let _ = MonitorLifecycle::request_end;
}

/// `emits a monitor:dag_init event with a single executing node`
#[test]
fn start_emits_one_executing_node() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "Hello world".into(), None);
    assert_eq!(all(&calls).len(), 1);
    let (event, p) = last(&calls);
    assert_eq!(event, "monitor:dag_init");
    assert_eq!(p["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(p["edges"], json!([]));
    assert_eq!(p["conversationId"], "scope-1");
    let node = &p["nodes"][0];
    assert!(text(&p["rootId"]).starts_with("ep-"));
    assert!(text(&node["id"]).starts_with("req-"));
    assert_ne!(node["id"], p["rootId"]);
    assert_eq!(node["status"], "executing");
    assert_eq!(node["reviewStatus"], "none");
    assert_eq!(node["depth"], 1);
    assert_eq!(node["dependsOn"], json!([]));
}

/// `emits an episode rootId matching the ep-<uuid> pattern with a req-<uuid> node id`
#[test]
fn ids_are_prefixed_uuids() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    let (episode, card) = ids(&calls, 0);
    assert!(is_id(&episode, "ep-"));
    assert!(is_id(&card, "req-"));
}

/// `truncates messages longer than 200 characters and appends ellipsis`
#[test]
fn a_long_message_is_cut() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "A".repeat(250).into(), None);
    let task = text(&last(&calls).1["nodes"][0]["task"]).to_owned();
    assert_eq!(sb_js::len16(&task), 201);
    assert!(task.ends_with('\u{2026}'));
    assert!(task.starts_with('A'));
}

/// `preserves messages exactly at the 200-character limit`
#[test]
fn a_message_at_the_limit_is_kept() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "B".repeat(200).into(), None);
    assert_eq!(last(&calls).1["nodes"][0]["task"], "B".repeat(200));
}

/// `preserves short messages without truncation`
#[test]
fn a_short_message_is_kept() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "Short msg".into(), None);
    assert_eq!(last(&calls).1["nodes"][0]["task"], "Short msg");
}

/// `continues the SAME episode for a follow-up request that arrives while the prior one is still in-progress`
#[test]
fn a_follow_up_joins_the_open_episode() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "first".into(), None);
    lc.request_start("scope-1", "second".into(), None);
    let (first, second) = (ids(&calls, 0), ids(&calls, 1));
    assert_eq!(second.0, first.0);
    assert_ne!(second.1, first.1);
}

/// `opens a NEW episode after the prior one went terminal (complete)`
#[test]
fn a_new_episode_after_a_complete_one() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "first".into(), None);
    let first = ids(&calls, 0).0;
    lc.request_end("scope-1", false, None);
    lc.request_start("scope-1", "second".into(), None);
    let second = root(&last(&calls).1);
    assert_ne!(second, first);
    assert!(second.starts_with("ep-"));
}

/// `opens a NEW episode after the prior one went terminal (failed)`
#[test]
fn a_new_episode_after_a_failed_one() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "first".into(), None);
    let first = ids(&calls, 0).0;
    lc.request_end("scope-1", true, None);
    lc.request_start("scope-1", "second".into(), None);
    let second = root(&last(&calls).1);
    assert_ne!(second, first);
    assert!(second.starts_with("ep-"));
}

/// `rolls over even on a same-tick re-entrant requestStart after requestEnd (terminal entry kept, not deleted)`
#[test]
fn rolls_over_right_after_the_end() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "first".into(), None);
    let first = ids(&calls, 0).0;
    lc.request_end("scope-1", false, None);
    lc.request_start("scope-1", "second".into(), None);
    assert_ne!(root(&last(&calls).1), first);
}

/// `emits monitor:task_update with status completed on success`
#[test]
fn end_settles_the_card_completed() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    let (episode, card) = ids(&calls, 0);
    lc.request_end("scope-1", false, None);
    assert_eq!(all(&calls).len(), 2);
    assert_eq!(
        last(&calls),
        (
            "monitor:task_update".to_owned(),
            json!({"rootId": episode, "nodeId": card, "status": "completed", "conversationId": "scope-1"})
        )
    );
}

/// `emits monitor:task_update with status failed when failed=true`
#[test]
fn end_settles_the_card_failed() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    let (episode, card) = ids(&calls, 0);
    lc.request_end("scope-1", true, None);
    assert_eq!(all(&calls).len(), 2);
    assert_eq!(
        last(&calls),
        (
            "monitor:task_update".to_owned(),
            json!({"rootId": episode, "nodeId": card, "status": "failed", "conversationId": "scope-1"})
        )
    );
}

/// `is a no-op when called without a prior requestStart`
#[test]
fn end_without_a_start_is_nothing() {
    let (lc, calls) = setup();
    lc.request_end("unknown-scope", false, None);
    assert!(all(&calls).is_empty());
}

/// `is a no-op on the second call (already cleaned up)`
#[test]
fn a_second_end_is_nothing() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    lc.request_end("scope-1", false, None);
    lc.request_end("scope-1", false, None);
    assert_eq!(all(&calls).len(), 2);
}

/// `emits monitor:dag_init with the converted goal tree payload`
#[test]
fn decomposed_emits_the_tree() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    let episode = ids(&calls, 0).0;
    lc.goal_decomposed("scope-1", &small_tree(), None);
    assert_eq!(all(&calls).len(), 3);
    let (event, p) = last(&calls);
    assert_eq!(event, "monitor:dag_init");
    assert_eq!(p["rootId"], episode);
    assert_ne!(p["rootId"], "goal_root");
    assert_eq!(p["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(p["conversationId"], "scope-1");
}

/// `settles the superseded simple node to completed before emitting the tree`
#[test]
fn decomposed_settles_the_card_first() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    let (episode, card) = ids(&calls, 0);
    lc.goal_decomposed("scope-1", &small_tree(), None);
    let (event, p) = all(&calls)[1].clone();
    assert_eq!(event, "monitor:task_update");
    assert_eq!(p["rootId"], episode);
    assert_eq!(p["nodeId"], card);
    assert_eq!(p["status"], "completed");
}

/// `emits the decomposed goal tree UNDER the episode root (not a sibling goalTree root)`
#[test]
fn the_tree_is_under_the_episode_root() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    let episode = ids(&calls, 0).0;
    lc.goal_decomposed("scope-1", &small_tree(), None);
    let (event, p) = all(&calls)[2].clone();
    assert_eq!(event, "monitor:dag_init");
    assert_eq!(p["rootId"], episode);
    assert_ne!(p["rootId"], "goal_root");
}

/// `emits a restructure UNDER the active episode root`
#[test]
fn a_restructure_is_under_the_episode_root() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    let episode = ids(&calls, 0).0;
    lc.goal_decomposed("scope-1", &small_tree(), None);
    lc.goal_restructured("scope-1", &small_tree(), None);
    let (event, p) = last(&calls);
    assert_eq!(event, "monitor:dag_restructure");
    assert_eq!(p["rootId"], episode);
}

/// `settles the simple task on decomposition so requestEnd adds no card task_update`
#[test]
fn end_after_decomposition_adds_nothing() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    lc.goal_decomposed("scope-1", &small_tree(), None);
    lc.request_end("scope-1", false, None);
    assert_eq!(all(&calls).len(), 3);
    assert_eq!(of(&calls, "monitor:task_update").len(), 1);
}

/// `works even without a prior requestStart (no simple node to settle)`
#[test]
fn decomposed_without_a_start_emits_the_tree() {
    let (lc, calls) = setup();
    lc.goal_decomposed("scope-1", &small_tree(), None);
    assert_eq!(all(&calls).len(), 1);
    assert_eq!(last(&calls).0, "monitor:dag_init");
}

/// `emits monitor:dag_restructure with the converted goal tree payload`
#[test]
fn restructured_emits_the_tree() {
    let (lc, calls) = setup();
    lc.goal_restructured("scope-1", &small_tree(), None);
    assert_eq!(all(&calls).len(), 1);
    let (event, p) = last(&calls);
    assert_eq!(event, "monitor:dag_restructure");
    assert_eq!(p["rootId"], "goal_root");
    assert_eq!(p["conversationId"], "scope-1");
}

/// `tracks lifecycles independently per scope`
#[test]
fn scopes_are_apart() {
    let (lc, calls) = setup();
    lc.request_start("scope-A", "msg A".into(), None);
    lc.request_start("scope-B", "msg B".into(), None);
    let (a, b) = (ids(&calls, 0).0, ids(&calls, 1).0);
    assert_ne!(a, b);
    lc.request_end("scope-A", false, None);
    assert_eq!(all(&calls).len(), 3);
    assert_eq!(last(&calls).1["rootId"], a);
    assert_eq!(last(&calls).1["status"], "completed");
    lc.request_end("scope-B", false, None);
    assert_eq!(last(&calls).1["rootId"], b);
}

/// `goalDecomposed on one scope does not affect another`
#[test]
fn decomposing_one_scope_leaves_the_other() {
    let (lc, calls) = setup();
    lc.request_start("scope-A", "msg A".into(), None);
    lc.request_start("scope-B", "msg B".into(), None);
    let b = ids(&calls, 1).0;
    lc.goal_decomposed("scope-A", &small_tree(), None);
    lc.request_end("scope-A", false, None);
    lc.request_end("scope-B", false, None);
    let (event, p) = last(&calls);
    assert_eq!(event, "monitor:task_update");
    assert_eq!(p["rootId"], b);
}

/// `a worker presenting the parent monitorScope JOINs the parent episode (NO new episode)`
#[test]
fn a_worker_joins_the_parent_episode() {
    let (lc, calls) = setup();
    lc.request_start("parent-scope", "root request".into(), None);
    let parent = ids(&calls, 0).0;
    lc.join_episode("worker-scope-1", "sub-goal A".into(), Some("parent-scope"));
    let p = all(&calls)[1].1.clone();
    assert_eq!(p["rootId"], parent);
    assert_eq!(p["conversationId"], "parent-scope");
    assert!(text(&p["nodes"][0]["id"]).starts_with("req-"));
}

/// `multiple workers all roll up to the ONE parent episode (no spray)`
#[test]
fn many_workers_share_one_episode() {
    let (lc, calls) = setup();
    lc.request_start("parent-scope", "decomposed request".into(), None);
    let parent = ids(&calls, 0).0;
    for (worker, task) in [
        ("worker-1", "Analyze the current AI level"),
        ("worker-2", "Implement a level solvability check"),
        ("worker-3", "Write tests"),
    ] {
        lc.join_episode(worker, task.into(), Some("parent-scope"));
    }
    let inits = of(&calls, "monitor:dag_init");
    assert_eq!(inits.len(), 4);
    assert!(inits.iter().all(|p| p["rootId"] == parent.as_str()));
    assert!(inits.iter().all(|p| p["conversationId"] == "parent-scope"));
}

/// `joinEpisode is a no-op when NO parent episode is open (never mints a sibling)`
#[test]
fn joining_without_a_parent_is_nothing() {
    let (lc, calls) = setup();
    lc.join_episode(
        "worker-scope",
        "orphan sub-goal".into(),
        Some("parent-scope"),
    );
    assert!(all(&calls).is_empty());
}

/// `joinEpisode does not mint nor roll the parent episode over (stays open while workers run)`
#[test]
fn joining_leaves_the_parent_open() {
    let (lc, calls) = setup();
    lc.request_start("parent-scope", "root".into(), None);
    let parent = ids(&calls, 0).0;
    lc.join_episode("worker-1", "sub".into(), Some("parent-scope"));
    lc.request_start("parent-scope", "follow-up".into(), None);
    assert_eq!(last(&calls).1["rootId"], parent);
}

/// `the episode stays OPEN while a sub-task completes (joinEpisodeEnd does NOT mark terminal)`
#[test]
fn a_finished_sub_task_leaves_the_episode_open() {
    let (lc, calls) = setup();
    lc.request_start("parent-scope", "root".into(), None);
    let parent = ids(&calls, 0).0;
    lc.join_episode("worker-1", "sub-goal A".into(), Some("parent-scope"));
    let card = ids(&calls, 1).1;
    lc.join_episode_end("worker-1", false, Some("parent-scope"));
    let (event, p) = last(&calls);
    assert_eq!(event, "monitor:task_update");
    assert_eq!((&p["rootId"], &p["nodeId"]), (&json!(parent), &json!(card)));
    assert_eq!(p["status"], "completed");
    lc.request_start("parent-scope", "still going".into(), None);
    assert_eq!(last(&calls).1["rootId"], parent);
}

/// `the episode closes ONLY on the whole-goal root requestEnd; a NEW request then opens a NEW episode`
#[test]
fn only_the_root_end_closes_the_episode() {
    let (lc, calls) = setup();
    lc.request_start("parent-scope", "root".into(), None);
    let first = ids(&calls, 0).0;
    lc.join_episode("worker-1", "sub A".into(), Some("parent-scope"));
    lc.join_episode_end("worker-1", false, Some("parent-scope"));
    lc.join_episode("worker-2", "sub B".into(), Some("parent-scope"));
    lc.join_episode_end("worker-2", true, Some("parent-scope"));
    lc.request_end("parent-scope", false, None);
    lc.request_start("parent-scope", "next goal".into(), None);
    let second = root(&last(&calls).1);
    assert_ne!(second, first);
    assert!(second.starts_with("ep-"));
}

/// `a decomposed sub-goal worker grows the PARENT board (goalDecomposed honors monitorScope)`
#[test]
fn a_worker_tree_grows_the_parent_board() {
    let (lc, calls) = setup();
    lc.request_start("parent-scope", "root".into(), None);
    let parent = ids(&calls, 0).0;
    lc.join_episode("worker-1", "sub-goal".into(), Some("parent-scope"));
    lc.goal_decomposed("worker-1", &small_tree(), Some("parent-scope"));
    let (event, p) = last(&calls);
    assert_eq!(event, "monitor:dag_init");
    assert_eq!(p["rootId"], parent);
    assert_eq!(p["conversationId"], "parent-scope");
}

/// `absent monitorScope ⇒ byte-identical to the prior per-scope behavior`
#[test]
fn without_a_monitor_scope_the_request_scope_holds() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    let p = last(&calls).1;
    assert!(text(&p["rootId"]).starts_with("ep-"));
    assert_eq!(p["conversationId"], "scope-1");
    lc.request_end("scope-1", false, None);
    assert_eq!(all(&calls).len(), 2);
    assert_eq!(last(&calls).1["conversationId"], "scope-1");
}

/// `requestEnd settles the LATEST request's card within a continued episode`
#[test]
fn end_settles_the_latest_card() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "first".into(), None);
    lc.request_start("scope-1", "second".into(), None);
    let (episode, card) = ids(&calls, 1);
    lc.request_end("scope-1", false, None);
    let p = all(&calls)[2].1.clone();
    assert_eq!(p["rootId"], episode);
    assert_eq!(p["nodeId"], card);
}

/// `settles BOTH cards when two concurrent same-scope requests overlap (no card lingers 'executing')`
#[test]
fn two_ends_settle_both_cards() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "interactive".into(), None);
    lc.request_start("scope-1", "background".into(), None);
    let (first, second) = (ids(&calls, 0).1, ids(&calls, 1).1);
    assert_ne!(first, second);
    lc.request_end("scope-1", false, None);
    lc.request_end("scope-1", false, None);
    let settled: Vec<Value> = of(&calls, "monitor:task_update")
        .iter()
        .map(|p| p["nodeId"].clone())
        .collect();
    assert_eq!(settled, vec![json!(second), json!(first)]);
}

/// `handles empty string user message`
#[test]
fn an_empty_message_is_kept() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "".into(), None);
    assert_eq!(last(&calls).1["nodes"][0]["task"], "");
}

/// `requestEnd with failed=false behaves like default (completed)`
#[test]
fn end_not_failed_is_completed() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    lc.request_end("scope-1", false, None);
    assert_eq!(last(&calls).1["status"], "completed");
}

/// `keeps the conversation scope (chat-level grouping) stable across an episode rollover`
#[test]
fn the_conversation_scope_survives_a_rollover() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "first".into(), None);
    lc.request_end("scope-1", false, None);
    lc.request_start("scope-1", "second".into(), None);
    let inits = of(&calls, "monitor:dag_init");
    assert_eq!(inits.len(), 2);
    assert!(inits.iter().all(|p| p["conversationId"] == "scope-1"));
    assert_ne!(inits[0]["rootId"], inits[1]["rootId"]);
}

/// `first batch supersedes the simple card then seeds a step-0 executing node`
#[test]
fn the_first_batch_seeds_step_zero() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "do a thing".into(), None);
    let (episode, card) = ids(&calls, 0);
    calls.borrow_mut().clear();
    lc.step_batch("scope-1", 0.0, "read_file, edit_file", None, None);
    let seen = all(&calls);
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0],
        (
            "monitor:task_update".to_owned(),
            json!({"rootId": episode, "nodeId": card, "status": "completed", "conversationId": "scope-1"})
        )
    );
    let (event, dag) = &seen[1];
    assert_eq!(event, "monitor:dag_init");
    assert_eq!(dag["rootId"], episode);
    assert_eq!(dag["conversationId"], "scope-1");
    assert_eq!(dag["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(dag["nodes"][0]["id"], "step-0");
    assert_eq!(dag["nodes"][0]["status"], "executing");
    assert_eq!(dag["nodes"][0]["task"], "read_file, edit_file");
}

/// `ALIGNS dag_init node ids with the per-batch task_update node ids`
#[test]
fn step_ids_are_aligned() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    lc.step_batch("scope-1", 0.0, "toolA", None, None);
    calls.borrow_mut().clear();
    lc.step_batch("scope-1", 1.0, "toolB", None, None);
    assert!(
        of(&calls, "monitor:task_update")
            .iter()
            .all(|p| !text(&p["nodeId"]).starts_with("step-"))
    );
    let dag = of(&calls, "monitor:dag_init")[0].clone();
    let nodes: Vec<(&str, &str)> = dag["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (text(&n["id"]), text(&n["status"])))
        .collect();
    assert_eq!(
        nodes,
        vec![("step-0", "completed"), ("step-1", "executing")]
    );
    assert_eq!(
        dag["edges"],
        json!([{"source": "step-0", "target": "step-1"}])
    );
}

/// `marks a batch whose tools all FAILED as failed, not completed (Codex 2026-09-13 AG#16)`
#[test]
fn a_failed_batch_is_marked_failed() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    lc.step_batch("scope-1", 0.0, "dotnet_build", None, None);
    calls.borrow_mut().clear();
    lc.step_batch("scope-1", 1.0, "file_read", None, Some(true));
    let dag = of(&calls, "monitor:dag_init")[0].clone();
    assert_eq!(dag["nodes"][0]["status"], "failed");
    assert_eq!(dag["nodes"][1]["status"], "executing");
}

/// `requestEnd settles the final in-flight step node (completed)`
#[test]
fn end_completes_the_last_step() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    lc.step_batch("scope-1", 0.0, "toolA", None, None);
    lc.step_batch("scope-1", 1.0, "toolB", None, None);
    calls.borrow_mut().clear();
    lc.request_end("scope-1", false, None);
    let settle = of(&calls, "monitor:task_update")
        .into_iter()
        .find(|p| p["nodeId"] == "step-1")
        .unwrap();
    assert_eq!(settle["status"], "completed");
}

/// `requestEnd(failed) settles the final in-flight step node as failed`
#[test]
fn a_failed_end_fails_the_last_step() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    lc.step_batch("scope-1", 0.0, "toolA", None, None);
    calls.borrow_mut().clear();
    lc.request_end("scope-1", true, None);
    let settle = of(&calls, "monitor:task_update")
        .into_iter()
        .find(|p| p["nodeId"] == "step-0")
        .unwrap();
    assert_eq!(settle["status"], "failed");
}

/// `is a no-op when no episode is open (never mints a sibling root)`
#[test]
fn a_batch_without_an_episode_is_nothing() {
    let (lc, calls) = setup();
    lc.step_batch("no-episode-scope", 0.0, "toolA", None, None);
    assert!(all(&calls).is_empty());
}

/// `is a no-op after the episode went terminal`
#[test]
fn a_batch_after_the_end_is_nothing() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    lc.request_end("scope-1", false, None);
    calls.borrow_mut().clear();
    lc.step_batch("scope-1", 0.0, "toolA", None, None);
    assert!(all(&calls).is_empty());
}

/// `is a NO-OP once the board is a decomposed goal tree (goalDecomposed re-rooted it) — AUTHORITATIVE suppression`
#[test]
fn no_steps_on_a_decomposed_board() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    lc.goal_decomposed("scope-1", &small_tree(), None);
    calls.borrow_mut().clear();
    lc.step_batch("scope-1", 0.0, "toolA", None, None);
    lc.step_batch("scope-1", 1.0, "toolB", None, None);
    assert!(all(&calls).is_empty());
}

/// `is a NO-OP once the board is a goal tree via a reactive re-plan (goalRestructured)`
#[test]
fn no_steps_on_a_replanned_board() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    lc.goal_restructured("scope-1", &small_tree(), None);
    calls.borrow_mut().clear();
    lc.step_batch("scope-1", 0.0, "toolA", None, None);
    assert!(all(&calls).is_empty());
}

/// `goal-tree suppression holds even if goalDecomposed arrives AFTER some plain-loop steps`
#[test]
fn no_steps_once_decomposed_late() {
    let (lc, calls) = setup();
    lc.request_start("scope-1", "msg".into(), None);
    lc.step_batch("scope-1", 0.0, "toolA", None, None);
    lc.goal_decomposed("scope-1", &small_tree(), None);
    calls.borrow_mut().clear();
    lc.step_batch("scope-1", 1.0, "toolB", None, None);
    assert!(all(&calls).is_empty());
}
