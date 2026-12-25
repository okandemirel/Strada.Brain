//! `learning/chains/composite-tool.ts`: what a chain would dispatch for an input.

use sb_contracts::learning::chains::chain_types::{ChainMetadataV2, ChainStepNode};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_verify::agents::autonomy::batch_write_gate::{ChainDispatchTool, PlannedOperation};

use super::mapping::{Resolved, StepInput, map_step_input};
use super::tool::{AnyChainMetadata, Chain, CompositeTool};

/// A V2 step's index, which the backward-compatible `parameterMappings` key on.
pub(super) fn dag_step_index(metadata: &ChainMetadataV2, step: &ChainStepNode) -> f64 {
    metadata
        .steps
        .iter()
        .position(|s| s.step_id == step.step_id)
        .map_or(-1.0, |i| i as f64)
}

/// Whether a failed step triggers its predecessors' compensating actions.
pub(super) fn rolls_back(chain: &Chain, metadata: &ChainMetadataV2) -> bool {
    metadata.is_fully_reversible && chain.resilience.rollback_enabled
}

fn planned(tool: &JsString, mapped: StepInput) -> PlannedOperation {
    let mut known = Object::new();
    let mut unresolved = Vec::new();
    for (key, value) in mapped.input.iter() {
        if mapped.unresolved.contains(key) {
            unresolved.push(key.to_string_lossy());
        } else {
            known.insert(key.clone(), value.clone());
        }
    }
    PlannedOperation {
        tool: tool.to_string_lossy(),
        input: known,
        unresolved,
    }
}

impl ChainDispatchTool for CompositeTool {
    /// Every step runs through `ToolRegistry.execute`, past the gates on the orchestrator's
    /// dispatch path, so the orchestrator reviews this plan before it runs the chain. Built
    /// with the mapping the run uses.
    fn planned_operations(&self, input: &Object) -> Vec<PlannedOperation> {
        let from_earlier = |_: Option<&JsString>| Some(Resolved::FromEarlierOutput);
        let metadata = match &self.0.metadata {
            AnyChainMetadata::V1(metadata) => {
                return metadata
                    .tool_sequence
                    .iter()
                    .enumerate()
                    .map(|(i, tool)| {
                        let mappings = &metadata.parameter_mappings;
                        planned(
                            tool,
                            map_step_input(mappings, i as f64, input, from_earlier),
                        )
                    })
                    .collect();
            }
            AnyChainMetadata::V2(metadata) => metadata,
        };
        let mut operations: Vec<PlannedOperation> = metadata
            .steps
            .iter()
            .map(|step| {
                let index = dag_step_index(metadata, step);
                let mappings = &metadata.parameter_mappings;
                planned(
                    &step.tool_name,
                    map_step_input(mappings, index, input, from_earlier),
                )
            })
            .collect();
        // A compensation is a dispatch too whenever a failure can trigger one, and every
        // input it takes is an earlier step's output.
        if rolls_back(&self.0, metadata) {
            let compensations = metadata
                .steps
                .iter()
                .filter_map(|s| s.compensating_action.as_ref());
            operations.extend(compensations.map(|action| {
                PlannedOperation {
                    tool: action.tool_name.to_string_lossy(),
                    input: Object::from_iter(std::iter::empty::<(JsString, Value)>()),
                    unresolved: action
                        .input_mappings
                        .iter()
                        .map(|(k, _)| k.to_string_lossy())
                        .collect(),
                }
            }));
        }
        operations
    }
}
