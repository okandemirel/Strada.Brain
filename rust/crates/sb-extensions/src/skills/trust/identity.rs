//! What a record is keyed by: the real path of the project and the skill's folder in it.

use std::future::ready;

use sb_js::path;

use crate::skills::skill_import_scan::cwd;

fn real(of: &str) -> Option<String> {
    sb_log::node_fs::canonicalize(of)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// The canonical identity of a project: the real path of its root.
pub async fn project_identity(project_root: String) -> String {
    ready(real(&project_root)).await.unwrap_or(project_root)
}

/// The skill's path relative to the project root, or its folder's name when it is not under it.
pub async fn skill_key(project_id: String, skill_path: String) -> String {
    let real = ready(real(&skill_path)).await.unwrap_or(skill_path);
    let rel = path::relative(&project_id, &real, cwd);
    if rel.is_empty() || rel.starts_with("..") || rel.contains(&format!("..{}", path::SEP)) {
        return path::basename(&real).to_owned();
    }
    rel.replace(path::SEP, "/")
}
