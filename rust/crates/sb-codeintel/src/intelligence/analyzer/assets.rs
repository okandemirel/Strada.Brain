//! The assembly definitions, prefabs and scenes of a project.

use std::future::ready;

use sb_contracts::intelligence::strada_analyzer::{AsmdefInfo, PrefabInfo, SceneInfo};
use sb_js::json::{self, Value};
use sb_js::{DepthGuard, JsError, Regex, template_string};
use sb_log::Logger;

use super::discovery::{find, relative};
use crate::intelligence::framework::text::truthy;
use crate::read::read_utf8;

/// `String(value ?? "")`.
fn as_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null | Value::Undefined) => String::new(),
        Some(v) => template_string(v, &mut DepthGuard::new(1000)).unwrap_or_default(),
    }
}

/// The asmdef of a file's text, or `None` where the original's `try` throws.
fn asmdef(content: &str, file_path: String) -> Option<AsmdefInfo> {
    let parsed = json::parse(content).ok()?;
    if matches!(parsed, Value::Null) {
        return None;
    }
    Some(AsmdefInfo {
        name: as_text(parsed.get("name")),
        file_path,
        root_namespace: as_text(parsed.get("rootNamespace").filter(|v| truthy(v))),
        references: match parsed.get("references") {
            Some(Value::Array(items)) => items.iter().map(|i| as_text(Some(i))).collect(),
            _ => Vec::new(),
        },
    })
}

pub(super) async fn find_asmdef_files(
    project: String,
    logger: &'static Logger,
) -> Result<Vec<AsmdefInfo>, JsError> {
    let files = ready(find(&project, "**/*.asmdef")).await?;
    let mut found = Vec::new();
    for file_path in files {
        let content = ready(read_utf8(&file_path)).await.ok();
        match content.and_then(|c| asmdef(&c, relative(&project, &file_path))) {
            Some(info) => found.push(info),
            None => {
                let _ = logger.debug(format!("Failed to parse asmdef: {file_path}"), None);
            }
        }
    }
    Ok(found)
}

fn name_of(file_path: &str, extension: &str) -> String {
    let base = sb_js::path::basename(file_path);
    base.strip_suffix(extension).unwrap_or(base).to_owned()
}

pub(super) async fn find_prefab_files(
    project: String,
    logger: &'static Logger,
) -> Result<Vec<PrefabInfo>, JsError> {
    let files = ready(find(&project, "**/*.prefab")).await?;
    let pattern = Regex::new(
        r"m_Script:\s*\{fileID:\s*\d+,\s*guid:\s*([0-9a-f]{32})",
        "g",
    )?;
    let mut found = Vec::new();
    for file_path in files {
        let guids = ready(read_utf8(&file_path))
            .await
            .ok()
            .and_then(|content| pattern.match_all(&content).ok());
        let Some(matches) = guids else {
            let _ = logger.debug(format!("Failed to parse prefab: {file_path}"), None);
            continue;
        };
        let mut script_guids: Vec<String> = Vec::new();
        for guid in matches
            .into_iter()
            .filter_map(|m| m.groups.get(1).cloned().flatten())
        {
            if !script_guids.contains(&guid) {
                script_guids.push(guid);
            }
        }
        found.push(PrefabInfo {
            name: name_of(&file_path, ".prefab"),
            file_path: relative(&project, &file_path),
            script_guids,
        });
    }
    Ok(found)
}

pub(super) async fn find_scene_files(
    project: String,
    logger: &'static Logger,
) -> Result<Vec<SceneInfo>, JsError> {
    let files = ready(find(&project, "**/*.unity")).await?;
    let pattern = Regex::new("^--- !u!1 &", "gm")?;
    let mut found = Vec::new();
    for file_path in files {
        let count = ready(read_utf8(&file_path))
            .await
            .ok()
            .and_then(|content| pattern.match_all(&content).ok())
            .map(|m| m.len());
        let Some(count) = count else {
            let _ = logger.debug(format!("Failed to parse scene: {file_path}"), None);
            continue;
        };
        found.push(SceneInfo {
            name: name_of(&file_path, ".unity"),
            file_path: relative(&project, &file_path),
            root_object_count: count as f64,
        });
    }
    Ok(found)
}
