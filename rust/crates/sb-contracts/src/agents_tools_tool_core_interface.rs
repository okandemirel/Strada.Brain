//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct ToolContext {
    pub project_path: String,
    pub source_project_path: Option<String>,
    pub user_authorized_paths: Option<Vec<String>>,
    pub working_directory: String,
    pub read_only: bool,
    pub user_id: Option<String>,
    pub recall_user_id: Option<String>,
    pub chat_id: Option<String>,
    pub session_id: Option<String>,
    pub channel: Option<sb_js::json::Value>,
    pub signal: Option<sb_rt::AbortSignal>,
    pub parent_run: Option<std::rc::Rc<dyn crate::traits::ParentRun>>,
    pub register_dynamic_tool: Option<
        std::rc::Rc<dyn Fn(std::rc::Rc<dyn crate::agents_tools_tool_core_interface::IToolBase>)>,
    >,
    pub unregister_dynamic_tool: Option<std::rc::Rc<dyn Fn(String) -> bool>>,
    pub lookup_tool: Option<
        std::rc::Rc<
            dyn Fn(
                String,
            )
                -> Option<std::rc::Rc<dyn crate::agents_tools_tool_core_interface::IToolBase>>,
        >,
    >,
    pub on_skill_created: Option<
        std::rc::Rc<
            dyn Fn(String) -> Option<crate::agents_tools_tool_core_interface::SkillHotLoadVerdict>,
        >,
    >,
    pub vault_registry: Option<std::rc::Rc<dyn crate::traits::VaultDirectory>>,
}

#[derive(Clone)]
pub struct ToolExecutionResult {
    pub content: String,
    pub is_error: Option<bool>,
    pub metadata: Option<crate::agents_tools_tool_core_interface::ToolResultMetadata>,
}

#[derive(Clone)]
pub struct ToolMetadata {
    pub name: String,
    pub description: String,
    pub category: crate::agents_tools_tool_core_interface::ToolCategory,
    pub risk_level: crate::agents_tools_tool_core_interface::ToolRiskLevel,
    pub is_read_only: bool,
    pub requires_confirmation: bool,
    pub examples: Option<Vec<crate::agents_tools_tool_core_interface::ToolExample>>,
    pub version: Option<String>,
    pub author: Option<String>,
    pub dependencies: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
}

#[derive(Clone)]
pub struct ToolInputSchema {
    pub r#type: String,
    pub properties: Vec<(
        String,
        crate::agents_tools_tool_core_interface::ToolSchemaProperty,
    )>,
    pub required: Option<Vec<String>>,
}

#[derive(Clone)]
pub enum IToolBaseInputSchema {
    Record(Box<sb_js::json::Object>),
    Object(Box<crate::agents_tools_tool_core_interface::ToolInputSchema>),
}

#[async_trait::async_trait(?Send)]
pub trait IToolBase {
    fn name(&self) -> String;
    fn description(&self) -> String;
    fn input_schema(&self) -> crate::agents_tools_tool_core_interface::IToolBaseInputSchema;
    async fn execute(
        &self,
        input: sb_js::json::Object,
        context: crate::agents_tools_tool_core_interface::ToolContext,
    ) -> Result<crate::agents_tools_tool_core_interface::ToolExecutionResult, crate::AppError>;
}

#[derive(Clone)]
pub enum SkillHotLoadVerdictStatus {
    Error,
    Active,
    Disabled,
    Gated,
    Incomplete,
    Untrusted,
}

#[derive(Clone)]
pub struct SkillHotLoadVerdict {
    pub status: crate::agents_tools_tool_core_interface::SkillHotLoadVerdictStatus,
    pub path: String,
    pub gate_reason: Option<String>,
    pub tools: Option<Vec<std::rc::Rc<dyn crate::agents_tools_tool_core_interface::IToolBase>>>,
}

#[derive(Clone)]
pub struct ToolResultMetadata {
    pub execution_time_ms: Option<f64>,
    pub items_affected: Option<f64>,
    pub files_affected: Option<Vec<String>>,
}

#[derive(Clone)]
pub enum ToolCategory {
    File,
    Code,
    Search,
    Strada,
    Shell,
    Git,
    Dotnet,
    Memory,
    Browser,
    Composite,
    Introspection,
    Custom,
}

#[derive(Clone)]
pub enum ToolRiskLevel {
    Dangerous,
    Safe,
    Caution,
}

#[derive(Clone)]
pub struct ToolExample {
    pub description: String,
    pub input: sb_js::json::Object,
    pub output: Option<String>,
}

#[derive(Clone)]
pub struct ToolSchemaProperty {
    pub r#type: String,
    pub description: Option<String>,
    pub r#enum: Option<Vec<sb_js::json::Value>>,
    pub default: Option<sb_js::json::Value>,
    pub items: Option<Box<crate::agents_tools_tool_core_interface::ToolSchemaProperty>>,
    pub properties: Option<
        Vec<(
            String,
            crate::agents_tools_tool_core_interface::ToolSchemaProperty,
        )>,
    >,
    pub required: Option<Vec<String>>,
}
