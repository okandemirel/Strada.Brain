//! `goals/goal-validator.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_contracts::goals::goal_validator::*;
use sb_contracts::goals::types::*;
use sb_js::JsString;
use sb_js::json;

fn s(text: &str) -> JsString {
    JsString::from(text)
}

fn list(texts: &[&str]) -> Vec<JsString> {
    texts.iter().map(|t| s(t)).collect()
}

fn node(id: &str, task: &str, depends_on: &[&str]) -> LlmDecompositionNode {
    LlmDecompositionNode {
        id: s(id),
        task: s(task),
        depends_on: list(depends_on),
        needs_further_decomposition: None,
    }
}

fn ids(nodes: &[LlmDecompositionNode]) -> Vec<JsString> {
    nodes.iter().map(|n| n.id.clone()).collect()
}

fn tasks(nodes: &[LlmDecompositionNode]) -> String {
    let all: Vec<String> = nodes.iter().map(|n| n.task.to_string()).collect();
    all.join(" ")
}

fn sorted(ids: Option<Vec<JsString>>) -> Vec<JsString> {
    let mut ids = ids.unwrap();
    ids.sort();
    ids
}

fn output(text: &str) -> Option<LlmDecompositionOutput> {
    parse_llm_output(&s(text))
}

fn parses(value: &str) -> bool {
    let value = json::parse(value).unwrap();
    llm_decomposition_schema().safe_parse(value).is_ok()
}

fn shape(tasks: &[&str]) -> PlanShapeVerdict {
    judge_plan_shape(&list(tasks))
}

#[test]
fn validates_a_valid_linear_dag_with_correct_topological_order() {
    let nodes = [
        node("A", "Step A", &[]),
        node("B", "Step B", &["A"]),
        node("C", "Step C", &["B"]),
    ];
    let result = validate_dag(&nodes, None);
    assert!(result.valid);
    assert_eq!(result.topological_order, Some(list(&["A", "B", "C"])));
}

#[test]
fn validates_a_valid_parallel_dag() {
    let nodes = [
        node("A", "Step A", &[]),
        node("B", "Step B", &[]),
        node("C", "Step C", &["A", "B"]),
    ];
    let result = validate_dag(&nodes, None);
    assert!(result.valid);
    let order = result.topological_order.unwrap();
    let at = |id: &str| order.iter().position(|o| *o == s(id)).unwrap();
    assert!(at("C") > at("A"));
    assert!(at("C") > at("B"));
}

#[test]
fn detects_a_2_node_cycle() {
    let nodes = [node("A", "Step A", &["B"]), node("B", "Step B", &["A"])];
    let result = validate_dag(&nodes, None);
    assert!(!result.valid);
    assert_eq!(sorted(result.cycle_nodes), list(&["A", "B"]));
}

#[test]
fn detects_a_3_node_cycle() {
    let nodes = [
        node("A", "Step A", &["C"]),
        node("B", "Step B", &["A"]),
        node("C", "Step C", &["B"]),
    ];
    let result = validate_dag(&nodes, None);
    assert!(!result.valid);
    assert_eq!(sorted(result.cycle_nodes), list(&["A", "B", "C"]));
}

#[test]
fn rejects_dangling_depends_on_reference() {
    let nodes = [node("A", "Step A", &[]), node("B", "Step B", &["Z"])];
    let result = validate_dag(&nodes, None);
    assert!(!result.valid);
    assert!(result.dangling_refs.unwrap().contains(&s("Z")));
}

#[test]
fn validates_a_single_node_with_no_dependencies() {
    let result = validate_dag(&[node("A", "Step A", &[])], None);
    assert!(result.valid);
    assert_eq!(result.topological_order, Some(list(&["A"])));
}

#[test]
fn depth_greater_than_max_depth_is_detectable_from_goal_node_depth_field() {
    let max_depth = 3.0;
    let node = GoalNode {
        id: "goal_1".into(),
        parent_id: None,
        task: s("Deep node"),
        depends_on: vec![],
        depth: 5.0,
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
    };
    assert!(node.depth > max_depth);
}

fn is_goal_id(id: &str) -> bool {
    let rest = id.strip_prefix("goal_").and_then(|r| r.split_once('_'));
    rest.is_some_and(|(at, hex)| {
        !at.is_empty()
            && at.bytes().all(|b| b.is_ascii_digit())
            && !hex.is_empty()
            && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

#[test]
fn generate_goal_node_id_produces_a_string_starting_with_goal() {
    assert!(is_goal_id(&generate_goal_node_id().unwrap()));
}

#[test]
fn branded_type_prevents_accidental_assignment_at_type_level() {
    // `typeof id === "string"`: the type says so.
    let id: GoalNodeId = generate_goal_node_id().unwrap();
    assert!(!id.is_empty());
}

#[test]
fn parses_valid_json() {
    let result = output(
        r#"{"nodes":[{"id":"1","task":"Do thing","dependsOn":[]},{"id":"2","task":"Do other","dependsOn":["1"]}]}"#,
    )
    .unwrap();
    assert_eq!(result.nodes.len(), 2);
    assert_eq!(result.nodes[0].id, s("1"));
    assert_eq!(result.nodes[1].depends_on, list(&["1"]));
}

#[test]
fn parses_markdown_fenced_json() {
    let result = output(
        "```json\n{\"nodes\": [{\"id\": \"a\", \"task\": \"test\", \"dependsOn\": []}]}\n```",
    );
    assert_eq!(result.unwrap().nodes[0].id, s("a"));
}

#[test]
fn parses_markdown_fenced_json_without_language_tag() {
    let result =
        output("```\n{\"nodes\": [{\"id\": \"b\", \"task\": \"test2\", \"dependsOn\": []}]}\n```");
    assert_eq!(result.unwrap().nodes[0].id, s("b"));
}

#[test]
fn returns_null_for_invalid_json() {
    assert_eq!(output("this is not json {{{"), None);
}

#[test]
fn returns_null_for_missing_required_fields() {
    assert_eq!(output(r#"{"nodes":[{"id":"1"}]}"#), None);
}

#[test]
fn returns_null_for_empty_nodes_array() {
    assert_eq!(output(r#"{"nodes":[]}"#), None);
}

#[test]
fn strips_extra_fields_and_still_validates() {
    let result = output(
        r#"{"nodes":[{"id":"1","task":"Do thing","dependsOn":[],"extraField":true}],"otherKey":"ignored"}"#,
    );
    assert_eq!(result.unwrap().nodes[0].id, s("1"));
}

#[test]
fn parses_past_an_unclosed_reasoning_block_when_the_json_still_follows() {
    let text = "<reasoning>\nLet me analyze this task carefully. The user wants me to decompose\n{\"nodes\": [{\"id\": \"s1\", \"task\": \"Scene\", \"dependsOn\": []}]}";
    assert_eq!(output(text).unwrap().nodes[0].id, s("s1"));
    assert_eq!(
        output("<reasoning>\nthinking forever without an answer"),
        None
    );
}

#[test]
fn handles_needs_further_decomposition_optional_boolean() {
    let result = output(
        r#"{"nodes":[{"id":"1","task":"Complex task","dependsOn":[],"needsFurtherDecomposition":true},{"id":"2","task":"Simple task","dependsOn":["1"]}]}"#,
    )
    .unwrap();
    assert_eq!(result.nodes[0].needs_further_decomposition, Some(true));
    assert_eq!(result.nodes[1].needs_further_decomposition, None);
}

#[test]
fn validates_a_structurally_correct_llm_output() {
    assert!(parses(
        r#"{"nodes":[{"id":"1","task":"First","dependsOn":[]},{"id":"2","task":"Second","dependsOn":["1"]}]}"#
    ));
}

#[test]
fn rejects_empty_nodes_array() {
    assert!(!parses(r#"{"nodes":[]}"#));
}

#[test]
fn rejects_node_with_empty_id() {
    assert!(!parses(
        r#"{"nodes":[{"id":"","task":"test","dependsOn":[]}]}"#
    ));
}

#[test]
fn rejects_node_with_empty_task() {
    assert!(!parses(
        r#"{"nodes":[{"id":"1","task":"","dependsOn":[]}]}"#
    ));
}

#[test]
fn defaults_depends_on_to_empty_array_when_missing() {
    let value = json::parse(r#"{"nodes":[{"id":"1","task":"test"}]}"#).unwrap();
    let data = llm_decomposition_schema().safe_parse(value).unwrap();
    assert_eq!(
        json::stringify(&data).unwrap(),
        r#"{"nodes":[{"id":"1","task":"test","dependsOn":[]}]}"#
    );
}

#[test]
fn rejects_more_than_20_nodes() {
    let nodes: Vec<String> = (0..21)
        .map(|i| format!(r#"{{"id":"node_{i}","task":"Task {i}","dependsOn":[]}}"#))
        .collect();
    assert!(!parses(&format!(r#"{{"nodes":[{}]}}"#, nodes.join(","))));
}

#[test]
fn rejects_the_seven_node_exploration_plan_measured_2026_09_08() {
    let verdict = shape(&[
        "Explore project structure: vault_search for GDD, modules, scenes, prefabs, audio, and existing patterns",
        "vault_search for GDD files including docs/design/overview.md",
        "vault_search for module definitions and scripts",
        "vault_search for scene files",
        "vault_search for prefab files",
        "vault_search for audio assets",
        "Read docs/design/overview.md structure and extract key game design requirements",
    ]);
    assert!(verdict.exploration_only);
    assert_eq!(verdict.work_nodes, 0);
    assert_eq!(verdict.exploration_nodes, 7);
}

#[test]
fn accepts_a_plan_with_at_least_one_node_that_changes_the_project() {
    let only = |tasks: &[&str]| shape(tasks).exploration_only;
    assert!(!only(&[
        "Read the GDD",
        "Generate the bishop sprites with unity_generate_sprite and bind them"
    ]));
    assert!(!only(&["vault_search for everything"]));
    assert!(!only(&[]));
    assert!(!only(&["Step 1", "Step 2"]));
    assert!(!only(&["Read the GDD", "Step 2"]));
}

#[test]
fn does_not_reject_real_work_phrased_with_extract_map_document_locate_find() {
    let plans: [&[&str]; 4] = [
        &[
            "Extract the shared movement logic into a MovementBase class",
            "Map legacy enemy IDs to the new EnemyKind enum",
            "Document the migration in CHANGELOG.md",
        ],
        &[
            "Extract PlayerController's input handling into InputReader.cs",
            "Extract the camera follow into CameraRig.cs",
        ],
        &[
            "Map the gamepad axes to the InputActions asset",
            "Document the control scheme in docs/controls.md",
        ],
        &[
            "Inspect the compile error in OpeningBook.cs and fix the missing using",
            "Locate the null prefab reference and bind it",
        ],
    ];
    for plan in plans {
        assert!(!shape(plan).exploration_only);
    }
}

#[test]
fn names_the_requests_whose_plan_is_legitimately_reading() {
    for t in [
        "Review the opening-drill module and report what is short or duplicated",
        "Audit the shipped scenes against the GDD",
        "Analyze why the chess-clock module stalls",
        "Please summarize the delivery report",
        "Report on placeholder art coverage",
    ] {
        assert!(is_read_only_request(&s(t)), "{t}");
    }
    for t in [
        "Build the move-list panel",
        "Deliver the board and piece sprites the design names",
        "Fix the compile error in HintService",
    ] {
        assert!(!is_read_only_request(&s(t)), "{t}");
    }
}

#[test]
fn a_documentation_deliverable_is_work_not_exploration() {
    let verdict = shape(&[
        "Document the save API in docs/save.md",
        "Document the event bus contract",
    ]);
    assert!(!verdict.exploration_only);
    assert_eq!(verdict.work_nodes, 2);
}

#[test]
fn recognises_a_bare_measuring_call_with_only_reporting_around_it() {
    let only = |t: &str| is_measurement_only_node(&s(t));
    assert!(only(
        "Call unity_delivery_measure once. Record the current placeholderSprites count and the list of placeholder paths (first 24, bound ones first)."
    ));
    assert!(only("Run unity_verify_change and report the verdict"));
    assert!(!only("Run unity_verify_change and commit the batch"));
    assert!(!only(
        "Using the list from s1, take these 24 placeholder paths. Call unity_generate_sprite exactly TWICE"
    ));
    assert!(!only("Run the suite"));
    assert!(!only("Call unity_generate_sprite with batch of 12"));
    assert!(only(
        "Output the final measured placeholderSprites number verbatim as the task completion count. This is the definitive measurement confirming placeholderSprites is below 475."
    ));
    assert!(!only(
        "Report the count, then regenerate the remaining placeholders"
    ));
}

#[test]
fn folds_the_opening_measurement_into_every_dependent_and_a_trailing_one_into_its_predecessor() {
    let nodes = [
        node(
            "s1",
            "Call unity_delivery_measure once. Record the count and list the paths.",
            &[],
        ),
        node(
            "s2",
            "Regenerate the first 24 placeholders in place, re-measure, verify and commit.",
            &["s1"],
        ),
        node(
            "s3",
            "Regenerate the next 24 placeholders in place, re-measure, verify and commit.",
            &["s2"],
        ),
        node(
            "s4",
            "Run unity_delivery_measure and report the final count.",
            &["s3"],
        ),
    ];
    let result = fold_measurement_nodes(&nodes);
    assert_eq!(result.folded, list(&["s1", "s4"]));
    assert_eq!(ids(&result.nodes), list(&["s2", "s3"]));
    let out = result.nodes;
    assert!(out[0].depends_on.is_empty());
    assert_eq!(
        out[0].task,
        s(
            "Call unity_delivery_measure once. Record the count and list the paths. Then, in this same step: Regenerate the first 24 placeholders in place, re-measure, verify and commit."
        )
    );
    assert_eq!(out[1].depends_on, list(&["s2"]));
    assert!(out[1].task.to_string().contains(
        "Finally, in this same step: Run unity_delivery_measure and report the final count."
    ));
}

#[test]
fn leaves_a_plan_without_measurement_nodes_untouched_and_keeps_an_isolated_measurement() {
    let plain = [
        node("a", "Build the scene", &[]),
        node("b", "Bind the sprites", &["a"]),
    ];
    let result = fold_measurement_nodes(&plain);
    assert_eq!(result.nodes, plain);
    assert!(result.folded.is_empty());
    let lone = [node("m", "Run unity_delivery_measure and report", &[])];
    assert_eq!(fold_measurement_nodes(&lone).nodes, lone);
}

#[test]
fn keeps_the_verification_when_the_node_it_folds_into_is_itself_folded() {
    let result = fold_measurement_nodes(&[
        node("x", "Implement the player controller", &[]),
        node("a", "Run unity_verify_change and record the result", &["x"]),
        node("b", "Report the results", &["a"]),
    ]);
    assert!(tasks(&result.nodes).contains("unity_verify_change"));
    assert!(tasks(&result.nodes).contains("Report the results"));
    assert!(ids(&result.nodes).contains(&s("x")));
    assert!(!result.folded.is_empty());
}

#[test]
fn a_folded_verifier_keeps_every_barrier_it_waited_on() {
    let result = fold_measurement_nodes(&[
        node("a", "Build the drill board", &[]),
        node("b", "Build the move-list panel", &[]),
        node("v", "Report the measured results", &["a", "b"]),
    ]);
    let merged = result
        .nodes
        .iter()
        .find(|n| n.task.to_string().contains("Report the measured results"))
        .unwrap();
    let other = if merged.id == s("a") { "b" } else { "a" };
    assert!(merged.depends_on.contains(&s(other)));
}

#[test]
fn never_closes_a_loop_the_host_is_the_last_step_in_dependency_order() {
    let result = fold_measurement_nodes(&[
        node("a", "Implement the player API", &[]),
        node("b", "Wire the scene against it", &["a"]),
        node(
            "v",
            "Run unity_verify_change and record the result",
            &["b", "a"],
        ),
    ]);
    for n in &result.nodes {
        for dep in &n.depends_on {
            let back = result.nodes.iter().find(|m| m.id == *dep);
            assert!(!back.is_some_and(|m| m.depends_on.contains(&n.id)));
        }
    }
    assert!(tasks(&result.nodes).contains("unity_verify_change"));
}
