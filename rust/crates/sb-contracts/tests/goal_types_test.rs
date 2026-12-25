//! `goals/types.test.ts`, without the `GoalStorage` cases (see ported-tests.txt).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_contracts::goals::types::*;
use sb_js::JsString;

fn s(text: &str) -> JsString {
    JsString::from(text)
}

fn root() -> GoalNode {
    let id = generate_goal_node_id().unwrap();
    GoalNode {
        id,
        parent_id: None,
        task: s("test"),
        depends_on: vec![],
        depth: 0.0,
        status: GoalStatus::Pending,
        result: None,
        error: None,
        created_at: sb_rt::date_now(),
        updated_at: sb_rt::date_now(),
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    }
}

fn test_tree(plan_summary: Option<&str>) -> GoalTree {
    let node = root();
    GoalTree {
        root_id: node.id.clone(),
        session_id: "test-session".into(),
        task_description: s("Test goal"),
        created_at: node.created_at,
        nodes: [(node.id.clone(), node)].into_iter().collect(),
        plan_summary: plan_summary.map(s),
    }
}

fn block(text: &str) -> Option<GoalBlockOutput> {
    parse_goal_block(&s(text))
}

fn output(text: &str) -> Option<LlmDecompositionOutput> {
    parse_llm_output(&s(text))
}

#[test]
fn defaults_to_0_when_not_set() {
    assert_eq!(root().redecomposition_count.unwrap_or(0.0), 0.0);
}

#[test]
fn can_be_set_to_a_positive_value() {
    let node = GoalNode {
        redecomposition_count: Some(2.0),
        ..root()
    };
    assert_eq!(node.redecomposition_count, Some(2.0));
}

#[test]
fn stores_llm_plan_text() {
    let tree = test_tree(Some("Step 1: Create API. Step 2: Add tests."));
    assert_eq!(
        tree.plan_summary,
        Some(s("Step 1: Create API. Step 2: Add tests."))
    );
}

#[test]
fn is_optional_and_defaults_to_undefined() {
    assert_eq!(test_tree(None).plan_summary, None);
}

#[test]
fn extracts_goal_json_from_triple_backtick_goal_fenced_blocks() {
    let text = r#"Here is a plan for you:

```goal
{
  "isGoal": true,
  "estimatedMinutes": 30,
  "nodes": [
    { "id": "a", "task": "Create API", "dependsOn": [] },
    { "id": "b", "task": "Add tests", "dependsOn": ["a"] }
  ]
}
```

Let me know if you want changes."#;
    let result = block(text).unwrap();
    assert!(result.is_goal);
    assert_eq!(result.estimated_minutes, 30.0);
    assert_eq!(result.nodes.len(), 2);
    assert_eq!(result.nodes[0].id, s("a"));
    assert_eq!(result.nodes[0].task, s("Create API"));
    assert_eq!(result.nodes[1].depends_on, vec![s("a")]);
}

#[test]
fn returns_null_for_a_goal_block_whose_nodes_do_not_form_a_dag() {
    let wrapped = |nodes: &str| {
        format!("```goal\n{{\"isGoal\":true,\"estimatedMinutes\":10,\"nodes\":{nodes}}}\n```")
    };
    let duplicate = r#"[{"id":"s1","task":"Scaffold","dependsOn":[]},{"id":"s2","task":"Write the parser","dependsOn":["s1"]},{"id":"s2","task":"Write the renderer","dependsOn":["s1"]}]"#;
    let dangling = r#"[{"id":"s1","task":"Scaffold","dependsOn":[]},{"id":"s2","task":"Ship","dependsOn":["s9"]}]"#;
    let cycle =
        r#"[{"id":"a","task":"A","dependsOn":["b"]},{"id":"b","task":"B","dependsOn":["a"]}]"#;
    assert_eq!(block(&wrapped(duplicate)), None);
    assert_eq!(block(&wrapped(dangling)), None);
    assert_eq!(block(&wrapped(cycle)), None);
}

#[test]
fn returns_null_for_responses_without_goal_block() {
    let text = "Sure, I can help you build a REST API. What framework would you like?";
    assert_eq!(block(text), None);
}

#[test]
fn returns_null_for_regular_code_blocks() {
    assert_eq!(block("```json\n{\"key\": \"value\"}\n```"), None);
}

#[test]
fn validates_is_goal_estimated_minutes_and_nodes_array_with_zod() {
    for text in [
        "```goal\n{\"estimatedMinutes\": 10, \"nodes\": [{\"id\": \"a\", \"task\": \"x\", \"dependsOn\": []}]}\n```",
        "```goal\n{\"isGoal\": true, \"nodes\": [{\"id\": \"a\", \"task\": \"x\", \"dependsOn\": []}]}\n```",
        "```goal\n{\"isGoal\": true, \"estimatedMinutes\": 5, \"nodes\": []}\n```",
        "```goal\n{\"isGoal\": true, \"estimatedMinutes\": 5}\n```",
        "```goal\n{not valid json}\n```",
    ] {
        assert_eq!(block(text), None, "{text}");
    }
}

#[test]
fn validates_node_structure_within_the_goal_block() {
    let missing_id = "```goal\n{\"isGoal\": true, \"estimatedMinutes\": 5, \"nodes\": [{\"task\": \"x\", \"dependsOn\": []}]}\n```";
    assert_eq!(block(missing_id), None);
    let missing_task = "```goal\n{\"isGoal\": true, \"estimatedMinutes\": 5, \"nodes\": [{\"id\": \"a\", \"dependsOn\": []}]}\n```";
    assert_eq!(block(missing_task), None);
}

#[test]
fn parses_plain_json() {
    let result =
        output(r#"{"nodes": [{"id": "s1", "task": "do stuff", "dependsOn": []}]}"#).unwrap();
    assert_eq!(result.nodes.len(), 1);
    assert_eq!(result.nodes[0].task, s("do stuff"));
}

#[test]
fn finds_the_plan_among_prose_that_carries_braces_of_its_own() {
    let plan = r#"{"nodes": [{"id": "s1", "task": "regenerate the first batch {in place}", "dependsOn": []}]}"#;
    let text = format!(
        "<reasoning>The task mentions batches {{like this}} and the tool splits paths.</reasoning>\nHere is my thinking: the config object looks like {{\"path\": \"Assets\"}} and then the plan.\n{plan}\nThat covers it — see also {{notes}}."
    );
    let result = output(&text).unwrap();
    assert_eq!(
        result.nodes[0].task,
        s("regenerate the first batch {in place}")
    );
}

#[test]
fn accepts_a_numbered_list_when_the_model_wrote_no_json() {
    let text = "<reasoning>long thinking about batches</reasoning>\nHere is the plan:\n1. Measure the open lightmap groups and re-bake the first one, then re-measure, verify and commit\n2. Re-bake the next group, re-measure, verify and commit (after 1)\n- step 3: Re-bake the last group, re-measure, verify and commit | deps: s2\nThat is all.";
    let result = output(text).unwrap();
    let ids: Vec<JsString> = result.nodes.iter().map(|n| n.id.clone()).collect();
    assert_eq!(ids, [s("s1"), s("s2"), s("s3")]);
    assert!(result.nodes[0].depends_on.is_empty());
    assert_eq!(result.nodes[1].depends_on, vec![s("s1")]);
    assert_eq!(
        result.nodes[1].task,
        s("Re-bake the next group, re-measure, verify and commit")
    );
    assert_eq!(result.nodes[2].depends_on, vec![s("s2")]);
    assert_eq!(output("1. do everything"), None);
    assert_eq!(
        output("I would first measure, then regenerate, then verify."),
        None
    );
}

#[test]
fn balanced_objects_is_string_aware_and_returns_each_top_level_object() {
    assert_eq!(
        balanced_objects(&s(r#"a {"x": "}"} b {"y": {"z": 1}} c"#)),
        [s(r#"{"x": "}"}"#), s(r#"{"y": {"z": 1}}"#)]
    );
    assert!(balanced_objects(&s("no objects here }")).is_empty());
}

#[test]
fn parses_json_wrapped_in_markdown_code_fences() {
    let text =
        "```json\n{\"nodes\": [{\"id\": \"s1\", \"task\": \"do stuff\", \"dependsOn\": []}]}\n```";
    assert_eq!(output(text).unwrap().nodes.len(), 1);
}

#[test]
fn strips_reasoning_blocks_before_parsing() {
    let text = "<reasoning>\nLet me think about how to decompose this task...\nI'll break it into analysis and implementation steps.\n</reasoning>\n\n```json\n{\"nodes\": [{\"id\": \"s1\", \"task\": \"Analyze codebase\", \"dependsOn\": []}, {\"id\": \"s2\", \"task\": \"Implement fix\", \"dependsOn\": [\"s1\"]}]}\n```";
    let result = output(text).unwrap();
    assert_eq!(result.nodes.len(), 2);
    assert_eq!(result.nodes[0].task, s("Analyze codebase"));
    assert_eq!(result.nodes[1].depends_on, vec![s("s1")]);
}

#[test]
fn extracts_json_from_text_with_surrounding_prose() {
    let text = "Here is my decomposition plan:\n\n{\"nodes\": [{\"id\": \"s1\", \"task\": \"Step one\", \"dependsOn\": []}]}\n\nI hope this helps!";
    assert_eq!(output(text).unwrap().nodes.len(), 1);
}

#[test]
fn extracts_code_block_from_text_with_surrounding_prose() {
    let text = "Sure, here's the decomposition:\n\n```json\n{\"nodes\": [{\"id\": \"s1\", \"task\": \"First step\", \"dependsOn\": []}]}\n```\n\nLet me know if you want changes.";
    assert_eq!(output(text).unwrap().nodes[0].task, s("First step"));
}

#[test]
fn returns_null_for_text_without_json() {
    assert_eq!(output("not json at all"), None);
}

#[test]
fn returns_null_for_json_that_fails_schema_validation() {
    assert_eq!(output(r#"{"nodes": []}"#), None);
    assert_eq!(output(r#"{"unrelated": true}"#), None);
}

#[test]
fn exports_no_review_gate_helper_that_nothing_enforces() {
    let source = include_str!("../src/goals/types.rs");
    assert!(!source.contains("is_node_truly_done"));
    assert!(!source.contains("get_next_review_status"));
}
