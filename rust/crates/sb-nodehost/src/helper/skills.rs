//! Skill modules as the helper holds them: the `import()` of `skills/skill-loader.ts`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_extensions::error::SkillError;
use sb_extensions::skills::skill_loader::ToolModule;
use sb_js::json::{Object, Value};

use super::client::Helper;
use super::plugins::{metadata_of, result_of, text};
use super::strada::{args, execute_in_helper, execute_members};
use crate::agents::plugins::plugin_loader::rejected;
use crate::core::strada_mcp_tool_loader::McpThrown;

/// One imported module. The helper holds its tools until the last of them here is dropped.
struct SkillModule {
    helper: Helper,
    handle: u64,
    /// What a helper started later is given this import by.
    key: String,
}

impl Drop for SkillModule {
    fn drop(&mut self) {
        self.helper.forget(&self.key);
        self.helper
            .notify("release", args([("handle", (self.handle as f64).into())]));
    }
}

struct SkillTool {
    module: Rc<SkillModule>,
    index: usize,
    name: String,
    description: String,
    input_schema: Object,
    metadata: Result<Option<ToolMetadata>, AppError>,
    read_only_undeclared: bool,
    load_error: Option<AppError>,
}

/// A thrown value as the helper describes it.
fn error_of(thrown: &Object) -> AppError {
    let mut error = AppError::new(text(thrown, "message").unwrap_or_default());
    if let Some(name) = text(thrown, "name") {
        error.name = name;
    }
    error.code = text(thrown, "code");
    error
}

#[async_trait::async_trait(?Send)]
impl IToolBase for SkillTool {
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
        let members = execute_members(&context);
        let reply = execute_in_helper(
            &self.module.helper,
            "skillExecute",
            self.module.handle,
            self.index,
            input,
            &context,
            members,
        );
        let mut reply = reply.await.map_err(|e| rejected(&e))?;
        let Value::Object(outcome) = &mut reply else {
            return Err(AppError::new("could not run: unreadable answer"));
        };
        if let Some(Value::Object(thrown)) = outcome.get("thrown") {
            return Err(error_of(thrown));
        }
        // The caller reads `content` of whatever it gets.
        let nothing = match outcome.get("result") {
            None | Some(Value::Undefined) => Some("undefined"),
            Some(Value::Null) => Some("null"),
            Some(_) => None,
        };
        if let Some(nothing) = nothing {
            let mut error = AppError::new(format!(
                "Cannot read properties of {nothing} (reading 'content')"
            ));
            error.name = "TypeError".to_owned();
            return Err(error);
        }
        Ok(result_of(outcome.remove("result").unwrap_or_default()))
    }
}

impl ITool for SkillTool {
    fn get_metadata(&self) -> Result<Option<ToolMetadata>, AppError> {
        self.metadata.clone()
    }

    fn read_only_undeclared(&self) -> bool {
        self.read_only_undeclared
    }

    fn load_error(&self) -> Option<AppError> {
        self.load_error.clone()
    }
}

fn tool_of(module: &Rc<SkillModule>, index: usize, tool: &Object) -> Rc<dyn ITool> {
    let failed = tool.get("failed").and_then(Value::as_object);
    let declared = tool.get("metadata").and_then(Value::as_object);
    let read_only_undeclared = failed.is_none()
        && declared.is_some_and(|m| !matches!(m.get("isReadOnly"), Some(Value::Bool(_))));
    let metadata = match failed {
        Some(failed) => Err(error_of(failed)),
        None => Ok(declared.map(metadata_of)),
    };
    Rc::new(SkillTool {
        module: module.clone(),
        index,
        // A tool whose name could not be read is the double of no other.
        name: text(tool, "name").unwrap_or_else(|| format!("\0{index}")),
        description: text(tool, "description").unwrap_or_default(),
        input_schema: tool
            .get("inputSchema")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        metadata,
        read_only_undeclared,
        load_error: tool.get("error").and_then(Value::as_object).map(error_of),
    })
}

fn load_failed(thrown: &McpThrown) -> SkillError {
    SkillError::Thrown(thrown.message.to_string_lossy())
}

/// `await import(entry)` with the nonce in the query, and what the loader reads of the module.
pub(super) async fn import(
    helper: Helper,
    entry_path: String,
    nonce: u64,
) -> Result<ToolModule, SkillError> {
    let handle = helper.next_id();
    let members = args([
        ("handle", (handle as f64).into()),
        ("entryPath", entry_path.as_str().into()),
        ("nonce", (nonce as f64).into()),
    ]);
    let reply = helper
        .call_async("skillImport", members.clone())
        .await
        .map_err(|e| load_failed(&e))?;
    let key = format!("skill:{handle}");
    helper.remember(Some(&key), "skillImport", members);
    let module = Rc::new(SkillModule {
        helper,
        handle,
        key,
    });
    let reply = reply.as_object().cloned().unwrap_or_default();
    let tools: Vec<Rc<dyn ITool>> = reply
        .get("tools")
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter_map(Value::as_object)
                .enumerate()
                .map(|(index, tool)| tool_of(&module, index, tool))
                .collect()
        })
        .unwrap_or_default();
    Ok(match text(&reply, "kind").as_deref() {
        Some("default") => ToolModule {
            default: Some(tools),
            tools: None,
        },
        Some("tools") => ToolModule {
            default: None,
            tools: Some(tools),
        },
        _ => ToolModule::default(),
    })
}
