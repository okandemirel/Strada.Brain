//! `Math.max(...values)` of `computeChainWaves` runs out of stack on very wide chains. Node 26
//! gave these results; the counts keep away from its exact limit, which moves with the caller.

use sb_contracts::ContractError;
use sb_contracts::learning::chains::chain_dag::compute_chain_waves;
use sb_contracts::learning::chains::chain_types::ChainStepNode;
use sb_js::{ErrorKind, JsString};

fn step(id: &str, depends_on: Vec<JsString>) -> ChainStepNode {
    ChainStepNode {
        step_id: id.into(),
        tool_name: "t".into(),
        depends_on,
        reversible: false,
        compensating_action: None,
    }
}

fn assert_overflow(steps: &[ChainStepNode]) {
    match compute_chain_waves(steps) {
        Err(ContractError::Js(e)) => {
            assert_eq!(e.kind, ErrorKind::RangeError);
            assert_eq!(e.message, "Maximum call stack size exceeded");
        }
        other => panic!("{:?}", other.map(|waves| waves.len())),
    }
}

#[test]
fn too_many_steps_run_out_of_stack() {
    let flat = |n: usize| -> Vec<_> { (0..n).map(|i| step(&format!("s{i}"), vec![])).collect() };
    assert_eq!(compute_chain_waves(&flat(100_000)).unwrap().len(), 1);
    assert_overflow(&flat(130_000));
}

#[test]
fn too_many_dependencies_of_a_step_run_out_of_stack() {
    let fan = |n: usize| [step("a", vec![]), step("b", vec!["a".into(); n])];
    assert_eq!(compute_chain_waves(&fan(100_000)).unwrap().len(), 2);
    assert_overflow(&fan(130_000));
}
