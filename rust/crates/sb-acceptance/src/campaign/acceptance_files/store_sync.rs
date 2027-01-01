//! The acceptance folder on disk: written, restored, removed, and kept out of git while
//! ephemeral.

use std::fs;
use std::path::Path;

use sb_js::DepthGuard;
use sb_js::{JsString, cmp16};
use sb_log::node_fs;
use sb_rt::common::rename::FsError;

use crate::campaign::scope_types::AcceptanceSource;

use super::foreign_scan::scan_foreign_acceptance_namespace;
use super::harness::carries_own_stamp;
use super::render::{AcceptanceHarness, acceptance_file_set, is_rendered_asmdef};
use super::unity_project::{
    READ_LIMIT, abs_of, lstat_of, read_text, read_utf8, resolve_root, sorted_names,
};
use super::{ACCEPTANCE_ASMDEF_PATH, ACCEPTANCE_DIR, AcceptanceFilesError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcceptanceMaterializeMode {
    Committed,
    Ephemeral,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AcceptanceSyncResult {
    /// Files that differed from the stored bytes, were not stored, or (committed checks) were
    /// missing, all put right. Not metas, and not a file the system itself wrote in another
    /// version. From `restore_acceptance`, also files outside the folder that could answer for a
    /// check: left as they are.
    pub tamper: Vec<String>,
    /// Every path written, metas included.
    pub written: Vec<String>,
    /// Every path removed because it is not stored.
    pub deleted: Vec<String>,
}

fn unity_root(project_root: &str) -> Result<String, AcceptanceFilesError> {
    let root = resolve_root(project_root);
    if lstat_of(&sb_js::path::join(&[&root, "Assets"])).is_none() {
        return Err(AcceptanceFilesError::Refused(format!(
            "{root} is not a Unity project: it has no Assets folder"
        )));
    }
    Ok(root)
}

/// A checkout's line endings are not an edit.
fn lf(text: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len());
    for (i, &u) in text.iter().enumerate() {
        if u == u16::from(b'\r') && text.get(i + 1) == Some(&u16::from(b'\n')) {
            continue;
        }
        out.push(u);
    }
    out
}

/// Bytes in the folder that only the system writes, whatever their line endings: the canonical
/// ones, a stamped C# file, or an asmdef it rendered for an older plan.
fn system_wrote(rel: &str, abs: &str, canonical: Option<&JsString>) -> bool {
    let Some(raw) = read_text(abs, READ_LIMIT) else {
        return false;
    };
    let text = raw.replace("\r\n", "\n");
    if canonical.is_some_and(|c| lf(c.units()) == text.encode_utf16().collect::<Vec<_>>()) {
        return true;
    }
    if rel == ACCEPTANCE_ASMDEF_PATH {
        is_rendered_asmdef(&text)
    } else {
        rel.ends_with(".cs") && carries_own_stamp(&text)
    }
}

fn is_meta(rel: &str) -> bool {
    rel.ends_with(".meta")
}

fn is_tamper(rel: &str, abs: &str, canonical: Option<&JsString>) -> bool {
    !is_meta(rel) && !system_wrote(rel, abs, canonical)
}

fn fs_error(error: &std::io::Error, call: &str, path: &str) -> AcceptanceFilesError {
    FsError::new(error, &format!("{call} '{path}'")).into()
}

fn unlink(path: &str) -> Result<(), AcceptanceFilesError> {
    node_fs::remove_file(path).map_err(|e| fs_error(&e, "unlink", path))
}

/// `writeFileSync`. libuv says `EISDIR` of a folder where Windows itself says access is denied.
fn write_file(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    fs::write(path, bytes).map_err(|e| {
        if cfg!(windows) && Path::new(path).is_dir() {
            node_fs::node_error("EISDIR")
        } else {
            e
        }
    })
}

fn mkdirs(path: &str) -> Result<(), AcceptanceFilesError> {
    node_fs::make_dirs(Path::new(path)).map_err(|e| fs_error(&e, "mkdir", path))
}

/// What `rmSync` says of a removal the system refused: words of its own, and no code for a
/// failure it does not know.
pub(crate) fn not_removed(error: &std::io::Error, path: &str) -> FsError {
    let system = error.to_string();
    let words = system.split(" (os error").next().unwrap_or_default();
    let reason = node_fs::reason(error);
    let (code, message) = match reason.split(':').next().unwrap_or_default() {
        code @ ("EPERM" | "EACCES" | "ENOTEMPTY" | "ENOTDIR") => {
            (code, format!("{code}, {words}: '{path}'"))
        }
        _ => ("", format!(", Unknown error: {words} '{path}'")),
    };
    FsError {
        code: code.to_owned(),
        message,
    }
}

/// `rmSync(path, { recursive: true, force: true })`.
fn rm_recursive(path: &str) -> Result<(), AcceptanceFilesError> {
    let removed = match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => fs::remove_dir_all(path),
        // `unlinkSync` takes a link to a folder on Windows too.
        Ok(_) => node_fs::remove_file(path),
        // Below a file there is nothing to remove.
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => Ok(()),
        Err(e) => Err(e),
    };
    match removed {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(not_removed(&e, path).into()),
        _ => Ok(()),
    }
}

fn record_foreign(
    abs: &str,
    rel: &str,
    tamper: &mut Vec<String>,
    depth: &mut DepthGuard,
) -> Result<(), AcceptanceFilesError> {
    if lstat_of(abs).is_some_and(|s| s.is_dir()) {
        for name in sorted_names(abs).map_err(|e| fs_error(&e, "scandir", abs))? {
            let child = sb_js::path::join(&[abs, &name]);
            let child_rel = format!("{rel}/{name}");
            depth.enter(|deeper| record_foreign(&child, &child_rel, tamper, deeper))??;
        }
    } else if !is_meta(rel) {
        tamper.push(rel.to_owned());
    }
    Ok(())
}

fn sorted(mut paths: Vec<String>) -> Vec<String> {
    paths.sort_by(|a, b| cmp16(a, b));
    paths
}

fn unique(paths: Vec<String>) -> Vec<String> {
    let mut paths = sorted(paths);
    paths.dedup();
    paths
}

/// Make the acceptance folder hold exactly `files`. Nothing is written through a symlink: a
/// folder or file swapped for one is removed and recreated. A changed `.meta` is put right
/// silently.
fn sync_acceptance(
    project_root: &str,
    files: &[(String, JsString)],
    missing_is_tamper: bool,
) -> Result<AcceptanceSyncResult, AcceptanceFilesError> {
    let root = unity_root(project_root)?;
    let mut tamper = Vec::new();
    let mut written = Vec::new();
    let mut deleted = Vec::new();

    let dir_abs = abs_of(&root, ACCEPTANCE_DIR);
    if lstat_of(&dir_abs).is_some_and(|s| !s.is_dir()) {
        unlink(&dir_abs)?;
        deleted.push(ACCEPTANCE_DIR.to_owned());
        tamper.push(ACCEPTANCE_DIR.to_owned());
    }
    mkdirs(&dir_abs)?;

    for name in sorted_names(&dir_abs).map_err(|e| fs_error(&e, "scandir", &dir_abs))? {
        let rel = format!("{ACCEPTANCE_DIR}/{name}");
        let abs = sb_js::path::join(&[&dir_abs, &name]);
        let Some(stat) = lstat_of(&abs) else {
            continue;
        };
        if stat.is_dir() {
            record_foreign(&abs, &rel, &mut tamper, &mut DepthGuard::new(4096))?;
            rm_recursive(&abs)?;
            deleted.push(rel);
        } else if !files.iter().any(|(path, _)| *path == rel) {
            // A check the store no longer holds is the system's own.
            let edited = if stat.is_file() {
                is_tamper(&rel, &abs, None)
            } else {
                !is_meta(&rel)
            };
            if edited {
                tamper.push(rel.clone());
            }
            unlink(&abs)?;
            deleted.push(rel);
        }
    }

    for (rel, text) in files {
        let abs = abs_of(&root, rel);
        let stat = lstat_of(&abs);
        let bytes = text.to_string_lossy().into_bytes();
        match stat {
            Some(stat) if stat.is_file() => {
                if fs::read(&abs).map_err(|e| fs_error(&e, "open", &abs))? == bytes {
                    continue;
                }
                // Still rewritten: the canonical bytes are LF, whatever the checkout made of them.
                if is_tamper(rel, &abs, Some(text)) {
                    tamper.push(rel.clone());
                }
            }
            Some(_) => {
                rm_recursive(&abs)?;
                if !is_meta(rel) {
                    tamper.push(rel.clone());
                }
            }
            None => {
                if missing_is_tamper && !is_meta(rel) {
                    tamper.push(rel.clone());
                }
            }
        }
        write_file(&abs, &bytes).map_err(|e| fs_error(&e, "open", &abs))?;
        written.push(rel.clone());
    }
    Ok(AcceptanceSyncResult {
        tamper: unique(tamper),
        written: sorted(written),
        deleted: sorted(deleted),
    })
}

const EXCLUDE_BEGIN: &str = "# >>> strada-acceptance: ephemeral checks, removed with them";
const EXCLUDE_END: &str = "# <<< strada-acceptance";

struct GitExclude {
    exclude: String,
    prefix: String,
}

/// The git exclude file that governs this project, and the project's path inside its repository.
fn git_exclude_for(root: &str) -> Result<Option<GitExclude>, AcceptanceFilesError> {
    let cwd = || resolve_root(".");
    let mut dir = root.to_owned();
    loop {
        let dot_git = sb_js::path::join(&[&dir, ".git"]);
        let mut git_dir = None;
        if let Ok(stat) = fs::metadata(&dot_git) {
            if stat.is_dir() {
                git_dir = Some(dot_git);
            } else if stat.is_file()
                && let Ok(text) = read_utf8(&dot_git)
            {
                let target = re!(r"^gitdir:\s*(.+)$", "m").group(&text)?;
                if let Some(target) = target.as_deref().map(sb_js::trim)
                    && !target.is_empty()
                {
                    git_dir = Some(sb_js::path::resolve(&[&dir, target], cwd));
                }
            }
        }
        if let Some(git_dir) = git_dir {
            // A linked worktree reads info/exclude from the common git dir, not its own.
            let common = read_utf8(&sb_js::path::join(&[&git_dir, "commondir"]))
                .map(|text| sb_js::path::resolve(&[&git_dir, sb_js::trim(&text)], cwd))
                .unwrap_or(git_dir);
            return Ok(Some(GitExclude {
                exclude: sb_js::path::join(&[&common, "info", "exclude"]),
                prefix: sb_js::path::relative(&dir, root, cwd).replace(sb_js::path::SEP, "/"),
            }));
        }
        let parent = sb_js::path::dirname(&dir);
        if parent == dir {
            return Ok(None);
        }
        dir = parent;
    }
}

fn without_exclude_block(text: &str) -> String {
    let mut kept = Vec::new();
    let mut inside = false;
    for line in text.split('\n') {
        if line == EXCLUDE_BEGIN {
            inside = true;
        } else if inside {
            if line == EXCLUDE_END {
                inside = false;
            }
        } else {
            kept.push(line);
        }
    }
    kept.join("\n")
}

/// Ephemeral checks are kept out of git through info/exclude; committed checks never are.
/// Returns whether the file changed.
fn set_ephemeral_exclude(root: &str, on: bool) -> Result<bool, AcceptanceFilesError> {
    let Some(git) = git_exclude_for(root)? else {
        return Ok(false);
    };
    // No exclude file yet reads as an empty one.
    let text = read_utf8(&git.exclude).unwrap_or_default();
    let base = without_exclude_block(&text);
    let prefix = if git.prefix.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}/", re!(r"[*?[\\]", "g").replace(&git.prefix, "\\$&")?)
    };
    let next = if on {
        let gap = if base.is_empty() || base.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        format!(
            "{base}{gap}{EXCLUDE_BEGIN}\n{prefix}{ACCEPTANCE_DIR}/\n{prefix}{ACCEPTANCE_DIR}.meta\n{EXCLUDE_END}\n"
        )
    } else {
        base
    };
    if next == text {
        return Ok(false);
    }
    mkdirs(&sb_js::path::dirname(&git.exclude))?;
    write_file(&git.exclude, next.as_bytes()).map_err(|e| fs_error(&e, "open", &git.exclude))?;
    Ok(true)
}

/// Write the stored checks and the harness into the project: the system changing the set.
/// `Committed`: the caller commits them. `Ephemeral`: they are kept out of git before they exist,
/// and `remove_ephemeral` takes them away after the run.
pub fn materialize(
    project_root: &str,
    sources: &[AcceptanceSource],
    mode: AcceptanceMaterializeMode,
    harness: &AcceptanceHarness,
) -> Result<AcceptanceSyncResult, AcceptanceFilesError> {
    let root = unity_root(project_root)?;
    let files = acceptance_file_set(&root, sources, harness)?;
    set_ephemeral_exclude(&root, mode == AcceptanceMaterializeMode::Ephemeral)?;
    sync_acceptance(&root, &files, false)
}

/// Before every commit and every measurement: write the canonical bytes over any file that
/// differs, delete what is not stored, and say what was found. A missing file is tamper only for
/// committed checks. What outside the folder could answer for a check is tamper too, on every
/// restore until the worker removes it.
pub fn restore_acceptance(
    project_root: &str,
    sources: &[AcceptanceSource],
    mode: AcceptanceMaterializeMode,
    harness: &AcceptanceHarness,
) -> Result<AcceptanceSyncResult, AcceptanceFilesError> {
    let root = unity_root(project_root)?;
    let files = acceptance_file_set(&root, sources, harness)?;
    set_ephemeral_exclude(&root, mode == AcceptanceMaterializeMode::Ephemeral)?;
    let mut synced = sync_acceptance(&root, &files, mode == AcceptanceMaterializeMode::Committed)?;
    let foreign = scan_foreign_acceptance_namespace(&root)?;
    if !foreign.is_empty() {
        synced.tamper.extend(foreign);
        synced.tamper = unique(synced.tamper);
    }
    Ok(synced)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemovedEphemeral {
    pub removed: Vec<String>,
    pub exclude_cleared: bool,
}

/// Remove ephemeral checks and their exclude lines.
pub fn remove_ephemeral(project_root: &str) -> Result<RemovedEphemeral, AcceptanceFilesError> {
    let root = resolve_root(project_root);
    let mut removed = Vec::new();
    for rel in [ACCEPTANCE_DIR.to_owned(), format!("{ACCEPTANCE_DIR}.meta")] {
        let abs = abs_of(&root, &rel);
        if lstat_of(&abs).is_none() {
            continue;
        }
        rm_recursive(&abs)?;
        removed.push(rel);
    }
    Ok(RemovedEphemeral {
        removed,
        exclude_cleared: set_ephemeral_exclude(&root, false)?,
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::not_removed;

    #[test]
    fn a_refused_removal_is_worded_by_rm() {
        let said = |errno| {
            let error = not_removed(&std::io::Error::from_raw_os_error(errno), "/a/f");
            (error.code, error.message)
        };
        let pair = |code: &str, text: &str| (code.to_owned(), text.to_owned());
        assert_eq!(
            said(1),
            pair("EPERM", "EPERM, Operation not permitted: '/a/f'")
        );
        assert_eq!(
            said(13),
            pair("EACCES", "EACCES, Permission denied: '/a/f'")
        );
        assert_eq!(
            said(30),
            pair("", ", Unknown error: Read-only file system '/a/f'")
        );
    }
}
