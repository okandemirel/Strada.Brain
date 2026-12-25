//! `agents/tools/file-edit.ts`: replace one string of a file by another.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::ready;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_input::{
    require_non_empty_string, require_string, summarize_input,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::{Task, start};
use sb_security::security::path_guard::ValidatePathOptions;

use super::file_write::{git_internals, index_changes, manifest_refusal, write_inside_root};
use super::fsx;
use super::git_internals_guard::GIT_INTERNALS_ERROR;
use super::js::{self, fail, join, schema, truthy};

pub struct FileEditTool;

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static BEFORE_EDIT: RefCell<Option<Box<dyn FnOnce()>>> = RefCell::default();
}

/// Runs `then` once, after the next edit of this thread has passed its path checks and before it
/// reads the file, for tests: where a path can be swapped for a link after it was validated.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_before_edit(then: Box<dyn FnOnce()>) {
    BEFORE_EDIT.set(Some(then));
}

/// `content.indexOf(needle, from)`, for a needle that is not empty.
fn find(content: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    content
        .get(from..)?
        .windows(needle.len().max(1))
        .position(|window| window == needle)
        .map(|at| at + from)
}

/// `text.replace(/\r?\n/g, "\r\n")`.
fn to_crlf(text: &[u16]) -> Vec<u16> {
    let (cr, lf) = (u16::from(b'\r'), u16::from(b'\n'));
    let mut out = Vec::new();
    let mut previous = None;
    for &unit in text {
        if unit == lf && previous != Some(cr) {
            out.push(cr);
        }
        out.push(unit);
        previous = Some(unit);
    }
    out
}

/// One edit's strings.
struct Edit {
    rel_path: JsString,
    old: Vec<u16>,
    new: Vec<u16>,
    replace_all: bool,
}

/// What the body of an edit gave, and whether the file was written.
async fn edit(project: &str, full: &str, edit: Edit) -> (ToolExecutionResult, bool) {
    let Edit {
        rel_path,
        mut old,
        mut new,
        replace_all,
    } = edit;
    let text = |s: &str| JsString::from(s);
    let could_not = |code: &str, message: &str| {
        if code == "ENOENT" {
            return fail(join(&[
                &text("Error: file not found (path=\""),
                &rel_path,
                &text(&format!("\", fullPath=\"{full}\")")),
            ]));
        }
        fail(join(&[
            &text("Error: could not edit file (path=\""),
            &rel_path,
            &text(&format!("\", code={code}): {message}")),
        ]))
    };

    let content: Vec<u16> = match ready(fsx::read_utf8(full)).await {
        Ok(content) => content.encode_utf16().collect(),
        Err(error) if error.code == "ENOENT" => {
            // The file is not on disk at all: say so, and name the tool that creates files.
            let missing = join(&[
                &text("Error: file not found: "),
                &rel_path,
                &text(
                    " — there is nothing to edit. Create it with file_write first (parent directories are created automatically).",
                ),
            ]);
            return (fail(missing), false);
        }
        Err(error) => return (could_not(&error.code, &error.message), false),
    };

    // file_read shows a CRLF file's \r, but a model writes old_string with bare \n.
    // Match it against the file's own line endings, and give new_string the same.
    let mut matched_crlf = false;
    if find(&content, &old, 0).is_none()
        && old.contains(&u16::from(b'\n'))
        && find(&content, &[13, 10], 0).is_some()
    {
        let as_crlf = to_crlf(&old);
        if find(&content, &as_crlf, 0).is_some() {
            old = as_crlf;
            new = to_crlf(&new);
            matched_crlf = true;
        }
    }

    let Some(first) = find(&content, &old, 0) else {
        let head = JsString::from_units(old).slice(0, Some(80));
        let mut shown = Vec::new();
        for &unit in head.units() {
            if unit == u16::from(b'\n') {
                shown.extend([u16::from(b'\\'), u16::from(b'n')]);
            } else {
                shown.push(unit);
            }
        }
        let missed = join(&[
            &text("Error: old_string not found in "),
            &rel_path,
            &text(
                ". Make sure it matches exactly (including whitespace). First 80 chars of old_string: \"",
            ),
            &JsString::from_units(shown),
            &text("\""),
        ]);
        return (fail(missed), false);
    };

    if !replace_all && find(&content, &old, first + 1).is_some() {
        let many = join(&[
            &text("Error: old_string appears multiple times in "),
            &rel_path,
            &text(
                ". Provide more surrounding context to make it unique, or use replace_all: true.",
            ),
        ]);
        return (fail(many), false);
    }

    // Spliced by index, so `$` patterns in new_string are written as they are.
    let mut new_content = Vec::new();
    let mut count = 0;
    let mut kept = 0;
    let mut at = Some(first);
    while let Some(found) = at {
        new_content.extend_from_slice(content.get(kept..found).unwrap_or_default());
        new_content.extend_from_slice(&new);
        kept = found + old.len();
        count += 1;
        at = if replace_all {
            find(&content, &old, kept)
        } else {
            None
        };
    }
    new_content.extend_from_slice(content.get(kept..).unwrap_or_default());

    let written = String::from_utf16_lossy(&new_content);
    let before = String::from_utf16_lossy(&content);
    match manifest_refusal(project, full, Some(written.clone()), Some(before)).await {
        Ok(Some(refusal)) if !refusal.is_empty() => {
            return (fail(format!("Error: {refusal}").as_str()), false);
        }
        Ok(_) => {}
        Err(error) => {
            let code = error.code.as_deref().unwrap_or("unknown");
            return (could_not(code, &error.message), false);
        }
    }

    // The same contained write file_write uses (review TLS-12).
    if let Err(error) = write_inside_root(project, full, written, false).await {
        let code = error.code.as_deref().unwrap_or("unknown");
        return (could_not(code, &error.message), false);
    }

    let plural = if count > 1 { "s" } else { "" };
    let crlf = if matched_crlf {
        "; matched with the file's CRLF line endings, which new_string now uses too"
    } else {
        ""
    };
    let mut extra = Object::new();
    extra.insert("path", Value::String(rel_path.clone()));
    extra.insert("replacementCount", Value::Number(f64::from(count)));
    let original = JsString::from_units(content).slice(0, Some(500_000));
    extra.insert("originalContent", Value::String(original));
    let done = ToolExecutionResult {
        content: join(&[
            &text("File edited: "),
            &rel_path,
            &text(&format!(" ({count} replacement{plural} made{crlf})")),
        ]),
        is_error: None,
        metadata: Some(ToolResultMetadata {
            extra,
            ..ToolResultMetadata::default()
        }),
    };
    (done, true)
}

#[async_trait::async_trait(?Send)]
impl IToolBase for FileEditTool {
    fn name(&self) -> String {
        "file_edit".to_owned()
    }

    fn description(&self) -> String {
        "Edit a file by replacing a specific string with a new string. The old_string must match exactly (including whitespace and indentation). Always read the file first to get the exact content to replace.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"path":{"type":"string","description":"Relative path from project root"},"old_string":{"type":"string","description":"The exact string to find and replace (must be unique in the file)"},"new_string":{"type":"string","description":"The replacement string"},"replace_all":{"type":"boolean","description":"Replace all occurrences instead of just the first. Default: false"}},"required":["path","old_string","new_string"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(fail("Error: file editing is disabled in read-only mode"));
        }

        // Input context for error messages (truncated to first 200 chars)
        let preview = summarize_input(&input);

        // Explicit type + presence validation before any coercion.
        let shown = match require_non_empty_string(&input, "path", &preview) {
            Ok(value) => value,
            Err(error) => return Ok(error),
        };
        let old = match require_non_empty_string(&input, "old_string", &preview) {
            Ok(value) => value,
            Err(error) => return Ok(error),
        };
        let new = match require_string(&input, "new_string", &preview) {
            Ok(value) => value,
            Err(error) => return Ok(error),
        };
        let replace_all = truthy(input.get("replace_all"));

        if old == new {
            return Ok(fail(join(&[
                &JsString::from("Error: old_string and new_string are identical. Received input: "),
                &preview,
            ])));
        }

        let rel_path = shown.to_string_lossy();
        let project = context.project_path.as_str();
        let options = ValidatePathOptions {
            write: true,
            ..ValidatePathOptions::default()
        };
        let check = js::validate(project, &rel_path, options).await?;
        if !check.valid {
            return Ok(fail(join(&[
                &JsString::from(format!("Error: {} (path=\"", js::refusal(&check)).as_str()),
                &shown,
                &JsString::from("\")"),
            ])));
        }
        let full = check.full_path.as_str();
        if git_internals(project, full).await {
            return Ok(fail(GIT_INTERNALS_ERROR));
        }
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(then) = BEFORE_EDIT.take() {
            then();
        }

        let release = start(lock_path_for_edit(full.to_owned())).await;
        let asked = Edit {
            rel_path: shown,
            old: old.into_units(),
            new: new.into_units(),
            replace_all,
        };
        let (result, edited) = edit(project, full, asked).await;
        release.release();
        // After the lock, so the next edit of this file does not wait on the index.
        if edited {
            index_changes(project, vec![full.to_owned()]).await;
        }
        Ok(result)
    }
}

impl ITool for FileEditTool {}

thread_local! {
    /// One edit of a file at a time: the end of each path's queue, and which edit put it there.
    static EDIT_LOCKS: RefCell<HashMap<String, (u64, Task<()>)>> = RefCell::default();
    static EDITS: Cell<u64> = const { Cell::new(0) };
}

#[derive(Clone)]
struct Release {
    path: String,
    edit: u64,
    held: Task<()>,
}

impl Release {
    fn release(&self) {
        self.held.settle(());
        EDIT_LOCKS.with_borrow_mut(|locks| {
            if locks
                .get(&self.path)
                .is_some_and(|(edit, _)| *edit == self.edit)
            {
                locks.remove(&self.path);
            }
        });
    }
}

/// Parallel edits of one file each read it before either wrote, so the later write dropped the
/// earlier edit while both reported success (review TLS-12).
async fn lock_path_for_edit(full_path: String) -> Release {
    let previous = EDIT_LOCKS
        .with_borrow(|locks| locks.get(&full_path).map(|(_, tail)| tail.clone()))
        .unwrap_or_else(|| {
            let done = Task::pending();
            done.settle(());
            done
        });
    let edit = EDITS.get() + 1;
    EDITS.set(edit);
    let held: Task<()> = Task::pending();
    let (before, own) = (previous.clone(), held.clone());
    let tail = start(async move {
        before.await;
        own.await;
    });
    EDIT_LOCKS.with_borrow_mut(|locks| locks.insert(full_path.clone(), (edit, tail)));
    previous.await;
    Release {
        path: full_path,
        edit,
        held,
    }
}
