//! `skills/bundled/unity-helpers`: the C# scripts and the scenes of a Unity project.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::cmp16;
use sb_js::json::Object;
use sb_rt::{start, yield_now};

use super::common::{fail, ok, rejected, string_input, tool_declaration};
use crate::error::SkillError;
use crate::skills::project_files::{
    ProjectFiles, ProjectPathResult, ProjectWalk, resolve_project_path,
};

/// Regular files with the extension `ext` under `dir`, by paths relative to `dir`.
async fn find_files_by_extension(
    dir: String,
    ext: &'static str,
) -> Result<(Vec<String>, ProjectWalk), SkillError> {
    let mut walk = ProjectWalk::default();
    let mut results = Vec::new();
    let mut files = ProjectFiles::new(&dir, None);
    while let Some(file) = files.next(&mut walk).await? {
        if file.rel_path.ends_with(ext) {
            results.push(file.rel_path);
        }
    }
    results.sort_by(|a, b| cmp16(a, b));
    Ok((results, walk))
}

async fn list_files_by_extension(
    input: Object,
    context: ToolContext,
    ext: &'static str,
    noun: &'static str,
    none: &'static str,
) -> Result<ToolExecutionResult, AppError> {
    let directory = string_input(&input, "directory");
    if directory.is_empty() {
        return Ok(fail("Error: directory parameter is required."));
    }
    let resolved = start(resolve_project_path(context, directory.to_string_lossy()))
        .await
        .map_err(rejected)?;
    let full_path = match resolved {
        ProjectPathResult::Ok { full_path } => full_path,
        ProjectPathResult::Refused { error } => return Ok(fail(format!("Error: {error}"))),
    };
    let (files, walk) = start(find_files_by_extension(full_path, ext))
        .await
        .map_err(rejected)?;
    let truncated_note = if walk.truncated {
        "\n\n[Scan limit reached — the list may be incomplete; narrow the directory]"
    } else {
        ""
    };
    if files.is_empty() {
        return Ok(ok(format!("{none}{truncated_note}").as_str()));
    }
    Ok(ok(format!(
        "Found {} {noun}:\n{}{truncated_note}",
        files.len(),
        files.join("\n")
    )
    .as_str()))
}

/// `return listFilesByExtension(…)` from an async function: the caller waits two turns more.
async fn handed_on(
    listing: impl Future<Output = Result<ToolExecutionResult, AppError>> + 'static,
) -> Result<ToolExecutionResult, AppError> {
    let result = start(listing).await;
    yield_now().await;
    yield_now().await;
    result
}

struct FindScripts;

#[async_trait::async_trait(?Send)]
impl IToolBase for FindScripts {
    tool_declaration!(
        "unity_find_scripts",
        "Recursively find all C# (.cs) script files in a Unity project directory.",
        r#"{"type":"object","properties":{"directory":{"type":"string","description":"Root directory to search for .cs files, relative to the project root (an absolute path must be inside the project)"}},"required":["directory"]}"#
    );

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        handed_on(list_files_by_extension(
            input,
            context,
            ".cs",
            "script(s)",
            "No .cs files found.",
        ))
        .await
    }
}

struct ListScenes;

#[async_trait::async_trait(?Send)]
impl IToolBase for ListScenes {
    tool_declaration!(
        "unity_list_scenes",
        "Recursively find all Unity scene (.unity) files in a project directory.",
        r#"{"type":"object","properties":{"directory":{"type":"string","description":"Root directory to search for .unity scene files, relative to the project root (an absolute path must be inside the project)"}},"required":["directory"]}"#
    );

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        handed_on(list_files_by_extension(
            input,
            context,
            ".unity",
            "scene(s)",
            "No .unity scene files found.",
        ))
        .await
    }
}

impl ITool for FindScripts {}
impl ITool for ListScenes {}

pub fn tools() -> Vec<Rc<dyn ITool>> {
    vec![Rc::new(FindScripts), Rc::new(ListScenes)]
}
