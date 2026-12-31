//! Which paths travel into a lease and back, and the guarded removal of a lease's directory.

use sb_js::{len16, path, slice16};

use super::super::derived_build_output::is_derived_build_output;
use super::manager::Inner;
use crate::error::{Error, Result};
use crate::fsx;

pub(super) const BASE_FALLBACK_COPY_EXCLUDES: [&str; 10] = [
    ".git",
    "node_modules",
    ".strada-memory",
    // .strada holds lease-conflict quarantines and vault indexes.
    ".strada",
    ".strada-lease-owner.json",
    // Older leases wrote the seed inside the workspace.
    ".strada-lease-seed.json",
    "dist",
    "coverage",
    ".cache",
    ".vite",
];

pub(super) const DERIVED_COPY_EXCLUDES: [&str; 8] = [
    ".git",
    "node_modules",
    ".strada",
    ".strada-lease-owner.json",
    ".strada-lease-seed.json",
    "coverage",
    ".cache",
    ".vite",
];

/// Did this unlink fail because the file was already gone? `code` is the error's own.
pub fn is_already_gone(code: Option<&str>) -> bool {
    code == Some("ENOENT")
}

pub(super) fn is_inside_path(root: &str, candidate: &str) -> bool {
    candidate == root
        || candidate
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with(path::SEP))
}

/// `path.slice(root.length).replace(/^[/\\]/, "")`.
fn below(root: &str, file: &str) -> String {
    let rest = slice16(file, len16(root) as i64, None).into_owned();
    match rest.strip_prefix(['/', '\\']) {
        Some(rest) => rest.to_owned(),
        None => rest,
    }
}

fn first_segment(rel: &str) -> &str {
    rel.split(['/', '\\']).next().unwrap_or_default()
}

impl Inner {
    /// Exclusions for the write-back walk, which must use exactly the list the seed used.
    pub(super) fn should_commit_entry(&self, root: &str, file: &str) -> Result<bool> {
        if file == root {
            return Ok(true);
        }
        let rel = below(root, file);
        if rel.is_empty() || first_segment(&rel).is_empty() {
            return Ok(true);
        }
        // A `.git` below the root is a submodule's git dir or gitdir pointer.
        if path::basename(file) == ".git" || is_derived_build_output(&rel)? {
            return Ok(false);
        }
        let first = first_segment(&rel);
        Ok(!self.fallback_excludes.contains(first) && !DERIVED_COPY_EXCLUDES.contains(&first))
    }

    pub(super) fn should_copy_entry(&self, source_root: &str, source_path: &str) -> bool {
        if source_path == source_root {
            return true;
        }
        let rel = below(source_root, source_path);
        let first = first_segment(&rel);
        if rel.is_empty() || first.is_empty() {
            return true;
        }
        if path::basename(source_path) == ".git" {
            return false;
        }
        if source_root != self.project_root {
            // The operator's heavy-directory excludes apply to a derived copy too.
            return !DERIVED_COPY_EXCLUDES.contains(&first)
                && !self.configured_heavy_excludes.contains(first);
        }
        !self.fallback_excludes.contains(first)
    }

    pub(super) fn remove_directory(&self, workspace_path: &str) -> Result<()> {
        let normalized = fsx::resolve(&[workspace_path]);
        if !is_inside_path(&self.lease_root, &normalized) {
            return Err(Error::Message(format!(
                "Refusing to clean up outside lease root: {normalized}"
            )));
        }
        fsx::remove_tree(&normalized)?;
        Ok(())
    }
}
