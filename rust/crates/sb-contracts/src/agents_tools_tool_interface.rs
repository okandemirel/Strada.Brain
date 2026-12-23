//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum IToolInputSchema {
    Record(Box<sb_js::json::Object>),
    Object(Box<crate::agents_tools_tool_core_interface::ToolInputSchema>),
}

#[async_trait::async_trait(?Send)]
pub trait ITool {
    fn is_plugin(&self) -> Option<bool>;
    fn metadata(&self) -> Option<crate::agents_tools_tool_core_interface::ToolMetadata>;
    fn get_metadata(
        &self,
    ) -> Result<Option<crate::agents_tools_tool_core_interface::ToolMetadata>, crate::AppError>;
    fn name(&self) -> String;
    fn description(&self) -> String;
    fn input_schema(&self) -> crate::agents_tools_tool_interface::IToolInputSchema;
    async fn execute(
        &self,
        input: sb_js::json::Object,
        context: crate::agents_tools_tool_core_interface::ToolContext,
    ) -> Result<crate::agents_tools_tool_core_interface::ToolExecutionResult, crate::AppError>;
}
