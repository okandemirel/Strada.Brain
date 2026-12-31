//! The part of a tool registry the boot wiring asks (`getAvailableToolNames`, `execute`, `get`).

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Object;
use sb_toolset::core::tool_registry::ToolRegistry;

pub trait StageTools {
    /// `getAvailableToolNames()`.
    fn available_tool_names(&self) -> Vec<String>;
    /// `execute(name, input, context)`.
    fn run(
        &self,
        name: &str,
        input: Object,
        context: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>>;
    /// `get?.(name)?.inputSchema`: the registered tool's schema.
    fn input_schema_of(&self, name: &str) -> Option<Object>;

    /// `getAvailableToolNames().includes(name)`.
    fn offers(&self, name: &str) -> bool {
        self.available_tool_names().iter().any(|n| n == name)
    }
}

impl StageTools for Rc<ToolRegistry> {
    fn available_tool_names(&self) -> Vec<String> {
        ToolRegistry::get_available_tool_names(self)
    }

    fn run(
        &self,
        name: &str,
        input: Object,
        context: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        let registry = Rc::clone(self);
        let name = name.to_owned();
        Box::pin(async move { registry.execute(&name, input, context).await })
    }

    fn input_schema_of(&self, name: &str) -> Option<Object> {
        self.get(name).map(|tool| tool.input_schema())
    }
}

/// `{ projectPath: root, workingDirectory: root, readOnly }`.
pub(crate) fn project_context(root: &str, read_only: bool) -> ToolContext {
    ToolContext {
        project_path: root.to_owned(),
        working_directory: root.to_owned(),
        read_only,
        ..ToolContext::default()
    }
}
