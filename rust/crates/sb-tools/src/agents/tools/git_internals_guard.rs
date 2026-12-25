//! `agents/tools/git-internals-guard.ts`: the file tools neither write nor delete git's own
//! files.

use std::future::ready;

use sb_js::path;
use sb_rt::start;

use super::fsx;
use super::js;

pub const GIT_INTERNALS_ERROR: &str = "Error: writing to or deleting git's internal files (.git/) is not permitted through file tools; use the git_* tools to change repository state.";

/// The path with every EXISTING component resolved through symlinks, so a symlinked directory
/// cannot hide where a new file would land.
async fn canonical(full_path: String) -> String {
    let mut tail: Vec<String> = Vec::new();
    let mut current = js::resolve(&[&full_path]);
    loop {
        if let Ok(real) = ready(fsx::real_path(&current)).await {
            let mut parts = vec![real.as_str()];
            parts.extend(tail.iter().rev().map(String::as_str));
            return path::join(&parts);
        }
        let parent = path::dirname(&current);
        if parent == current {
            return js::resolve(&[&full_path]);
        }
        tail.push(path::basename(&current).to_owned());
        current = parent;
    }
}

/// Does `full_path` (a path validatePath accepted) name a `.git` entry of the project, or
/// anything inside one?
pub async fn is_git_internals_path(project_path: &str, full_path: &str) -> bool {
    let target = start(canonical(full_path.to_owned())).await;
    let resolved = js::resolve(&[project_path]);
    let roots = [resolved, start(canonical(project_path.to_owned())).await];
    for root in roots {
        let rel = js::relative(&root, &target);
        if rel.is_empty()
            || rel == ".."
            || rel.starts_with(&format!("..{}", std::path::MAIN_SEPARATOR))
            || path::is_absolute(&rel)
        {
            continue;
        }
        return rel
            .split(['\\', '/'])
            .any(|segment| sb_js::to_lower_case(segment) == ".git");
    }
    false
}
