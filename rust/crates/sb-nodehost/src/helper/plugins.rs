//! Plugin modules as the helper holds them.

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolCategory, ToolContext, ToolExecutionResult, ToolMetadata, ToolResultMetadata,
    ToolRiskLevel,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_rt::{Task, start};

use super::client::Helper;
use super::strada::{execute_in_helper, execute_members, handed};
use crate::agents::plugins::plugin_loader::{ExportedTool, PluginHost, PluginModule, rejected};
use crate::core::strada_mcp_tool_loader::{McpThrown, truthy};

type Reply<T> = Result<T, McpThrown>;

fn thrown_of(value: &Value) -> McpThrown {
    McpThrown::new(
        value
            .as_object()
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_else(JsString::new),
    )
}

struct Module {
    helper: Helper,
    handle: u64,
    tools: Option<Vec<ExportedTool>>,
}

struct RawTool {
    helper: Helper,
    handle: u64,
    index: usize,
    name: String,
    description: String,
    input_schema: Object,
    metadata: Result<Option<ToolMetadata>, AppError>,
    /// The declared metadata has no boolean `isReadOnly`.
    read_only_undeclared: bool,
}

pub(super) fn text(object: &Object, key: &str) -> Option<String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

fn texts(object: &Object, key: &str) -> Option<Vec<String>> {
    object.get(key).and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(|v| v.as_str().map(JsString::to_string_lossy))
            .collect()
    })
}

/// A declared `metadata` object, read as far as the registry's type holds it. What it leaves out
/// reads as the falsy value `undefined` is.
pub(super) fn metadata_of(value: &Object) -> ToolMetadata {
    let flag = |key: &str| value.get(key).is_some_and(truthy);
    ToolMetadata {
        name: text(value, "name").unwrap_or_default(),
        description: text(value, "description").unwrap_or_default(),
        category: text(value, "category")
            .and_then(|c| ToolCategory::parse(&c))
            .unwrap_or(ToolCategory::Custom),
        risk_level: text(value, "riskLevel")
            .and_then(|c| ToolRiskLevel::parse(&c))
            .unwrap_or(ToolRiskLevel::Safe),
        is_read_only: flag("isReadOnly"),
        requires_confirmation: flag("requiresConfirmation"),
        examples: None,
        version: text(value, "version"),
        author: text(value, "author"),
        dependencies: texts(value, "dependencies"),
        tags: texts(value, "tags"),
    }
}

/// What a plugin tool resolved to.
pub(super) fn result_of(value: Value) -> ToolExecutionResult {
    let mut value = value;
    let Value::Object(result) = &mut value else {
        return ToolExecutionResult::default();
    };
    let content = match result.remove("content") {
        Some(Value::String(ref content)) => content.clone(),
        None | Some(Value::Undefined) => JsString::new(),
        Some(other) => JsString::from(stringify(&other).unwrap_or_default().as_str()),
    };
    let metadata = match result.remove("metadata") {
        Some(Value::Object(ref members)) => {
            let mut members = members.clone();
            let number = |v: Option<Value>| v.and_then(|v| v.as_number());
            Some(ToolResultMetadata {
                execution_time_ms: number(members.remove("executionTimeMs")),
                items_affected: number(members.remove("itemsAffected")),
                files_affected: texts(&members, "filesAffected"),
                extra: {
                    members.remove("filesAffected");
                    members
                },
            })
        }
        _ => None,
    };
    ToolExecutionResult {
        content,
        is_error: result.get("isError").map(truthy),
        metadata,
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for RawTool {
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
        self.run(input.into(), context).await
    }
}

impl ITool for RawTool {
    fn get_metadata(&self) -> Result<Option<ToolMetadata>, AppError> {
        self.metadata.clone()
    }

    fn read_only_undeclared(&self) -> bool {
        self.read_only_undeclared
    }

    fn execute_raw(
        &self,
        input: &Value,
        context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        Some(Box::pin(self.run(input.clone(), context.clone())))
    }
}

impl RawTool {
    async fn run(
        &self,
        input: Value,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let members = execute_members(&context);
        let reply = execute_in_helper(
            &self.helper,
            "pluginExecute",
            self.handle,
            self.index,
            handed(input, members),
            &context,
        );
        reply.await.map(result_of).map_err(|e| rejected(&e))
    }
}

impl PluginModule for Module {
    fn tools(&self) -> Option<Vec<ExportedTool>> {
        self.tools.clone()
    }

    fn tool(&self, index: usize, name: &str) -> Reply<Rc<dyn ITool>> {
        let mut args = Object::new();
        args.insert("handle", self.handle as f64);
        args.insert("index", index as f64);
        args.insert("name", name);
        let reply = self
            .helper
            .call_setup(None, "pluginNamespace", args.into())?;
        let mut reply = reply;
        let Value::Object(copy) = &mut reply else {
            return Err(McpThrown::new("could not run: unreadable answer"));
        };
        let read_only_undeclared = copy.get("failed").is_none()
            && copy.get("metadata").is_some_and(|metadata| {
                !matches!(metadata, Value::Object(m) if matches!(m.get("isReadOnly"), Some(Value::Bool(_))))
            });
        let metadata = match (copy.get("failed"), copy.get("metadata")) {
            (Some(failed), _) => Err(rejected(&thrown_of(failed))),
            (None, Some(Value::Object(metadata))) => Ok(Some(metadata_of(metadata))),
            _ => Ok(None),
        };
        Ok(Rc::new(RawTool {
            helper: self.helper.clone(),
            handle: self.handle,
            index,
            name: name.to_owned(),
            description: text(copy, "description").unwrap_or_default(),
            input_schema: match copy.remove("inputSchema") {
                Some(Value::Object(ref schema)) => schema.clone(),
                _ => Object::new(),
            },
            metadata,
            read_only_undeclared,
        }))
    }
}

/// `import()` of plugin entries, done in the helper.
pub struct HelperPlugins(pub Helper);

async fn import(helper: Helper, entry: String, nonce: u64) -> Reply<Rc<dyn PluginModule>> {
    let handle = helper.next_id();
    let mut args = Object::new();
    args.insert("handle", handle as f64);
    args.insert("entryPath", entry.as_str());
    args.insert("nonce", nonce as f64);
    let args = Value::from(args);
    let reply = helper.call_async("pluginImport", args.clone()).await?;
    helper.remember(None, "pluginImport", args);
    let tools = reply
        .as_object()
        .and_then(|r| r.get("tools"))
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter_map(Value::as_object)
                .map(|tool| match tool.get("error") {
                    Some(error) => ExportedTool::Threw(thrown_of(error)),
                    None => ExportedTool::Read {
                        complete: tool.get("complete").and_then(Value::as_bool) == Some(true),
                        name: tool
                            .get("name")
                            .and_then(Value::as_str)
                            .cloned()
                            .unwrap_or_else(JsString::new),
                    },
                })
                .collect()
        });
    Ok(Rc::new(Module {
        helper,
        handle,
        tools,
    }))
}

impl PluginHost for HelperPlugins {
    fn import(&self, entry_path: &str, nonce: u64) -> Task<Reply<Rc<dyn PluginModule>>> {
        start(import(self.0.clone(), entry_path.to_owned(), nonce))
    }
}
