//! `agents/tools/file-write.ts`: create or overwrite a file. Its contained open and write live in
//! `sb_security`.

use std::future::ready;

use sb_codeintel::agents::tools::unity::meta_file_utils::{
    generate_meta_content, generate_unity_guid, meta_path_for, should_generate_meta,
};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_input::{
    require_non_empty_string, require_string, summarize_input,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, round};
use sb_js::{JsString, path};
use sb_rt::start;
use sb_security::agents::tools::file_write::write_file_inside_root;
use sb_security::security::framework_package_path::manifest_write_refusal;
use sb_security::security::path_guard::ValidatePathOptions;
use sb_workspace::agents::multi::lease_code_index::{
    FILE_TOOL_INDEX_WAIT_MS, index_run_file_changes,
};

use super::fsx;
use super::git_internals_guard::{GIT_INTERNALS_ERROR, is_git_internals_path};
use super::js::{self, fail, join, schema};
use super::nearby_names::same_name_elsewhere;

/// 256KB max write.
const MAX_WRITE_SIZE: usize = 256 * 1024;

pub struct FileWriteTool;

/// `await manifestWriteRefusal(…)`.
pub(super) async fn manifest_refusal(
    project: &str,
    full: &str,
    after: Option<String>,
    before: Option<String>,
) -> Result<Option<String>, AppError> {
    let (project, full) = (project.to_owned(), full.to_owned());
    start(async move {
        manifest_write_refusal(&project, &full, after.as_deref(), before.as_deref())
            .await
            .map_err(js::js_error)
    })
    .await
}

/// `await isGitInternalsPath(…)`.
pub(super) async fn git_internals(project: &str, full: &str) -> bool {
    let (project, full) = (project.to_owned(), full.to_owned());
    start(async move { is_git_internals_path(&project, &full).await }).await
}

/// `await indexRunFileChanges(context, touched)`.
pub(super) async fn index_changes(project: &str, touched: Vec<String>) {
    let project = project.to_owned();
    start(async move {
        index_run_file_changes(project, touched, FILE_TOOL_INDEX_WAIT_MS).await;
    })
    .await;
}

/// What a failed contained write says of itself.
#[derive(Clone)]
pub(super) struct WriteError {
    pub code: Option<String>,
    pub message: String,
}

/// `await writeFileInsideRoot(…)`.
pub(super) async fn write_inside_root(
    project: &str,
    target: &str,
    content: String,
    exclusive: bool,
) -> Result<(), WriteError> {
    let (project, target) = (project.to_owned(), target.to_owned());
    start(async move {
        write_file_inside_root(&project, &target, &content, exclusive)
            .await
            .map_err(|error| WriteError {
                code: error.code().map(str::to_owned),
                message: error.to_string(),
            })
    })
    .await
}

#[async_trait::async_trait(?Send)]
impl IToolBase for FileWriteTool {
    fn name(&self) -> String {
        "file_write".to_owned()
    }

    fn description(&self) -> String {
        "Create or overwrite a file in the Unity project. Use this to create new C# scripts, ScriptableObjects, or other files following Strada conventions. IMPORTANT: Always read a file first before overwriting it.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"path":{"type":"string","description":"Relative path from project root (e.g., 'Assets/Modules/Combat/CombatSystem.cs')"},"content":{"type":"string","description":"The complete file content to write. Required: pass \"\" only to empty the file."}},"required":["path","content"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(fail("Error: file writing is disabled in read-only mode"));
        }

        // Nothing checks a call against the schema before this, and a content that
        // was dropped or misnamed must not be read as "": that empties the file.
        let preview = summarize_input(&input);
        let shown = match require_non_empty_string(&input, "path", &preview) {
            Ok(value) => value,
            Err(error) => return Ok(error),
        };
        let content = match require_string(&input, "content", &preview) {
            Ok(value) => value.to_string_lossy(),
            Err(error) => return Ok(error),
        };
        let rel_path = shown.to_string_lossy();
        let project = context.project_path.as_str();

        // allowMissingParents: this tool creates the directory chain itself.
        let options = ValidatePathOptions {
            allow_missing_parents: true,
            write: true,
        };
        let check = js::validate(project, &rel_path, options).await?;
        if !check.valid {
            return Ok(fail(format!("Error: {}", js::refusal(&check)).as_str()));
        }
        let full = check.full_path.as_str();
        if git_internals(project, full).await {
            return Ok(fail(GIT_INTERNALS_ERROR));
        }

        // Size check
        #[allow(clippy::disallowed_methods)] // The limit is in bytes.
        let byte_length = content.len();
        if byte_length > MAX_WRITE_SIZE {
            return Ok(fail(
                format!(
                    "Error: content too large ({}KB). Max: {}KB",
                    number_to_string(round(byte_length as f64 / 1024.0)),
                    MAX_WRITE_SIZE / 1024
                )
                .as_str(),
            ));
        }
        if let Some(refusal) = manifest_refusal(project, full, Some(content.clone()), None).await?
            && !refusal.is_empty()
        {
            return Ok(fail(format!("Error: {refusal}").as_str()));
        }

        let could_not = |code: Option<&str>| {
            let code = match code {
                Some(code) if !code.is_empty() => format!(" ({code})"),
                _ => String::new(),
            };
            Ok(fail(format!("Error: could not write file{code}").as_str()))
        };

        // Asked before the write, because afterwards every path exists.
        let is_new_file = !start({
            let full = full.to_owned();
            async move { path_exists(&full).await }
        })
        .await;
        if let Err(error) = ready(fsx::make_dirs(&path::dirname(full))).await {
            return could_not(Some(&error.code));
        }
        if let Err(error) = write_inside_root(project, full, content.clone(), false).await {
            return could_not(error.code.as_deref());
        }

        // Generate .meta file for new Unity assets (exclusive: never over an existing one).
        let mut meta_generated = false;
        if should_generate_meta(full, project) {
            let meta_path = meta_path_for(full);
            let guid = generate_unity_guid();
            let meta = generate_meta_content(&guid, path::extname(&rel_path));
            // A failure, EEXIST or any other, never fails the main write.
            meta_generated = write_inside_root(project, &meta_path, meta, true)
                .await
                .is_ok();
        }

        // In the checkout itself (no lease), code_search finds it before the next call.
        index_changes(project, vec![full.to_owned()]).await;

        let line_count = content.split('\n').count();
        let meta_note = if meta_generated { " (+.meta)" } else { "" };
        // Creating a second file under a name the project already uses is worth
        // one sentence at the moment it happens.
        let twins = if is_new_file {
            let (root, target) = (project.to_owned(), full.to_owned());
            start(async move { same_name_elsewhere(&root, &target, 3).await }).await
        } else {
            Vec::new()
        };
        let twin_note = if twins.is_empty() {
            String::new()
        } else {
            format!(
                " — note: that filename also exists at: {}",
                twins.join(", ")
            )
        };
        let mut extra = Object::new();
        extra.insert("path", Value::String(shown.clone()));
        extra.insert("lineCount", Value::Number(line_count as f64));
        extra.insert("byteLength", Value::Number(byte_length as f64));
        extra.insert("metaGenerated", Value::Bool(meta_generated));
        Ok(ToolExecutionResult {
            content: join(&[
                &JsString::from("File written: "),
                &shown,
                &JsString::from(
                    format!(" ({line_count} lines, {byte_length} bytes){meta_note}{twin_note}")
                        .as_str(),
                ),
            ]),
            is_error: None,
            metadata: Some(ToolResultMetadata {
                extra,
                ..ToolResultMetadata::default()
            }),
        })
    }
}

impl ITool for FileWriteTool {}

/// Whether a path is already there — asked before a write, never after.
async fn path_exists(full_path: &str) -> bool {
    ready(fsx::stat(full_path)).await.is_ok()
}
