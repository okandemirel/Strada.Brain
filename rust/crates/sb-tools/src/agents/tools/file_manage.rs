//! `agents/tools/file-manage.ts`: file_delete, file_rename and file_delete_directory.

use std::collections::HashSet;
use std::fs;
use std::future::{Future, ready};
use std::pin::Pin;
use std::rc::Rc;

use sb_codeintel::agents::tools::unity::meta_file_utils::{meta_path_for, should_generate_meta};
use sb_codeintel::intelligence::unity_guid_resolver::check_safe_to_delete;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_js::{JsString, path};
use sb_rt::common::rename::{FsError, system_rename};
use sb_rt::start;
use sb_security::security::framework_package_path::is_project_manifest;
use sb_security::security::path_guard::ValidatePathOptions;

use super::file_write::{git_internals, index_changes, manifest_refusal};
use super::fsx;
use super::git_internals_guard::GIT_INTERNALS_ERROR;
use super::js::{self, fail, join, schema, string_member, trimmed};

const WRITE: ValidatePathOptions = ValidatePathOptions {
    allow_missing_parents: false,
    write: true,
};

/// Is `rel` a path strictly below the root it was made from?
fn below(rel: &str) -> bool {
    !rel.is_empty()
        && rel != ".."
        && !rel.starts_with(&format!("..{}", std::path::MAIN_SEPARATOR))
        && !path::is_absolute(rel)
}

/// The project-relative form of a path validatePath already accepted; the full path when no
/// spelling of the root holds it.
async fn to_project_relative(project_path: String, full_path: String) -> String {
    let mut roots = vec![js::resolve(&[&project_path])];
    if let Ok(real) = ready(fsx::real_path(&project_path)).await {
        roots.push(real);
    }
    roots
        .iter()
        .map(|root| js::relative(root, &full_path))
        .find(|rel| below(rel))
        .unwrap_or(full_path)
}

fn with_metadata(content: JsString, is_error: bool, extra: Object) -> ToolExecutionResult {
    ToolExecutionResult {
        content,
        is_error: is_error.then_some(true),
        metadata: Some(ToolResultMetadata {
            extra,
            ..ToolResultMetadata::default()
        }),
    }
}

// ─── file_delete ──────────────────────────────────────────────────────────────

pub struct FileDeleteTool;

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static SAFETY_CHECK_FAILS: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Makes the asset-reference check of this thread throw `message`, for tests; `None` undoes it.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_safety_check_failure(message: Option<&str>) {
    SAFETY_CHECK_FAILS.set(message.map(str::to_owned));
}

#[async_trait::async_trait(?Send)]
impl IToolBase for FileDeleteTool {
    fn name(&self) -> String {
        "file_delete".to_owned()
    }

    fn description(&self) -> String {
        "Delete a file from the Unity project. Only single files can be deleted (not directories). Deletion is blocked when the asset-reference (GUID) check finds referrers or cannot finish; pass force: true to delete without that check. Use with caution — this operation cannot be undone.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"path":{"type":"string","description":"Relative path from project root to the file to delete."},"force":{"type":"boolean","description":"Delete without running the asset-reference (GUID) check. Use only when the check cannot complete (e.g. an unreadable directory) and you accept that references to this asset were never verified. The result says the check was skipped."}},"required":["path"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(fail("Error: file deletion is disabled in read-only mode"));
        }

        let shown = trimmed(&string_member(&input, "path", "")?);
        if shown.is_empty() {
            return Ok(fail("Error: 'path' is required"));
        }
        let rel_path = shown.to_string_lossy();
        let project = context.project_path.as_str();

        let check = js::validate(project, &rel_path, WRITE).await?;
        if !check.valid {
            return Ok(fail(format!("Error: {}", js::refusal(&check)).as_str()));
        }
        let full = check.full_path.as_str();
        if git_internals(project, full).await {
            return Ok(fail(GIT_INTERNALS_ERROR));
        }
        if let Some(refusal) = manifest_refusal(project, full, None, None).await?
            && !refusal.is_empty()
        {
            return Ok(fail(format!("Error: {refusal}").as_str()));
        }

        // GUID safety check, on the same normalised project-relative path the delete
        // uses; one that could not run says so. `force` is the caller's explicit
        // "proceed without the check", and a skipped check is never reported as passed.
        let force = matches!(input.get("force"), Some(Value::Bool(true)));
        let mut check_note = String::new();
        if force {
            check_note = "\nAsset-reference (GUID) check SKIPPED on request (force: true): references to this asset were never scanned, so nothing here says the delete was safe.".to_owned();
        } else {
            let (root, target) = (project.to_owned(), full.to_owned());
            let check_rel = start(to_project_relative(root.clone(), target)).await;
            let safety = start(async move {
                check_safe_to_delete(&root, &check_rel)
                    .await
                    .map(Rc::new)
                    .map_err(|e| e.message)
            })
            .await;
            #[cfg(any(test, feature = "test-hooks"))]
            let safety = match SAFETY_CHECK_FAILS.with_borrow(Clone::clone) {
                Some(message) => Err(message),
                None => safety,
            };
            match safety {
                Ok(safety) => {
                    if !safety.safe
                        && let Some(warning) = safety.warning.as_ref().filter(|w| !w.is_empty())
                    {
                        let mut extra = Object::new();
                        let guid = safety.guid.as_ref().map_or(Value::Undefined, |guid| {
                            Value::String(JsString::from(guid.as_str()))
                        });
                        extra.insert("guid", guid);
                        extra.insert(
                            "referenceCount",
                            Value::Number(safety.references.len() as f64),
                        );
                        let said = format!(
                            "{warning}\nPass force: true to delete without the asset-reference check."
                        );
                        return Ok(with_metadata(JsString::from(said.as_str()), true, extra));
                    }
                    if safety.guid.as_ref().is_some_and(|g| !g.is_empty()) {
                        // The check reads only Unity's text asset types.
                        let roots: Vec<String> = safety
                            .scanned_roots
                            .iter()
                            .map(|r| format!("{r}/"))
                            .collect();
                        check_note = format!(
                            "\nAsset-reference (GUID) check: no reference found in {} Unity text asset types under {}; scripts and binary files were not searched.",
                            safety.scanned_file_types.len(),
                            roots.join(", ")
                        );
                    }
                }
                Err(message) => {
                    return Ok(fail(join(&[
                        &JsString::from("Error: the asset-reference safety check for "),
                        &shown,
                        &JsString::from(
                            format!(" could not run ({message}); not deleting on an unverified verdict. Pass force: true to delete without the check.")
                                .as_str(),
                        ),
                    ])));
                }
            }
        }

        if let Err(error) = ready(fsx::unlink(full)).await {
            return Ok(fail(match error.code.as_str() {
                "ENOENT" => "Error: file not found",
                "EPERM" | "EISDIR" => {
                    "Error: target is not a file. Use file_delete_directory for directories."
                }
                _ => "Error: could not delete file",
            }));
        }

        // Also delete the companion .meta file if it exists
        if should_generate_meta(full, project) {
            // .meta may not exist — non-fatal
            let _ = ready(fsx::unlink(&meta_path_for(full))).await;
        }
        index_changes(project, vec![full.to_owned()]).await;

        let mut extra = Object::new();
        extra.insert("path", Value::String(shown.clone()));
        extra.insert("guidCheckSkipped", Value::Bool(force));
        Ok(with_metadata(
            join(&[
                &JsString::from("Deleted: "),
                &shown,
                &JsString::from(check_note.as_str()),
            ]),
            false,
            extra,
        ))
    }
}

impl ITool for FileDeleteTool {}

// ─── file_rename ──────────────────────────────────────────────────────────────

pub struct FileRenameTool;

/// What a failed step of the move is told.
fn rename_failure(error: &FsError) -> ToolExecutionResult {
    match error.code.as_str() {
        "ENOENT" => fail("Error: source file not found"),
        "ENOTDIR" | "EISDIR" => fail("Error: source is not a file"),
        _ => fail(format!("Error: could not rename file — {}", error.message).as_str()),
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for FileRenameTool {
    fn name(&self) -> String {
        "file_rename".to_owned()
    }

    fn description(&self) -> String {
        "Rename or move a file within the Unity project (not a directory). Can move files between directories; missing parent directories are created. An existing destination is only replaced with overwrite: true.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"old_path":{"type":"string","description":"Current relative path from project root."},"new_path":{"type":"string","description":"New relative path from project root (the full file path, not a directory)."},"overwrite":{"type":"boolean","description":"Replace new_path if a file already exists there. Default: false."}},"required":["old_path","new_path"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(fail("Error: file renaming is disabled in read-only mode"));
        }

        let old_shown = trimmed(&string_member(&input, "old_path", "")?);
        let new_shown = trimmed(&string_member(&input, "new_path", "")?);
        if old_shown.is_empty() {
            return Ok(fail("Error: 'old_path' is required"));
        }
        if new_shown.is_empty() {
            return Ok(fail("Error: 'new_path' is required"));
        }
        let project = context.project_path.as_str();

        let old_check = js::validate(project, &old_shown.to_string_lossy(), WRITE).await?;
        if !old_check.valid {
            return Ok(fail(
                format!("Error (old_path): {}", js::refusal(&old_check)).as_str(),
            ));
        }
        // The rename TARGET may point into a directory that does not exist yet.
        let options = ValidatePathOptions {
            allow_missing_parents: true,
            write: true,
        };
        let new_check = js::validate(project, &new_shown.to_string_lossy(), options).await?;
        if !new_check.valid {
            return Ok(fail(
                format!("Error (new_path): {}", js::refusal(&new_check)).as_str(),
            ));
        }
        let (old, new) = (old_check.full_path.as_str(), new_check.full_path.as_str());
        if git_internals(project, old).await || git_internals(project, new).await {
            return Ok(fail(GIT_INTERNALS_ERROR));
        }

        // A missing source, a directory, and an existing destination are each named
        // before anything moves (review TLS-16).
        let said = |before: &str, shown: &JsString, after: &str| {
            fail(join(&[
                &JsString::from(before),
                shown,
                &JsString::from(after),
            ]))
        };
        let Ok(source) = ready(fsx::stat(old)).await else {
            return Ok(said("Error: source file not found: ", &old_shown, ""));
        };
        if source.is_dir {
            return Ok(said(
                "Error: ",
                &old_shown,
                " is a directory — file_rename moves one file at a time",
            ));
        }
        let existing = ready(fsx::stat(new)).await.ok();
        // Same file (a case-only rename on a case-insensitive disk) is not a clash.
        let same_file = existing.is_some_and(|e| e.ino == source.ino && e.dev == source.dev);
        if existing.is_some_and(|e| e.is_dir) {
            return Ok(said(
                "Error: ",
                &new_shown,
                " is an existing directory — give the destination file's full path",
            ));
        }
        if existing.is_some()
            && !same_file
            && !matches!(input.get("overwrite"), Some(Value::Bool(true)))
        {
            return Ok(said(
                "Error: ",
                &new_shown,
                " already exists — pass overwrite: true to replace it",
            ));
        }
        // Moving the manifest away drops its Strada lines; moving a file onto it
        // brings its own.
        let mut refusal = manifest_refusal(project, old, None, None).await?;
        if refusal.is_none() && is_project_manifest(project, new).map_err(js::js_error)? {
            let moved = ready(fsx::read_utf8(old)).await.ok();
            refusal = manifest_refusal(project, new, moved, None).await?;
        }
        if let Some(refusal) = refusal.filter(|r| !r.is_empty()) {
            return Ok(fail(format!("Error: {refusal}").as_str()));
        }

        let parent = path::dirname(new);
        if let Err(error) = ready(fsx::make_dirs(&parent)).await {
            return Ok(rename_failure(&error));
        }
        // Re-derived after mkdir: the parent must still be inside the project.
        let (real_parent, real_root) =
            ready((fsx::real_path(&parent), fsx::real_path(project))).await;
        let (real_parent, real_root) = match (real_parent, real_root) {
            (Ok(parent), Ok(root)) => (parent, root),
            (Err(error), _) | (_, Err(error)) => return Ok(rename_failure(&error)),
        };
        if real_parent != real_root
            && !real_parent.starts_with(&format!("{real_root}{}", std::path::MAIN_SEPARATOR))
        {
            return Ok(fail(
                "Error (new_path): destination directory resolves outside the project",
            ));
        }
        if let Err(error) = ready(system_rename(old, new)).await {
            return Ok(rename_failure(&error));
        }

        // The companion .meta follows only while the file stays a Unity asset.
        let mut meta_note = "";
        if should_generate_meta(old, project) {
            if should_generate_meta(new, project) {
                // .meta may not exist — non-fatal
                let _ = ready(system_rename(&meta_path_for(old), &meta_path_for(new))).await;
            } else {
                meta_note = " (its .meta was left in place: the destination is outside Assets)";
            }
        }
        index_changes(project, vec![old.to_owned(), new.to_owned()]).await;

        let mut extra = Object::new();
        extra.insert("oldPath", Value::String(old_shown.clone()));
        extra.insert("newPath", Value::String(new_shown.clone()));
        Ok(with_metadata(
            join(&[
                &JsString::from("Renamed: "),
                &old_shown,
                &JsString::from(" → "),
                &new_shown,
                &JsString::from(meta_note),
            ]),
            false,
            extra,
        ))
    }
}

impl ITool for FileRenameTool {}

// ─── file_delete_directory ────────────────────────────────────────────────────

/// Files a commit never publishes and a person never authored, anchored to the project root:
/// Unity's own output, Unity Recorder's, and this system's state.
const SYSTEM_OUTPUT_DIR: &str = r"^(?:Recordings|Logs|Temp|obj|Build|Builds|\.strada)(?:[\\/]|$)";

/// Ordinary directories: a low cap, because this guard exists for a person's files.
const DELETE_DIR_LIMIT: usize = 50;
/// The system's own output: a capture folder holds more frames than that.
const SYSTEM_OUTPUT_DELETE_LIMIT: usize = 2000;

pub fn is_system_output_directory(rel_path: &str) -> bool {
    let units: Vec<u16> = rel_path.encode_utf16().collect();
    RegExp::from_str(SYSTEM_OUTPUT_DIR, "i").is_ok_and(|mut re| re.test(&units))
}

/// The walk of [`count_files`].
#[derive(Default)]
struct Walk {
    visited: HashSet<String>,
    found: Vec<String>,
}

/// Counts files under `dir`, stopping as soon as the count reaches `stop_at`; each one counted
/// is kept.
fn count_files(
    dir: String,
    stop_at: usize,
    count: usize,
    walk: Rc<std::cell::RefCell<Walk>>,
) -> Pin<Box<dyn Future<Output = Result<usize, FsError>>>> {
    Box::pin(async move {
        // Symlink cycle guard
        if !walk.borrow_mut().visited.insert(js::resolve(&[&dir])) {
            return Ok(count);
        }

        let entries = ready(fsx::read_dir(&dir)).await?;
        let mut total = count;
        for entry in entries {
            if total >= stop_at {
                return Ok(total);
            }
            let child = path::join(&[&dir, &entry.name]);
            if entry.kind == sb_js::dir::Kind::Directory {
                let below = count_files(child, stop_at, total, Rc::clone(&walk));
                total = stacker::maybe_grow(64 * 1024, 2 * 1024 * 1024, || start(below)).await?;
            } else {
                walk.borrow_mut().found.push(child);
                total += 1;
            }
        }
        Ok(total)
    })
}

pub struct FileDeleteDirectoryTool;

#[async_trait::async_trait(?Send)]
impl IToolBase for FileDeleteDirectoryTool {
    fn name(&self) -> String {
        "file_delete_directory".to_owned()
    }

    fn description(&self) -> String {
        "Delete a directory and all its contents from the Unity project. USE WITH EXTREME CAUTION — this recursively deletes all files and subdirectories. The directory must contain fewer than 50 files as a safety limit.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"path":{"type":"string","description":"Relative path from project root to the directory to delete."}},"required":["path"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(fail(
                "Error: directory deletion is disabled in read-only mode",
            ));
        }

        let shown = trimmed(&string_member(&input, "path", "")?);
        if shown.is_empty() {
            return Ok(fail("Error: 'path' is required"));
        }
        let rel_path = shown.to_string_lossy();

        // Block deleting project root
        if rel_path == "." || rel_path == "/" {
            return Ok(fail("Error: cannot delete the project root"));
        }
        let project = context.project_path.as_str();

        let check = js::validate(project, &rel_path, WRITE).await?;
        if !check.valid {
            return Ok(fail(format!("Error: {}", js::refusal(&check)).as_str()));
        }
        let full = check.full_path.as_str();

        // Every decision is made on the RESOLVED target, never on the raw input.
        // An absolute answer is the project root itself.
        let target = start(to_project_relative(project.to_owned(), full.to_owned())).await;
        if path::is_absolute(&target) {
            return Ok(fail("Error: cannot delete the project root"));
        }
        if git_internals(project, full).await {
            return Ok(fail(GIT_INTERNALS_ERROR));
        }

        let failed = |code: &str| {
            Ok(fail(if code == "ENOENT" {
                "Error: directory not found"
            } else {
                "Error: could not delete directory"
            }))
        };
        let stats = match ready(fsx::stat(full)).await {
            Ok(stats) => stats,
            Err(error) => return failed(&error.code),
        };
        if !stats.is_dir {
            return Ok(fail(
                "Error: target is not a directory. Use file_delete for files.",
            ));
        }

        // The cap is higher for a directory that holds the SYSTEM'S OWN output. The
        // counter stops one past the limit that applies.
        let limit = if is_system_output_directory(&target) {
            SYSTEM_OUTPUT_DELETE_LIMIT
        } else {
            DELETE_DIR_LIMIT
        };
        let walk = Rc::default();
        let counted = start(count_files(full.to_owned(), limit + 1, 0, Rc::clone(&walk))).await;
        let file_count = match counted {
            Ok(file_count) => file_count,
            Err(error) => return failed(&error.code),
        };
        if file_count > limit {
            return Ok(fail(
                format!("Error: directory contains more than {limit} files (limit: {limit}). Delete files individually or increase the safety limit.")
                    .as_str(),
            ));
        }

        if let Err(error) = ready(fs::remove_dir_all(sb_log::node_fs::named(full))).await {
            return failed(if error.kind() == std::io::ErrorKind::NotFound {
                "ENOENT"
            } else {
                ""
            });
        }
        let files = std::mem::take(&mut walk.borrow_mut().found);
        index_changes(project, files).await;

        let mut extra = Object::new();
        extra.insert("path", Value::String(shown.clone()));
        extra.insert("fileCount", Value::Number(file_count as f64));
        Ok(with_metadata(
            join(&[
                &JsString::from("Deleted directory: "),
                &shown,
                &JsString::from(format!(" ({file_count} files removed)").as_str()),
            ]),
            false,
            extra,
        ))
    }
}

impl ITool for FileDeleteDirectoryTool {}
