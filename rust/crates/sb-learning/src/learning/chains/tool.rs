//! `learning/chains/composite-tool.ts`: the composite tool, and what it and the chain manager
//! ask of `ToolRegistry`.

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::{ChainToolShape, ITool};
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::core::tool_registry_types::ToolMetadata;
use sb_contracts::learning::chains::chain_types::{
    ChainMetadata, ChainMetadataV2, ChainResilienceConfig, CompositeMetadata,
    DEFAULT_RESILIENCE_CONFIG,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::Emit;

use super::executor;

pub trait ToolRegistry {
    fn has(&self, name: &JsString) -> bool;
    fn get(&self, name: &JsString) -> Option<Rc<dyn ITool>>;
    fn get_metadata(&self, name: &JsString) -> Option<ToolMetadata>;
    fn register_or_update(
        &self,
        tool: Rc<dyn ITool>,
        metadata: CompositeMetadata,
    ) -> Result<(), AppError>;
    fn unregister(&self, name: &JsString) -> bool;
    /// `execute(name, input, context)`, an async method: the caller starts it and awaits it.
    fn execute(
        &self,
        name: &JsString,
        input: Object,
        context: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>>;
}

/// `ChainMetadata | ChainMetadataV2`.
#[derive(Clone, Debug, PartialEq)]
pub enum AnyChainMetadata {
    V1(Rc<ChainMetadata>),
    V2(Rc<ChainMetadataV2>),
}

impl AnyChainMetadata {
    pub fn tool_sequence(&self) -> &[JsString] {
        match self {
            Self::V1(m) => &m.tool_sequence,
            Self::V2(m) => &m.tool_sequence,
        }
    }
}

pub struct CompositeToolMetadata {
    pub name: JsString,
    pub description: JsString,
    pub input_schema: Object,
    pub chain_metadata: AnyChainMetadata,
    pub resilience_config: Option<ChainResilienceConfig>,
}

pub(super) struct Chain {
    pub name: JsString,
    pub description: JsString,
    pub input_schema: Object,
    pub metadata: AnyChainMetadata,
    pub resilience: ChainResilienceConfig,
    pub tool_registry: Rc<dyn ToolRegistry>,
    pub event_bus: Rc<dyn Emit<LearningEvent>>,
}

#[derive(Clone)]
pub struct CompositeTool(pub(super) Rc<Chain>);

impl CompositeTool {
    pub fn new(
        metadata: CompositeToolMetadata,
        tool_registry: Rc<dyn ToolRegistry>,
        event_bus: Rc<dyn Emit<LearningEvent>>,
    ) -> Self {
        Self(Rc::new(Chain {
            name: metadata.name,
            description: metadata.description,
            input_schema: metadata.input_schema,
            metadata: metadata.chain_metadata,
            resilience: metadata
                .resilience_config
                .unwrap_or(DEFAULT_RESILIENCE_CONFIG),
            tool_registry,
            event_bus,
        }))
    }

    /// The ordered tool sequence of the chain.
    pub fn tool_sequence(&self) -> &[JsString] {
        self.0.metadata.tool_sequence()
    }

    pub fn contains_tool(&self, name: &JsString) -> bool {
        self.tool_sequence().contains(name)
    }
}

impl ChainToolShape for CompositeTool {
    fn tool_sequence(&self) -> Vec<JsString> {
        CompositeTool::tool_sequence(self).to_vec()
    }

    fn contains_tool(&self, name: &JsString) -> bool {
        CompositeTool::contains_tool(self, name)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl CompositeTool {
    /// `execute` over the value the model sent, which need not be an object.
    pub async fn execute_given(
        &self,
        input: Value,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        executor::execute(self.0.clone(), input, context).await
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for CompositeTool {
    fn name(&self) -> String {
        self.0.name.to_string_lossy()
    }

    fn description(&self) -> String {
        self.0.description.to_string_lossy()
    }

    fn input_schema(&self) -> Object {
        self.0.input_schema.clone()
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.execute_given(Value::Object(input), context).await
    }
}

impl ITool for CompositeTool {
    fn as_chain(&self) -> Option<&dyn ChainToolShape> {
        Some(self)
    }
}
