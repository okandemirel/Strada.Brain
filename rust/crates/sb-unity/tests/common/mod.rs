//! Worlds as `fixtures/sb-unity/W7-UNI1/record.ts` builds them: a project in a temporary folder.

#![allow(dead_code, clippy::unwrap_used)]

use std::path::Path;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_js::cmp16;

pub mod core;
pub mod memory;

/// `name/`, `name ->` with its target, or a file's text, for every entry outside `Packages/`.
pub fn tree(root: &str) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    walk(Path::new(root), "", &mut out);
    out
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, Option<String>)>) {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by(|a, b| cmp16(a, b));
    for name in names {
        if prefix.is_empty() && name == "Packages" {
            continue;
        }
        let full = dir.join(&name);
        let rel = format!("{prefix}{name}");
        let kind = std::fs::symlink_metadata(&full).unwrap().file_type();
        if kind.is_symlink() {
            let to = std::fs::read_link(&full).unwrap();
            out.push((format!("{rel} ->"), Some(to.to_string_lossy().into_owned())));
        } else if kind.is_dir() {
            out.push((format!("{rel}/"), None));
            walk(&full, &format!("{rel}/"), out);
        } else {
            let body = std::fs::read(&full).unwrap();
            out.push((rel, Some(String::from_utf8_lossy(&body).into_owned())));
        }
    }
}

pub fn put(root: &str, rel: &str, text: &str) {
    let target = Path::new(root).join(rel);
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(target, text).unwrap();
}

pub fn link(root: &str, at: &str, to: &str) {
    let target = Path::new(root).join(at);
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    sb_log::node_fs::symlink(to, target.to_str().unwrap()).unwrap();
}

/// `tool.execute(input, context)` on a fresh runtime, the input given as JSON text.
pub fn execute(
    tool: impl IToolBase + 'static,
    input: &str,
    context: ToolContext,
) -> Result<ToolExecutionResult, AppError> {
    let input = sb_js::json::parse(input)
        .unwrap()
        .as_object()
        .cloned()
        .unwrap();
    sb_rt::run(async move { tool.execute(input, context).await }).unwrap()
}

/// `createToolContext({ projectPath })`.
pub fn context(project: &str) -> ToolContext {
    ToolContext {
        project_path: project.to_owned(),
        working_directory: project.to_owned(),
        ..ToolContext::default()
    }
}

/// The result's text.
pub fn content(result: &ToolExecutionResult) -> String {
    result.content.to_string_lossy()
}

/// A file of the project, as text.
pub fn read(project: &str, rel: &str) -> String {
    std::fs::read_to_string(Path::new(project).join(rel)).unwrap()
}
