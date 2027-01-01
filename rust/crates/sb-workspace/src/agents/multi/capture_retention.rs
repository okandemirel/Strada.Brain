//! `agents/multi/capture-retention.ts`: retention for capture output under
//! `<project>/Recordings/`.

use std::fs;

use sb_js::dir::{Kind, read_dir_sorted};
use sb_js::path;
use sb_js::sort_by;

use crate::error::Result;
use crate::fsx;

pub const CAPTURE_ENTRIES_TO_KEEP: usize = 25;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CaptureRetentionResult {
    /// Top-level `Recordings/` entries deleted.
    pub removed: f64,
    /// Bytes freed (as walked before deletion).
    pub bytes: f64,
    /// Top-level entries left in place.
    pub kept: f64,
    /// Entries without the lease marker: the user's own, never pruned.
    pub unmarked: f64,
}

fn size_of(file: &str) -> f64 {
    let Ok(stat) = fs::metadata(file) else {
        return 0.0;
    };
    if !stat.is_dir() {
        return stat.len() as f64;
    }
    let mut total = 0.0;
    let mut stack = vec![file.to_owned()];
    let mut visited = 0;
    while visited < 50_000 {
        let Some(dir) = stack.pop() else { break };
        let Ok(entries) = read_dir_sorted(&dir) else {
            return 0.0;
        };
        for entry in entries {
            visited += 1;
            let full = path::join(&[&dir, &entry.name]);
            if entry.kind == Kind::Directory {
                stack.push(full);
            } else if let Ok(found) = fs::metadata(&full) {
                total += found.len() as f64;
            }
        }
    }
    total
}

/// The marker a lease commit drops into every `Recordings/` entry it wrote. Only marked
/// entries are ever pruned.
pub const CAPTURE_MARKER_FILE: &str = ".strada-capture";

pub fn mark_capture_entry(project_root: &str, entry_name: &str) {
    let dir = path::join(&[project_root, "Recordings", entry_name]);
    if fs::metadata(&dir).is_ok_and(|m| m.is_dir()) {
        // An unmarkable entry is simply never pruned.
        let _ = fs::write(
            path::join(&[&dir, CAPTURE_MARKER_FILE]),
            "written by a Strada.Brain lease commit; retention may prune this entry\n",
        );
    }
}

/// Delete all but the newest `keep` marked top-level entries of `<project_root>/Recordings`.
pub fn prune_capture_entries(project_root: &str, keep: usize) -> Result<CaptureRetentionResult> {
    let root = path::join(&[project_root, "Recordings"]);
    if !fsx::exists(&root) {
        return Ok(CaptureRetentionResult::default());
    }
    let names = read_dir_sorted(&root).map_err(|e| {
        // libuv names a file scanned as a folder `ENOTDIR` on Windows too.
        let e = match cfg!(windows) && std::path::Path::new(&root).is_file() {
            true => sb_log::node_fs::node_error("ENOTDIR"),
            false => e,
        };
        fsx::error(&e, "scandir", &root)
    })?;
    let mut entries: Vec<(String, f64)> = Vec::new();
    let mut unmarked = 0.0;
    for entry in names {
        let full = path::join(&[&root, &entry.name]);
        if !fsx::exists(&path::join(&[&full, CAPTURE_MARKER_FILE])) {
            unmarked += 1.0;
            continue;
        }
        if let Ok(stat) = fs::metadata(&full) {
            entries.push((full, fsx::mtime_ms(&stat)));
        }
    }
    sort_by(&mut entries, |a, b| b.1 - a.1);
    let mut bytes = 0.0;
    let mut removed = 0;
    for (doomed, _) in entries.iter().skip(keep) {
        bytes += size_of(doomed);
        if fsx::remove_tree(doomed).is_ok() {
            removed += 1;
        }
    }
    Ok(CaptureRetentionResult {
        removed: f64::from(removed),
        bytes,
        kept: (entries.len() - removed as usize) as f64,
        unmarked,
    })
}
