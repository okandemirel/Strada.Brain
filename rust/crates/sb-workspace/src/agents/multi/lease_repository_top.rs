//! `agents/multi/lease-repository-top.ts`: a project below the top of its repository is leased
//! as a copy.

use sb_js::path;

use crate::error::Result;
use crate::fsx;

/// Whether the nearest `.git` at or above `project_root` belongs to a folder above it.
pub fn is_below_repository_top(project_root: &str) -> Result<bool> {
    let start = sb_log::node_fs::canonicalize(project_root)
        .map_err(|e| fsx::error(&e, "realpath", project_root))?
        .to_string_lossy()
        .into_owned();
    let mut at = start.clone();
    loop {
        if fsx::exists(&path::join(&[&at, ".git"])) {
            return Ok(at != start);
        }
        let up = path::dirname(&at);
        if up == at {
            return Ok(false);
        }
        at = up;
    }
}
