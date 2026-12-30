//! `agents/tools/tool-core.interface.ts`.

use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::{Object, Value};

use crate::channels::channel_interface::Channel;
use crate::str_union::str_union;
use crate::traits::{ParentRun, VaultDirectory};
use crate::{AppError, LocalFuture};

str_union!(SkillStatus {
    Active = "active",
    Disabled = "disabled",
    Gated = "gated",
    Error = "error",
    Incomplete = "incomplete",
    Untrusted = "untrusted",
});

/// What the skill loader holds for a name after a hot-load attempt.
#[derive(Clone)]
pub struct SkillHotLoadVerdict {
    pub status: SkillStatus,
    /// Directory the loaded entry came from.
    pub path: String,
    pub gate_reason: Option<String>,
    /// The tools this load registered.
    pub tools: Option<Vec<Rc<dyn IToolBase>>>,
}

/// The minimal tool shape.
#[async_trait::async_trait(?Send)]
pub trait IToolBase {
    fn name(&self) -> String;
    fn description(&self) -> String;
    /// JSON Schema for the input ([`ToolInputSchema`] is its typed subset).
    fn input_schema(&self) -> Object;
    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError>;
}

/// Context provided to every tool execution.
#[derive(Clone, Default)]
pub struct ToolContext {
    /// Absolute path to the Unity project root (a lease directory under a lease).
    pub project_path: String,
    /// The user's real project root.
    pub source_project_path: Option<String>,
    /// Absolute paths the user typed in their own message.
    pub user_authorized_paths: Option<Vec<String>>,
    pub working_directory: String,
    pub read_only: bool,
    pub user_id: Option<String>,
    /// The person whose memory this call may recall; unset, `user_id` stands in.
    pub recall_user_id: Option<String>,
    pub chat_id: Option<String>,
    pub session_id: Option<String>,
    /// Channel adapter for interactive tools.
    pub channel: Option<Rc<dyn Channel>>,
    /// Aborts when the calling run is cancelled.
    pub signal: Option<sb_rt::AbortSignal>,
    /// The calling run's budget and clock, lent to sub-agents.
    pub parent_run: Option<Rc<dyn ParentRun>>,
    pub register_dynamic_tool: Option<Rc<dyn Fn(Rc<dyn IToolBase>)>>,
    pub unregister_dynamic_tool: Option<Rc<dyn Fn(&str) -> bool>>,
    pub lookup_tool: Option<Rc<dyn Fn(&str) -> Option<Rc<dyn IToolBase>>>>,
    /// Hot-reloads a skill created on disk and returns the loader's verdict.
    pub on_skill_created: Option<
        Rc<dyn Fn(String) -> LocalFuture<'static, Result<Option<SkillHotLoadVerdict>, AppError>>>,
    >,
    pub vault_registry: Option<Rc<dyn VaultDirectory>>,
    /// The profiles the personality tools work on (`soulLoader`, `personality-context.ts`).
    pub soul_loader: Option<Rc<dyn SoulLoaderLike>>,
    /// Where a chat's active persona is kept (`userProfileStore`).
    pub user_profile_store: Option<Rc<dyn UserProfileStoreLike>>,
}

/// A `soulLoader` that has `getProfiles`.
pub trait SoulLoaderLike {
    fn get_profiles(&self) -> Result<Vec<String>, AppError>;

    /// The same loader where it has `saveProfile` and `getProfileContent` too; `None` where it
    /// has only `getProfiles`.
    fn persistence(self: Rc<Self>) -> Option<Rc<dyn SoulLoaderWithPersistence>> {
        None
    }
}

/// What a `soulLoader` that can also keep a profile does.
#[async_trait::async_trait(?Send)]
pub trait SoulLoaderWithPersistence {
    async fn save_profile(&self, name: &str, content: JsString) -> Result<bool, AppError>;
    /// `None` is `null`.
    async fn get_profile_content(&self, name: &str) -> Result<Option<JsString>, AppError>;
}

/// A `userProfileStore` that has `setActivePersona`.
pub trait UserProfileStoreLike {
    fn set_active_persona(&self, chat_id: &str, persona: &str) -> Result<(), AppError>;
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolExecutionResult {
    /// The output to return to the model.
    pub content: JsString,
    pub is_error: Option<bool>,
    pub metadata: Option<ToolResultMetadata>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolResultMetadata {
    pub execution_time_ms: Option<f64>,
    pub items_affected: Option<f64>,
    pub files_affected: Option<Vec<String>>,
    /// The index signature: every other key, in its order.
    pub extra: Object,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolSchemaProperty {
    pub r#type: String,
    pub description: Option<String>,
    pub r#enum: Option<Vec<Value>>,
    pub default: Option<Value>,
    pub items: Option<Box<ToolSchemaProperty>>,
    pub properties: Option<Vec<(String, ToolSchemaProperty)>>,
    pub required: Option<Vec<String>>,
}

str_union!(ToolSchemaType { Object = "object" });

#[derive(Clone, Debug, PartialEq)]
pub struct ToolInputSchema {
    pub r#type: ToolSchemaType,
    pub properties: Vec<(String, ToolSchemaProperty)>,
    pub required: Option<Vec<String>>,
}

str_union!(ToolCategory {
    File = "file",
    Code = "code",
    Search = "search",
    Strada = "strada",
    Shell = "shell",
    Git = "git",
    Dotnet = "dotnet",
    Memory = "memory",
    Browser = "browser",
    Composite = "composite",
    Introspection = "introspection",
    Custom = "custom",
    Delegation = "delegation",
});
str_union!(ToolRiskLevel {
    Safe = "safe",
    Caution = "caution",
    Dangerous = "dangerous",
    Medium = "medium",
});

/// Tool metadata for registration and UI.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolMetadata {
    pub name: String,
    pub description: String,
    pub category: ToolCategory,
    pub risk_level: ToolRiskLevel,
    /// Whether the tool modifies state.
    pub is_read_only: bool,
    pub requires_confirmation: bool,
    pub examples: Option<Vec<ToolExample>>,
    pub version: Option<String>,
    pub author: Option<String>,
    pub dependencies: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolExample {
    pub description: String,
    pub input: Object,
    pub output: Option<String>,
}
