//! `src/supervisor/completed-plan-on-resume.test.ts`, and the one heartbeat case of
//! `src/agents/liveness-hub.test.ts` left for the supervisor's unit. The cases that read the
//! TypeScript source read the Rust source here.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod sup1_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::goals::types::{GoalNode, GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus};
use sb_orchestrate::supervisor::stopped_plan_summary::{StoppedPlan, describe_unapproved_steps};
use sb_orchestrate::supervisor::supervisor_brain::dag::OrderedIds;
use sb_orchestrate::supervisor::supervisor_brain::{
    completed_plan_on_resume, dependent_closure, effective_leaf_dependencies, invalidation_targets,
    stop_after_deadline,
};
use sb_rt::start;
use sup1_support::*;

fn node(id: &str, parent: Option<&str>, status: GoalStatus, deps: &[&str]) -> GoalNode {
    let mut node = goal_node(id, parent, &format!("task {id}"), deps);
    node.status = status;
    node.result = (status == GoalStatus::Completed).then(|| js(&format!("done {id}")));
    node.started_at = Some(2.0);
    node.completed_at = Some(5.0);
    node
}

fn root() -> GoalNode {
    node("root", None, GoalStatus::Pending, &[])
}

fn done(id: &str, parent: &str, deps: &[&str]) -> GoalNode {
    node(id, Some(parent), GoalStatus::Completed, deps)
}

fn pending(id: &str, parent: &str, deps: &[&str]) -> GoalNode {
    node(id, Some(parent), GoalStatus::Pending, deps)
}

fn tree(nodes: Vec<GoalNode>) -> GoalTree {
    goal_tree("mission", nodes)
}

/// The closure of `rejected`, sorted.
fn closure(tree: Option<&GoalTree>, rejected: &[&str]) -> Vec<String> {
    let rejected: OrderedIds = rejected.iter().copied().collect();
    let mut out = dependent_closure(tree, &rejected);
    out.sort();
    out
}

fn targets(tree: Option<&GoalTree>, rejected: &[&str]) -> Vec<String> {
    let rejected: OrderedIds = rejected.iter().copied().collect();
    let mut out = invalidation_targets(tree, &rejected);
    out.sort();
    out
}

fn source(path: &str) -> String {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    std::fs::read_to_string(file).unwrap()
}

fn resume_source() -> String {
    source("src/supervisor/supervisor_brain/resume.rs")
}

fn pipeline_source() -> String {
    source("src/supervisor/supervisor_brain/pipeline.rs")
}

/// From `from` up to the first `to` after it.
fn between<'a>(text: &'a str, from: &str, to: &str) -> &'a str {
    let (_, after) = text.split_once(from).unwrap();
    after.split_once(to).map_or(after, |(body, _)| body)
}

/// The body of the resume branch.
fn resume_branch() -> String {
    let text = resume_source();
    let (_, body) = text.split_once("async fn resume_completed").unwrap();
    body.to_string()
}

fn assert_contains(text: &str, needles: &[&str]) {
    for needle in needles {
        assert!(text.contains(needle), "missing: {needle}");
    }
}

// a resumed task whose saved plan is already complete

#[test]
fn is_done_with_one_ok_result_per_completed_leaf_not_no_sub_tasks_after_decomposition() {
    let t = tree(vec![
        root(),
        done("a", "root", &[]),
        done("b", "root", &[]),
        done("c", "root", &[]),
    ]);
    let r = completed_plan_on_resume(Some(&t)).unwrap();
    assert!(r.success);
    assert!(!r.partial);
    assert_eq!(r.total_nodes, 3.0);
    let outputs: Vec<String> = r.node_results.iter().map(out).collect();
    assert_eq!(outputs, ["done a", "done b", "done c"]);
    let said = r.output.to_string_lossy();
    assert!(said.contains("All 3 planned steps were already completed"));
}

#[test]
fn stays_null_when_any_leaf_is_still_pending_or_failed_when_no_tree_was_saved_or_when_the_tree_has_no_leaves()
 {
    assert!(completed_plan_on_resume(None).is_none());
    assert!(completed_plan_on_resume(Some(&tree(vec![root()]))).is_none());
    for status in [GoalStatus::Pending, GoalStatus::Failed] {
        let t = tree(vec![
            root(),
            done("a", "root", &[]),
            node("b", Some("root"), status, &[]),
        ]);
        assert!(completed_plan_on_resume(Some(&t)).is_none());
    }
}

#[test]
fn scaffolding_parents_do_not_count_as_leaves() {
    let t = tree(vec![
        root(),
        pending("p", "root", &[]),
        done("a", "p", &[]),
        done("b", "p", &[]),
    ]);
    assert_eq!(completed_plan_on_resume(Some(&t)).unwrap().total_nodes, 2.0);
}

#[test]
fn the_supervisor_re_verifies_the_saved_results_before_counting_the_resume_done_codex_2026_09_11_1()
{
    let branch = resume_branch();
    assert_contains(
        &branch,
        &[
            "let checked = already_done.node_results.clone();",
            "aggregator.verify_with_report(checked)",
            "mode: VerificationMode::Always",
            "synthesized.success",
            // Nobody-looked is not approval, the wait is kept alive, and an abort during it
            // is honoured.
            "let unapproved = report.candidates - report.approved;",
            "if unapproved > 0.0 {",
            "synthesized.success = false;",
            // A rejected step is written back as failed so a retry re-runs it.
            "let tree = context.goal_tree.as_ref();",
            "for id in dependent_closure(tree, &rejected)",
            "\"failed\"",
            "with_liveness_heartbeat",
            "Aborted during resume re-verification",
            // A verifier that never settles cannot hold the resume open.
            "let Some(verified) = answered else {",
            "could not be re-verified within",
        ],
    );
}

#[test]
fn a_rejected_step_takes_its_dependents_with_it_codex_2026_09_11_d_5() {
    let t = tree(vec![
        root(),
        done("a", "root", &[]),
        done("b", "root", &["a"]),
        done("c", "root", &["b"]),
        done("d", "root", &[]),
    ]);
    assert_eq!(closure(Some(&t), &["a"]), ["a", "b", "c"]);
    assert_eq!(closure(Some(&t), &["d"]), ["d"]);
    assert_eq!(closure(None, &["a"]), ["a"]);

    // Transitively, whatever order the nodes were inserted in.
    let reversed = tree(vec![
        root(),
        done("z", "root", &["y"]),
        done("y", "root", &["x"]),
        done("x", "root", &[]),
    ]);
    assert_eq!(closure(Some(&reversed), &["x"]), ["x", "y", "z"]);

    // A step that waited on a scaffolding parent waited on its whole subtree.
    let through_parent = tree(vec![
        root(),
        pending("p", "root", &[]),
        done("a", "p", &[]),
        done("b", "root", &["p"]),
        done("c", "root", &["b"]),
        done("e", "root", &[]),
    ]);
    assert_eq!(closure(Some(&through_parent), &["a"]), ["a", "b", "c"]);
    // The parent itself is not invalidated: it has no work of its own.
    assert!(!closure(Some(&through_parent), &["a"]).contains(&"p".to_string()));

    // A parent's own prerequisite is inherited by its children.
    let inherited = tree(vec![
        root(),
        done("a", "root", &[]),
        pending("p", "root", &["a"]),
        done("b", "p", &[]),
    ]);
    assert_eq!(closure(Some(&inherited), &["a"]), ["a", "b"]);

    // A leaf whose dependency is its own scaffolding parent is not invalidated by a sibling.
    let sibling = tree(vec![
        root(),
        pending("p", "root", &[]),
        done("a", "p", &[]),
        done("b", "p", &["p"]),
    ]);
    assert_eq!(closure(Some(&sibling), &["a"]), ["a"]);

    // Inheritance walks the whole ancestor chain.
    let grandparent = tree(vec![
        root(),
        done("a", "root", &[]),
        pending("g", "root", &["a"]),
        pending("p", "g", &[]),
        done("b", "p", &[]),
    ]);
    assert_eq!(closure(Some(&grandparent), &["a"]), ["a", "b"]);
}

#[test]
fn invalidation_and_execution_read_the_same_dependency_list_codex_2026_09_11_g_1_g_7() {
    let t = tree(vec![
        root(),
        done("a", "root", &[]),
        pending("p", "root", &["a"]),
        pending("b", "p", &["p"]),
        pending("c", "root", &["p"]),
    ]);
    let deps = effective_leaf_dependencies(&t);
    let of_node = |id: &str| {
        let mut found = deps.iter().find(|(node, _)| node == id)?.1.clone();
        found.sort();
        Some(found)
    };
    // Scaffolding is not a unit of work, so it has no entry at all.
    assert_eq!(of_node("p"), None);
    // b inherits p's prerequisite and drops its dependency on its own parent.
    assert_eq!(of_node("b").unwrap(), ["a"]);
    // c depends on p, which means p's leaves.
    assert_eq!(of_node("c").unwrap(), ["b"]);
}

#[test]
fn nothing_new_is_verified_after_the_resume_deadline_codex_2026_09_11_e_11() {
    run(async {
        let started: Rc<RefCell<Vec<String>>> = Rc::default();
        let past = Rc::new(Cell::new(false));
        let (log, flag) = (started.clone(), past.clone());
        let guarded = stop_after_deadline(
            Rc::new(move |n: String| {
                log.borrow_mut().push(n);
                start(async { Ok::<_, AppError>("ok".to_string()) })
            }),
            Rc::new(move || flag.get()),
        );
        assert_eq!(guarded("a".to_string()).await.unwrap(), "ok");
        past.set(true);
        let refused = guarded("b".to_string()).await.unwrap_err();
        assert!(refused.message.contains("deadline passed"));
        assert_eq!(*started.borrow(), ["a"]);

        // The deadline is what flips it, and the guard is wired to the flag.
        assert_contains(
            &resume_branch(),
            &[
                "let passed = Rc::new(Cell::new(false));",
                "passed.set(true);",
                "let guard = passed.clone();",
                "stop_after_deadline(call, Rc::new(move || guard.get()))",
            ],
        );
    });
}

#[test]
fn the_rejection_write_preserves_what_the_node_already_recorded_codex_2026_09_11_d_18() {
    let branch = resume_branch();
    let block = between(
        &branch,
        "for id in dependent_closure(",
        "synthesized.success = false;",
    );
    assert_contains(
        block,
        &[
            "n.result.clone()",
            "n.retry_count",
            "n.review_status",
            "review_iterations: node.and_then(|n| n.review_iterations),",
        ],
    );
}

#[test]
fn the_supervisor_asks_it_before_declaring_no_sub_tasks_after_decomposition() {
    let text = pipeline_source();
    let at = text.find("\"No sub-tasks after decomposition\"").unwrap();
    let ask = "completed_plan_on_resume(context.goal_tree.as_ref())";
    assert!(text.find(ask).unwrap() < at);
    // It acts on the answer.
    let branch = between(&text, ask, "\"No sub-tasks after decomposition\"");
    assert_contains(&text, &[&format!("if let Some(done) = {ask}")]);
    assert_contains(branch, &[".resume_completed(done,"]);
    assert!(!branch.contains("if false &&"));
}

// a rejected node takes its dependents with it on the ordinary path too

#[test]
fn invalidates_the_rejected_node_and_the_completed_work_built_against_it() {
    let chain = |second: GoalNode| {
        tree(vec![
            root(),
            done("a", "root", &[]),
            second,
            done("c", "root", &[]),
        ])
    };
    let live = chain(done("b", "root", &["a"]));
    assert_eq!(targets(Some(&live), &["a"]), ["a", "b"]);
    // A dependent that never completed needs no rewrite; the rejection does.
    let pending_b = chain(pending("b", "root", &["a"]));
    assert_eq!(targets(Some(&pending_b), &["a"]), ["a"]);
    assert_eq!(targets(None, &["a"]), ["a"]);
}

#[test]
fn the_ordinary_path_invalidates_from_the_live_tree() {
    let text = pipeline_source();
    let at = text
        .find("for id in invalidation_targets(Some(&live), &rejected)")
        .unwrap();
    assert!(at > text.find("verify_with_report(produced)").unwrap());
    assert_contains(&text, &["nodes: live_nodes.borrow().clone(),"]);
}

#[test]
fn the_closure_itself_reaches_every_dependent_however_deep() {
    let t = tree(vec![
        root(),
        done("a", "root", &[]),
        done("b", "root", &["a"]),
        done("c", "root", &["b"]),
        done("d", "root", &[]),
    ]);
    let reached = closure(Some(&t), &["a"]);
    assert!(reached.contains(&"b".to_string()) && reached.contains(&"c".to_string()));
    assert!(!reached.contains(&"d".to_string()));
}

// the message of a resume whose re-verification failed

fn failed(id: &str, output: &str) -> NodeResult {
    result(id, NodeStatus::Failed, output)
}

fn described(results: &[NodeResult], request: &str, nodes: &[(&str, &str)]) -> String {
    let plan = StoppedPlan {
        request: js(request),
        nodes: nodes
            .iter()
            .map(|(id, task)| ((*id).to_string(), js(task)))
            .collect(),
    };
    describe_unapproved_steps(results, &plan).to_string_lossy()
}

#[test]
fn names_each_step_by_its_task_text_and_carries_no_goal_id() {
    let text = described(
        &[failed("goal_1793abc", "output did not match")],
        "build it",
        &[("goal_1793abc", "Write the level loader")],
    );
    assert!(!text.contains("goal_"));
    assert!(text.contains("Write the level loader"));
    assert!(text.contains("output did not match"));
}

#[test]
fn names_a_step_of_unknown_text_by_its_position_in_the_requests_language() {
    let text = described(
        &[failed("goal_zz", "olmadı")],
        "Lütfen bunu şimdi yapar mısın",
        &[],
    );
    assert!(!text.contains("goal_"));
    assert!(text.contains("1. adım"));
}

#[test]
fn the_supervisor_builds_the_message_through_that_helper_not_from_raw_node_ids() {
    let text = resume_source();
    let branch = between(
        &text,
        "let unapproved = report.candidates - report.approved;",
        "return Ok(synthesized);",
    );
    assert_contains(branch, &["describe_unapproved_steps(&verified,"]);
    assert!(!branch.contains("r.node_id, \":"));
    assert!(!branch.contains("js!(&r.node_id"));
}

// liveness-hub.test.ts

#[test]
fn both_decomposition_call_sites_run_under_the_heartbeat() {
    // Formatting is not part of the check.
    let squeeze = |text: String| text.split_whitespace().collect::<String>();
    assert_contains(
        &squeeze(pipeline_source()),
        &[
            "with_liveness_heartbeat(chat_id.clone(),move||{letplanned=decomposer.decompose_proactive(",
        ],
    );
    assert_contains(
        &squeeze(source(
            "../sb-agent/src/agents/orchestrator_goal_decomposition.rs",
        )),
        &["with_liveness_heartbeat(chat_id,move||asyncmove{decomposer.decompose_proactive("],
    );
}
