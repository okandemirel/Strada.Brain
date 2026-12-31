//! The part of `agents/orchestrator.ts` the deletion rule asks; the rest is a later unit's.

use sb_js::dir::{Kind, read_dir_sorted};
use sb_js::path;

use crate::fsx;

/// The same-named script under `Assets/Modules/`, project-relative, or nothing. Bounded walk: a
/// twin lookup is a message detail, not a census.
pub fn find_module_twin(project_path: &str, loose_rel: &str) -> Option<String> {
    let base = path::basename(loose_rel);
    let modules = path::join(&[project_path, "Assets", "Modules"]);
    if !fsx::exists(&modules) {
        return None;
    }
    let mut stack = vec![modules];
    let mut visited = 0;
    while visited < 20_000 {
        let Some(dir) = stack.pop() else { break };
        let Ok(entries) = read_dir_sorted(&dir) else {
            continue;
        };
        for entry in entries {
            visited += 1;
            let full = path::join(&[&dir, &entry.name]);
            if entry.kind == Kind::Directory {
                stack.push(full);
            } else if entry.name == base {
                return Some(fsx::relative(project_path, &full).replace(path::SEP, "/"));
            }
        }
    }
    None
}
