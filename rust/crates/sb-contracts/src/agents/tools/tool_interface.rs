//! `agents/tools/tool.interface.ts`.

use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::tool_core_interface::{
    IToolBase, ToolCategory, ToolContext, ToolExecutionResult, ToolMetadata, ToolRiskLevel,
};
use crate::{AppError, LocalFuture};

/// What a composite tool has beyond a tool: `toolSequence` and `containsTool`. The chain manager
/// tells a composite from another tool by these two.
pub trait ChainToolShape {
    fn tool_sequence(&self) -> Vec<JsString>;
    fn contains_tool(&self, name: &JsString) -> bool;
    /// The tool itself, for a caller that needs more of it than these two.
    fn as_any(&self) -> &dyn std::any::Any;
}

/// A tool, with optional metadata.
pub trait ITool: IToolBase {
    /// `Some` when the tool has `toolSequence` and `containsTool`.
    fn as_chain(&self) -> Option<&dyn ChainToolShape> {
        None
    }

    /// Whether this tool is loaded from a plugin.
    fn is_plugin(&self) -> Option<bool> {
        None
    }

    /// The `metadata` property.
    fn metadata(&self) -> Option<ToolMetadata> {
        None
    }

    /// Whether the declared metadata has no boolean `isReadOnly`: a tool the Node helper runs
    /// may declare metadata without one, which [`ToolMetadata::is_read_only`] cannot say.
    fn read_only_undeclared(&self) -> bool {
        false
    }

    /// What copying this tool under its registered name throws: a module may export something
    /// that is no tool.
    fn load_error(&self) -> Option<AppError> {
        None
    }

    /// `execute(input, context)` for an input that is no object: `null`, a list or a scalar.
    /// `Some` when the tool answers it from the value itself; [`IToolBase::execute`] cannot be
    /// handed one.
    fn execute_raw(
        &self,
        _input: &Value,
        _context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        None
    }

    /// `getMetadata?()`; `Ok(None)` when the tool has none.
    fn get_metadata(&self) -> Result<Option<ToolMetadata>, AppError> {
        Ok(None)
    }
}

/// The `TypeError` of reading `field` of an input that is `null` or missing; `None` for any other
/// input, which can be read.
pub fn no_input_error(input: &Value, field: &str) -> Option<AppError> {
    let kind = match input {
        Value::Null => "null",
        Value::Undefined => "undefined",
        _ => return None,
    };
    let mut error = AppError::new(format!(
        "Cannot read properties of {kind} (reading '{field}')"
    ));
    error.name = "TypeError".to_owned();
    Some(error)
}

/// The metadata of a tool, from the property or the method.
pub fn get_tool_metadata(tool: &dyn ITool) -> Result<Option<ToolMetadata>, AppError> {
    match tool.metadata() {
        Some(metadata) => Ok(Some(metadata)),
        None => tool.get_metadata(),
    }
}

/// The copy a loader registers for a tool Strada did not write.
struct NamespacedTool {
    inner: Rc<dyn ITool>,
    name: String,
    description: String,
    input_schema: Object,
    metadata: Option<ToolMetadata>,
}

#[async_trait::async_trait(?Send)]
impl IToolBase for NamespacedTool {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        self.description.clone()
    }

    fn input_schema(&self) -> Object {
        self.input_schema.clone()
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.inner.execute(input, context).await
    }
}

impl ITool for NamespacedTool {
    fn is_plugin(&self) -> Option<bool> {
        Some(true)
    }

    fn metadata(&self) -> Option<ToolMetadata> {
        self.metadata.clone()
    }

    fn read_only_undeclared(&self) -> bool {
        self.inner.read_only_undeclared()
    }

    fn execute_raw(
        &self,
        input: &Value,
        context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        self.inner.execute_raw(input, context)
    }
}

/// Registers `tool` under `name`, its declared metadata read from the original and pinned on the
/// copy. A declaration that throws is recorded as a writer that asks first.
pub fn namespace_runtime_tool(tool: Rc<dyn ITool>, name: &str) -> Rc<dyn ITool> {
    let metadata = get_tool_metadata(tool.as_ref()).unwrap_or_else(|_| {
        Some(ToolMetadata {
            name: name.to_owned(),
            description: tool.description(),
            category: ToolCategory::Custom,
            risk_level: ToolRiskLevel::Dangerous,
            is_read_only: false,
            requires_confirmation: true,
            examples: None,
            version: None,
            author: None,
            dependencies: None,
            tags: None,
        })
    });
    Rc::new(NamespacedTool {
        name: name.to_owned(),
        description: tool.description(),
        input_schema: tool.input_schema(),
        metadata,
        inner: tool,
    })
}
