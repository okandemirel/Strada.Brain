//! `campaign/project-repository.ts`: does the project have a git repository at all? Answered
//! from the filesystem, before any git process is started.

use std::path::Path;

use sb_js::path::{dirname, join};

/// Is there a `.git` (a directory, or a worktree's file) at or above `project_root`?
pub fn git_above(project_root: &str) -> bool {
    let mut at = project_root.to_owned();
    loop {
        if Path::new(&join(&[&at, ".git"])).exists() {
            return true;
        }
        let up = dirname(&at);
        if up == at {
            return false;
        }
        at = up;
    }
}

/// True only when git cannot find a repository for `project_root`: no `.git` anywhere at or
/// above it, and no `GIT_DIR` / `GIT_WORK_TREE` pointing git somewhere else. `env` reads the
/// process environment.
pub fn certainly_no_repository(project_root: &str, env: impl Fn(&str) -> Option<String>) -> bool {
    let set = |name| env(name).is_some_and(|v| !v.is_empty());
    if set("GIT_DIR") || set("GIT_WORK_TREE") {
        return false;
    }
    !git_above(project_root)
}
