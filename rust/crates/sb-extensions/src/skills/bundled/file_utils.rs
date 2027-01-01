//! `skills/bundled/file-utils`: file statistics, large files and line search, confined to the
//! session's project.

use std::future::ready;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_js::number::{number_to_string, to_fixed};
use sb_js::{JsString, is_js_space, len16};
use sb_log::node_fs::named;
use sb_rt::start;

use super::common::{concat, fail, join_with, ok, rejected, string_input, tool_declaration};
use crate::error::SkillError;
use crate::skills::project_files::{
    MAX_SEARCH_PATTERN_LENGTH, ProjectFiles, ProjectPathResult, ProjectWalk, RegularFileRead,
    SearchableText, read_regular_file, resolve_project_path, search_lines_in_worker,
};

/// Largest file `file_stats` reads.
const MAX_STATS_FILE_BYTES: f64 = 16.0 * 1024.0 * 1024.0;
/// Largest single file `file_line_search` reads.
const MAX_SEARCH_FILE_BYTES: f64 = 1024.0 * 1024.0;
/// Total bytes `file_line_search` reads in one call.
const MAX_SEARCH_TOTAL_BYTES: u64 = 16 * 1024 * 1024;
/// How many skipped files a verdict names before it only counts the rest.
const MAX_NAMED_SKIPS: usize = 10;
const TRUNCATED_NOTE: &str =
    "\n\n[Scan limit reached — results may be incomplete; narrow the directory]";

#[derive(Clone)]
struct FileWithSize {
    path: String,
    size_bytes: u64,
}

/// Regular files of at least `min_size_bytes` under `dir`, by paths relative to `dir`.
async fn find_files_with_sizes(
    dir: String,
    min_size_bytes: f64,
) -> Result<(Vec<FileWithSize>, ProjectWalk), SkillError> {
    let mut walk = ProjectWalk::default();
    let mut results = Vec::new();
    let mut files = ProjectFiles::new(&dir, None);
    while let Some(file) = files.next(&mut walk).await? {
        // A file that vanished or cannot be read is skipped.
        if let Ok(st) = ready(std::fs::symlink_metadata(named(&file.full_path))).await
            && st.is_file()
            && st.len() as f64 >= min_size_bytes
        {
            results.push(FileWithSize {
                path: file.rel_path,
                size_bytes: st.len(),
            });
        }
    }
    Ok((results, walk))
}

#[derive(Clone)]
struct Searchable {
    files: Vec<SearchableText>,
    too_large: Vec<String>,
    unreadable: Vec<String>,
    walk: ProjectWalk,
}

/// The text of the files under `dir`, within the per-file and total byte budgets, and the files
/// left out.
async fn collect_searchable_text(dir: String) -> Result<Searchable, SkillError> {
    let mut out = Searchable {
        files: Vec::new(),
        too_large: Vec::new(),
        unreadable: Vec::new(),
        walk: ProjectWalk::default(),
    };
    let mut total_bytes = 0;
    let mut files = ProjectFiles::new(&dir, None);
    while let Some(file) = files.next(&mut out.walk).await? {
        match start(read_regular_file(file.full_path, MAX_SEARCH_FILE_BYTES)).await {
            RegularFileRead::TooLarge { .. } => out.too_large.push(file.rel_path),
            RegularFileRead::Text { text, size } => {
                if total_bytes + size > MAX_SEARCH_TOTAL_BYTES {
                    out.walk.truncated = true;
                    break;
                }
                total_bytes += size;
                out.files.push(SearchableText {
                    file: file.rel_path,
                    text,
                });
            }
            _ => out.unreadable.push(file.rel_path),
        }
    }
    Ok(out)
}

fn name_some(files: &[String]) -> String {
    let named = files
        .iter()
        .take(MAX_NAMED_SKIPS)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > MAX_NAMED_SKIPS {
        format!("{named} and {} more", files.len() - MAX_NAMED_SKIPS)
    } else {
        named
    }
}

fn format_bytes(bytes: f64) -> String {
    let fixed = |value: f64| to_fixed(value, 1).unwrap_or_default();
    if bytes < 1024.0 {
        format!("{} B", number_to_string(bytes))
    } else if bytes < 1024.0 * 1024.0 {
        format!("{} KB", fixed(bytes / 1024.0))
    } else if bytes < 1024.0 * 1024.0 * 1024.0 {
        format!("{} MB", fixed(bytes / (1024.0 * 1024.0)))
    } else {
        format!("{} GB", fixed(bytes / (1024.0 * 1024.0 * 1024.0)))
    }
}

/// The path argument resolved inside the project, or the result that refuses it.
async fn resolve(
    context: ToolContext,
    path: &JsString,
) -> Result<Result<String, ToolExecutionResult>, AppError> {
    let resolved = start(resolve_project_path(context, path.to_string_lossy()))
        .await
        .map_err(rejected)?;
    Ok(match resolved {
        ProjectPathResult::Ok { full_path } => Ok(full_path),
        ProjectPathResult::Refused { error } => Err(fail(format!("Error: {error}"))),
    })
}

struct FileStats;

#[async_trait::async_trait(?Send)]
impl IToolBase for FileStats {
    tool_declaration!(
        "file_stats",
        "Get file statistics: line count, word count, character count, and file size.",
        r#"{"type":"object","properties":{"path":{"type":"string","description":"Path to the file to analyze, relative to the project root (an absolute path must be inside the project)"}},"required":["path"]}"#
    );

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let file_path = string_input(&input, "path");
        if file_path.is_empty() {
            return Ok(fail("Error: path parameter is required."));
        }
        let full_path = match resolve(context, &file_path).await? {
            Ok(full_path) => full_path,
            Err(refused) => return Ok(refused),
        };

        let (content, size) =
            match start(read_regular_file(full_path.clone(), MAX_STATS_FILE_BYTES)).await {
                RegularFileRead::Error { message } => {
                    return Ok(fail(format!("Error: {message}")));
                }
                RegularFileRead::NotAFile => return Ok(fail("Error: path is not a file.")),
                RegularFileRead::TooLarge { size } => {
                    return Ok(fail(format!(
                        "Error: file is too large to analyze ({}; limit {}).",
                        format_bytes(size as f64),
                        format_bytes(MAX_STATS_FILE_BYTES)
                    )));
                }
                RegularFileRead::Text { text, size } => (text, size),
            };

        let line_count = content.split('\n').count();
        let word_count = content.split(is_js_space).filter(|w| !w.is_empty()).count();

        Ok(ok([
            format!("File: {full_path}"),
            format!("Lines: {line_count}"),
            format!("Words: {word_count}"),
            format!("Characters: {}", len16(&content)),
            format!("Size: {}", format_bytes(size as f64)),
        ]
        .join("\n")
        .as_str()))
    }
}

struct FileFindLarge;

#[async_trait::async_trait(?Send)]
impl IToolBase for FileFindLarge {
    tool_declaration!(
        "file_find_large",
        "Find files larger than a given threshold in a project directory. Returns up to 20 results sorted by size (largest first).",
        r#"{"type":"object","properties":{"directory":{"type":"string","description":"Root directory to search, relative to the project root (an absolute path must be inside the project)"},"minSizeKb":{"type":"number","description":"Minimum file size in KB (default: 1024 = 1MB)"}},"required":["directory"]}"#
    );

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let directory = string_input(&input, "directory");
        if directory.is_empty() {
            return Ok(fail("Error: directory parameter is required."));
        }
        let full_path = match resolve(context, &directory).await? {
            Ok(full_path) => full_path,
            Err(refused) => return Ok(refused),
        };

        let min_size_kb = match input.get("minSizeKb") {
            Some(Value::Number(n)) => *n,
            _ => 1024.0,
        };
        let min_size_bytes = min_size_kb * 1024.0;
        let max_results = 20;

        let (mut files, walk) = start(find_files_with_sizes(full_path, min_size_bytes))
            .await
            .map_err(rejected)?;
        let truncated_note = if walk.truncated { TRUNCATED_NOTE } else { "" };

        if files.is_empty() {
            return Ok(ok(format!(
                "No files larger than {} found.{truncated_note}",
                format_bytes(min_size_bytes)
            )
            .as_str()));
        }

        // Largest first; equal sizes keep the walk's order.
        files.sort_by_key(|f| std::cmp::Reverse(f.size_bytes));

        let lines: Vec<String> = files
            .iter()
            .take(max_results)
            .map(|f| format!("{:>10}  {}", format_bytes(f.size_bytes as f64), f.path))
            .collect();
        Ok(ok(format!(
            "Found {} file(s) larger than {}:\n{}{truncated_note}",
            files.len(),
            format_bytes(min_size_bytes),
            lines.join("\n")
        )
        .as_str()))
    }
}

/// `source` with each lone surrogate written as its escape, which matches the same: the worker
/// takes text, and U+FFFD in its place would match what was not asked for.
fn without_lone_surrogates(source: &JsString) -> String {
    let mut out = String::new();
    let mut backslashes = 0;
    for unit in char::decode_utf16(source.units().iter().copied()) {
        match unit {
            Ok(c) => {
                out.push(c);
                backslashes = if c == '\\' { backslashes + 1 } else { 0 };
            }
            Err(lone) => {
                // `\` before it is an identity escape of the same unit.
                if backslashes % 2 == 1 {
                    out.pop();
                }
                out.push_str(&format!("\\u{:04X}", lone.unpaired_surrogate()));
                backslashes = 0;
            }
        }
    }
    out
}

/// The message of a refused pattern with the pattern as it was given: the error's own text has
/// U+FFFD for a lone surrogate.
fn quoting_pattern(message: &str, pattern: &JsString) -> JsString {
    let lossy = pattern.to_string_lossy();
    match message.split_once(lossy.as_str()) {
        Some((before, after)) => concat(&[&before.into(), pattern, &after.into()]),
        None => message.into(),
    }
}

struct FileLineSearch;

#[async_trait::async_trait(?Send)]
impl IToolBase for FileLineSearch {
    tool_declaration!(
        "file_line_search",
        "Search for a regex pattern in files within a project directory. Returns matching file:line pairs (max 50 results).",
        r#"{"type":"object","properties":{"directory":{"type":"string","description":"Root directory to search, relative to the project root (an absolute path must be inside the project)"},"pattern":{"type":"string","description":"Regex pattern to search for"}},"required":["directory","pattern"]}"#
    );

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let directory = string_input(&input, "directory");
        if directory.is_empty() {
            return Ok(fail("Error: directory parameter is required."));
        }

        let pattern = string_input(&input, "pattern");
        if pattern.is_empty() {
            return Ok(fail("Error: pattern parameter is required."));
        }
        if pattern.len() > MAX_SEARCH_PATTERN_LENGTH {
            return Ok(fail(format!(
                "Error: pattern too long (max {MAX_SEARCH_PATTERN_LENGTH} characters)"
            )));
        }
        // Compiling is safe on this thread; only matching can run away.
        if let Err(e) = RegExp::new(pattern.units(), "") {
            return Ok(fail(concat(&[
                &"Error: Invalid regex: ".into(),
                &quoting_pattern(&e.message, &pattern),
            ])));
        }

        let full_path = match resolve(context, &directory).await? {
            Ok(full_path) => full_path,
            Err(refused) => return Ok(refused),
        };

        let max_results = 50;
        let searchable = start(collect_searchable_text(full_path))
            .await
            .map_err(rejected)?;
        let Searchable {
            files,
            too_large,
            unreadable,
            walk,
        } = searchable;
        let searched = files.len();
        let matches = match search_lines_in_worker(
            without_lone_surrogates(&pattern),
            files,
            f64::from(max_results),
            None,
        )
        .await
        {
            Ok(matches) => matches,
            Err(e) => return Ok(fail(format!("Error: search failed: {e}"))),
        };
        let Some(matches) = matches else {
            return Ok(fail(
                "Error: the pattern took too long to evaluate and was stopped; simplify the regex.",
            ));
        };

        let mut skipped = Vec::new();
        if !too_large.is_empty() {
            skipped.push(format!(
                "{} file(s) over {} were NOT searched: {}.",
                too_large.len(),
                format_bytes(MAX_SEARCH_FILE_BYTES),
                name_some(&too_large)
            ));
        }
        if !unreadable.is_empty() {
            skipped.push(format!(
                "{} file(s) could not be read and were NOT searched: {}.",
                unreadable.len(),
                name_some(&unreadable)
            ));
        }
        let mut notes: String = skipped.iter().map(|note| format!("\n\n[{note}]")).collect();
        if walk.truncated {
            notes.push_str(TRUNCATED_NOTE);
        }
        let notes = JsString::from(notes.as_str());
        let quoted =
            |before: &str, after: &str| concat(&[&before.into(), &pattern, &after.into(), &notes]);

        if matches.is_empty() {
            if searched == 0 && !skipped.is_empty() {
                return Ok(ok(quoted("No files were searched for pattern \"", "\".")));
            }
            return Ok(ok(quoted(
                "No matches found for pattern \"",
                &format!("\" in the {searched} file(s) searched."),
            )));
        }

        let lines: Vec<JsString> = matches
            .iter()
            .map(|m| concat(&[&format!("{}:{}: ", m.file, m.line).as_str().into(), &m.text]))
            .collect();
        let suffix = if matches.len() >= max_results as usize {
            format!("\n\n[Results limited to {max_results} matches]")
        } else {
            String::new()
        };
        Ok(ok(concat(&[
            &format!("Found {} match(es) for \"", matches.len())
                .as_str()
                .into(),
            &pattern,
            &"\":\n".into(),
            &join_with(&lines, "\n"),
            &suffix.as_str().into(),
            &notes,
        ])))
    }
}

impl ITool for FileStats {}
impl ITool for FileFindLarge {}
impl ITool for FileLineSearch {}

pub fn tools() -> Vec<Rc<dyn ITool>> {
    vec![
        Rc::new(FileStats),
        Rc::new(FileFindLarge),
        Rc::new(FileLineSearch),
    ]
}
