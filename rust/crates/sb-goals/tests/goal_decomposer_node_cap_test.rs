//! `goals/goal-decomposer-node-cap.test.ts`: depth-2 expansion under the total node cap.

#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::goals::types::{GoalStatus, GoalTree};
use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_goals::goals::decompose::prompt::DecompositionContext;
use sb_js::json::Value;
use support::kit::{Logs, Mock, planner, propose, tasks_at};

const DEPTH1_SIX_ONE_FLAGGED: &str = r#"{"nodes":[
  {"id":"s1","task":"Setup infrastructure","dependsOn":[],"needsFurtherDecomposition":true},
  {"id":"s2","task":"Write models","dependsOn":["s1"]},
  {"id":"s3","task":"Write controllers","dependsOn":["s2"]},
  {"id":"s4","task":"Write views","dependsOn":["s2"]},
  {"id":"s5","task":"Write tests","dependsOn":["s3","s4"]},
  {"id":"s6","task":"Write docs","dependsOn":["s5"]}]}"#;

/// Three children; c1 forward-references c3.
const SUB_THREE_WITH_FORWARD_DEP: &str = r#"{"nodes":[
  {"id":"c1","task":"Wire the connection pool","dependsOn":["c3"]},
  {"id":"c2","task":"Seed reference data","dependsOn":["c3"]},
  {"id":"c3","task":"Create the database","dependsOn":[]}]}"#;

const TASK: &str =
    "Build the whole service with infrastructure, models, controllers, views, tests and docs";

/// One capped run. It hands back the log lock it ran under: the log is process-global, and most
/// of these runs warn.
fn run(replies: &[&str], cap: f64, task: &str) -> (std::rc::Rc<Mock>, GoalTree, Logs) {
    let logs = Logs::start();
    let provider = Mock::chat_of(replies);
    let decomposer = planner(provider.clone(), 3.0);
    let mut context = DecompositionContext::new(1.0);
    context.max_total_nodes = Some(cap);
    decomposer.set_decomposition_context(context);
    let tree = propose(&decomposer, "s", task, DecomposeOptions::default()).unwrap();
    (provider, tree, logs)
}

fn six(cap: f64) -> (std::rc::Rc<Mock>, GoalTree, Logs) {
    run(
        &[DEPTH1_SIX_ONE_FLAGGED, SUB_THREE_WITH_FORWARD_DEP],
        cap,
        TASK,
    )
}

fn meta_num(meta: &Value, key: &str) -> Option<f64> {
    meta.get(key).and_then(Value::as_number)
}

fn meta_text(meta: &Value, key: &str) -> Option<String> {
    meta.get(key)
        .and_then(Value::as_str)
        .map(sb_js::JsString::to_string_lossy)
}

#[test]
fn never_writes_a_child_whose_depends_on_points_at_a_node_that_was_not_written() {
    let (_, tree, _logs) = six(8.0);
    assert!(tree.nodes.len() <= 8);
    for (_, node) in tree.nodes.iter() {
        for dep in &node.depends_on {
            assert!(
                tree.nodes.get(dep).is_some(),
                "node \"{}\" depends on {dep}, which is not in the tree",
                node.task.to_string_lossy()
            );
        }
    }
}

#[test]
fn skips_the_expansion_entirely_all_or_nothing_when_the_children_do_not_fit() {
    let (_, tree, _logs) = six(8.0);
    assert_eq!(tasks_at(&tree, 2.0).len(), 0);
    let parent = tree
        .nodes
        .iter()
        .find(|(_, n)| n.task == "Setup infrastructure")
        .unwrap();
    assert_eq!(parent.1.status, GoalStatus::Pending);
}

#[test]
fn warns_naming_the_parent_how_many_children_were_wanted_and_how_many_slots_remained() {
    let (_, _, logs) = six(9.0);
    let meta = logs.warning("node cap").unwrap().meta;
    assert_eq!(
        meta_text(&meta, "parentTask").as_deref(),
        Some("Setup infrastructure")
    );
    assert_eq!(meta_num(&meta, "wanted"), Some(3.0));
    assert_eq!(meta_num(&meta, "remainingSlots"), Some(2.0));
    assert_eq!(meta_num(&meta, "maxTotalNodes"), Some(9.0));
}

#[test]
fn still_expands_fully_when_the_children_fit_under_the_cap() {
    let (_, tree, logs) = six(12.0);
    assert_eq!(tasks_at(&tree, 2.0).len(), 3);
    assert_eq!(tree.nodes.len(), 10);
    assert!(logs.warning("node cap").is_none());
}

#[test]
fn warns_when_flagged_parents_are_left_unexpanded_because_the_cap_is_already_full() {
    let two_flagged = r#"{"nodes":[
      {"id":"s1","task":"Part A","dependsOn":[],"needsFurtherDecomposition":true},
      {"id":"s2","task":"Part B","dependsOn":[],"needsFurtherDecomposition":true}]}"#;
    let two_children = r#"{"nodes":[
      {"id":"a1","task":"A step 1","dependsOn":[]},
      {"id":"a2","task":"A step 2","dependsOn":["a1"]}]}"#;
    let (_, tree, logs) = run(
        &[two_flagged, two_children],
        5.0,
        "Do part A and part B, each of which is a multi-step piece of work",
    );
    assert_eq!(tree.nodes.len(), 5);
    let meta = logs.warning("left unexpanded").unwrap().meta;
    let left: Vec<String> = meta
        .get("unexpandedTasks")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap().to_string_lossy())
        .collect();
    assert_eq!(left, ["Part B"]);
    assert_eq!(meta_num(&meta, "maxTotalNodes"), Some(5.0));
}

#[test]
fn does_not_issue_the_depth_2_llm_call_when_only_one_slot_remains() {
    let (provider, tree, _logs) = six(8.0);
    assert_eq!(provider.chats(), 1);
    assert_eq!(tasks_at(&tree, 2.0).len(), 0);
    assert_eq!(tree.nodes.len(), 7);
}

#[test]
fn warns_with_the_slots_it_actually_counted_and_claims_no_answer_it_never_asked_for() {
    let (_, _, logs) = six(8.0);
    let meta = logs.warning("not attempted").unwrap().meta;
    assert_eq!(
        meta_text(&meta, "parentTask").as_deref(),
        Some("Setup infrastructure")
    );
    assert_eq!(meta_num(&meta, "remainingSlots"), Some(1.0));
    assert_eq!(meta_num(&meta, "maxTotalNodes"), Some(8.0));
    assert_eq!(meta.get("wanted"), None);
}

#[test]
fn still_issues_the_depth_2_call_as_soon_as_two_slots_remain() {
    let (provider, _, logs) = six(9.0);
    assert_eq!(provider.chats(), 2);
    assert!(logs.warning("not attempted").is_none());
}

#[test]
fn leaves_a_two_slot_expansion_that_fits_fully_intact() {
    let two_children = r#"{"nodes":[
      {"id":"c1","task":"Provision the host","dependsOn":[]},
      {"id":"c2","task":"Install the runtime","dependsOn":["c1"]}]}"#;
    let (_, tree, _logs) = run(&[DEPTH1_SIX_ONE_FLAGGED, two_children], 9.0, TASK);
    assert_eq!(tasks_at(&tree, 2.0).len(), 2);
    assert_eq!(tree.nodes.len(), 9);
}
