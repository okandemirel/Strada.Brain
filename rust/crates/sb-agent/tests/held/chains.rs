//! The chains of a `gates` case, held as `ChainManager` registers one. No step of them runs.

use std::rc::Rc;

use sb_agent::agents::orchestrator::{Orchestrator, WorkerToolMetadata};
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::core::tool_registry_types::ToolMetadata;
use sb_contracts::learning::chains::chain_types::{
    ChainMetadata, ChainStepMapping, CompositeMetadata, ParameterSource,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::chains::tool::{
    AnyChainMetadata, CompositeTool, CompositeToolMetadata, ToolRegistry,
};
use sb_rt::Emit;

use crate::common::{list, text};

struct NoTools;

impl ToolRegistry for NoTools {
    fn has(&self, _: &JsString) -> bool {
        true
    }
    fn get(&self, _: &JsString) -> Option<Rc<dyn ITool>> {
        None
    }
    fn get_metadata(&self, _: &JsString) -> Option<ToolMetadata> {
        None
    }
    fn register_or_update(&self, _: Rc<dyn ITool>, _: CompositeMetadata) -> Result<(), AppError> {
        Ok(())
    }
    fn unregister(&self, _: &JsString) -> bool {
        false
    }
    fn execute(
        &self,
        name: &JsString,
        _: Object,
        _: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        panic!("a refused chain ran {}", name.to_string_lossy())
    }
}

struct Quiet;

impl Emit<LearningEvent> for Quiet {
    fn emit(&self, _: &LearningEvent) {}
}

fn mapping(pair: &Value) -> ChainStepMapping {
    let [step, parameter] = pair.as_array().unwrap() else {
        panic!("a mapping is a step and a parameter");
    };
    let parameter = parameter.as_str().unwrap();
    ChainStepMapping {
        step_index: step.as_number().unwrap(),
        parameter_name: parameter.clone(),
        source: ParameterSource::UserInput,
        source_key: Some(parameter.clone()),
        default_value: None,
    }
}

pub fn hold(orchestrator: &Rc<Orchestrator>, input: &Value) {
    for chain in list(input, "chains") {
        let name = text(chain, "name").unwrap();
        let steps = list(chain, "steps").iter();
        let composite = CompositeTool::new(
            CompositeToolMetadata {
                name: name.as_str().into(),
                description: name.as_str().into(),
                input_schema: Object::new(),
                chain_metadata: AnyChainMetadata::V1(Rc::new(ChainMetadata {
                    tool_sequence: steps.map(|s| s.as_str().unwrap().clone()).collect(),
                    parameter_mappings: list(chain, "mappings").iter().map(mapping).collect(),
                    success_rate: 1.0,
                    occurrences: 3.0,
                    source_trajectory_ids: None,
                    description: None,
                })),
                resilience_config: None,
            },
            Rc::new(NoTools),
            Rc::new(Quiet),
        );
        // `computeCompositeMetadata` of steps that say nothing of themselves.
        let metadata = WorkerToolMetadata {
            read_only: Some(false),
            control_plane_only: Some(false),
            requires_bridge: Some(false),
            ..WorkerToolMetadata::default()
        };
        orchestrator
            .add_tool(Rc::new(composite), Some(metadata))
            .unwrap();
    }
}
