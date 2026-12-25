//! `learning/chains/chain-dag.ts`: the DAG check of a chain's steps and their execution waves.
//! The check is [`validate_dag`], shared with goal plans.

use std::collections::HashMap;

use sb_js::{DepthGuard, ErrorKind, JsError, JsString};

use crate::ContractError;
use crate::goals::goal_validator::{DagValidationResult, validate_dag};
use crate::learning::chains::chain_types::ChainStepNode;

/// The longest chain, listed deepest step first, that Node 26 computes before its stack ends.
const DEPTH_LIMIT: usize = 2343;

/// The most values Node 26 spreads into `Math.max` here; a few more or less with the stack
/// already in use.
const SPREAD_LIMIT: usize = 125_160;

/// What `Math.max(...values)` throws for more values than the stack holds.
fn check_spread(values: usize) -> Result<(), JsError> {
    if values > SPREAD_LIMIT {
        return Err(JsError {
            kind: ErrorKind::RangeError,
            message: "Maximum call stack size exceeded".to_owned(),
        });
    }
    Ok(())
}

/// `ChainDAGValidationResult`.
pub type ChainDagValidationResult = DagValidationResult;

/// `validateChainDAG`.
pub fn validate_chain_dag(steps: &[ChainStepNode]) -> ChainDagValidationResult {
    validate_dag(steps, None)
}

/// The steps grouped by depth: every step of a wave has its dependencies in earlier waves.
pub fn compute_chain_waves(
    steps: &[ChainStepNode],
) -> Result<Vec<Vec<ChainStepNode>>, ContractError> {
    let validation = validate_chain_dag(steps);
    if !validation.valid {
        let joined = |ids: &Option<Vec<JsString>>| {
            let mut out = JsString::new();
            for (i, id) in ids.iter().flatten().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push(id);
            }
            out
        };
        // An empty list of cycle nodes is still a list: ids that are shared end up here.
        let (what, ids) = match &validation.cycle_nodes {
            Some(_) => ("cycle detected in", joined(&validation.cycle_nodes)),
            None => ("dangling refs", joined(&validation.dangling_refs)),
        };
        let mut reason = JsString::from(format!("{what} [").as_str());
        reason.push(&ids);
        reason.push_str("]");
        return Err(ContractError::InvalidChainDag(reason));
    }

    let by_id: HashMap<&JsString, &ChainStepNode> = steps.iter().map(|s| (&s.step_id, s)).collect();
    let mut depth = HashMap::new();
    let mut stack = DepthGuard::new(DEPTH_LIMIT);
    for step in steps {
        depth_of(&step.step_id, &by_id, &mut depth, &mut stack)?;
    }
    check_spread(depth.len())?;

    let mut waves: Vec<Vec<ChainStepNode>> = Vec::new();
    if let Some(&max) = depth.values().max() {
        waves.resize_with(max + 1, Vec::new);
    }
    for step in steps {
        if let Some(wave) = depth.get(&step.step_id).and_then(|&d| waves.get_mut(d)) {
            wave.push(step.clone());
        }
    }
    Ok(waves)
}

/// Zero without dependencies, else one more than the deepest of them.
fn depth_of<'a>(
    id: &'a JsString,
    by_id: &HashMap<&'a JsString, &'a ChainStepNode>,
    depth: &mut HashMap<&'a JsString, usize>,
    stack: &mut DepthGuard,
) -> Result<usize, ContractError> {
    if let Some(&d) = depth.get(id) {
        return Ok(d);
    }
    stack.enter(|stack| {
        let mut d = 0;
        let deps = by_id.get(id).map_or(&[][..], |s| s.depends_on.as_slice());
        for dep in deps {
            d = d.max(depth_of(dep, by_id, depth, stack)? + 1);
        }
        check_spread(deps.len())?;
        depth.insert(id, d);
        Ok(d)
    })?
}
