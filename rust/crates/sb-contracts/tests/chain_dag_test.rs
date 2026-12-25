//! `learning/chains/chain-dag.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_contracts::learning::chains::chain_dag::*;
use sb_contracts::learning::chains::chain_types::ChainStepNode;
use sb_js::JsString;

fn s(text: &str) -> JsString {
    JsString::from(text)
}

fn step(id: &str, depends_on: &[&str]) -> ChainStepNode {
    ChainStepNode {
        step_id: s(id),
        tool_name: s(&format!("tool_{}", id.to_ascii_lowercase())),
        depends_on: depends_on.iter().map(|d| s(d)).collect(),
        reversible: false,
        compensating_action: None,
    }
}

fn linear() -> Vec<ChainStepNode> {
    vec![step("A", &[]), step("B", &["A"]), step("C", &["B"])]
}

fn diamond() -> Vec<ChainStepNode> {
    vec![
        step("A", &[]),
        step("B", &["A"]),
        step("C", &["A"]),
        step("D", &["B", "C"]),
    ]
}

fn mixed() -> Vec<ChainStepNode> {
    let mut steps = diamond();
    steps.push(step("E", &["D"]));
    steps
}

fn parallel() -> Vec<ChainStepNode> {
    vec![step("A", &[]), step("B", &[]), step("C", &[])]
}

fn before(order: &[JsString], a: &str, b: &str) -> bool {
    let at = |id: &str| order.iter().position(|o| *o == s(id)).unwrap();
    at(a) < at(b)
}

fn waves(steps: &[ChainStepNode]) -> Vec<Vec<String>> {
    let waves = compute_chain_waves(steps).unwrap();
    waves
        .iter()
        .map(|w| {
            let mut ids: Vec<String> = w.iter().map(|s| s.step_id.to_string()).collect();
            ids.sort();
            ids
        })
        .collect()
}

#[test]
fn should_validate_a_linear_chain() {
    let result = validate_chain_dag(&linear());
    assert!(result.valid);
    assert_eq!(result.topological_order, Some(vec![s("A"), s("B"), s("C")]));
}

#[test]
fn should_validate_a_diamond_dag() {
    let result = validate_chain_dag(&diamond());
    assert!(result.valid);
    let order = result.topological_order.unwrap();
    for (a, b) in [("A", "B"), ("A", "C"), ("B", "D"), ("C", "D")] {
        assert!(before(&order, a, b));
    }
}

#[test]
fn should_validate_fully_parallel_steps() {
    let result = validate_chain_dag(&parallel());
    assert!(result.valid);
    assert_eq!(result.topological_order.unwrap().len(), 3);
}

#[test]
fn should_detect_cycle() {
    let result = validate_chain_dag(&[step("A", &["C"]), step("B", &["A"]), step("C", &["B"])]);
    assert!(!result.valid);
    let cycle = result.cycle_nodes.unwrap();
    for id in ["A", "B", "C"] {
        assert!(cycle.contains(&s(id)));
    }
}

#[test]
fn should_detect_dangling_ref() {
    let result = validate_chain_dag(&[step("A", &[]), step("B", &["X"])]);
    assert!(!result.valid);
    assert!(result.dangling_refs.unwrap().contains(&s("X")));
}

#[test]
fn should_validate_2_step_linear_chain() {
    let result = validate_chain_dag(&[step("A", &[]), step("B", &["A"])]);
    assert!(result.valid);
    assert_eq!(result.topological_order, Some(vec![s("A"), s("B")]));
}

#[test]
fn should_handle_complex_dag_with_mixed_sequential_and_parallel() {
    let result = validate_chain_dag(&mixed());
    assert!(result.valid);
    let order = result.topological_order.unwrap();
    for (a, b) in [("A", "B"), ("A", "C"), ("B", "D"), ("C", "D"), ("D", "E")] {
        assert!(before(&order, a, b));
    }
}

#[test]
fn should_detect_self_cycle() {
    let result = validate_chain_dag(&[step("A", &["A"]), step("B", &[])]);
    assert!(!result.valid);
    assert!(result.cycle_nodes.unwrap().contains(&s("A")));
}

#[test]
fn should_produce_3_waves_for_linear_chain() {
    assert_eq!(waves(&linear()), [vec!["A"], vec!["B"], vec!["C"]]);
}

#[test]
fn should_produce_3_waves_for_diamond_dag() {
    assert_eq!(waves(&diamond()), [vec!["A"], vec!["B", "C"], vec!["D"]]);
}

#[test]
fn should_produce_1_wave_for_fully_parallel_steps() {
    let waves = waves(&parallel());
    assert_eq!(waves.len(), 1);
    assert_eq!(waves[0].len(), 3);
}

#[test]
fn should_produce_2_waves_for_2_step_linear_chain() {
    let steps = [step("A", &[]), step("B", &["A"])];
    assert_eq!(waves(&steps), [vec!["A"], vec!["B"]]);
}

#[test]
fn should_throw_on_invalid_dag() {
    let steps = [step("A", &["B"]), step("B", &["A"])];
    assert!(compute_chain_waves(&steps).is_err());
}

#[test]
fn should_handle_complex_mixed_dag_with_4_waves() {
    assert_eq!(
        waves(&mixed()),
        [vec!["A"], vec!["B", "C"], vec!["D"], vec!["E"]]
    );
}
