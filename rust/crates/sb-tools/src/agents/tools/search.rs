//! `agents/tools/search.ts`: glob_search, grep_search and list_directory.

use std::cmp::Ordering;
use std::future::ready;
use std::path::Path;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::dir::Kind;
use sb_js::glob::{Glob, Ignore, glob};
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_js::number::{number_to_string, round};
use sb_js::{JsError, JsString, locale_compare, path, to_lower_case};
use sb_retrieval::rag::file_pattern::{FilePatternError, escapes_glob_root, glob_pattern_problem};
use sb_rt::start;
use sb_security::security::path_guard::ValidatePathOptions;

use super::fsx;
use super::js::{self, fail, join, ok, schema, string_member};
use super::nearby_names::nearby_names;
use super::regex_line_matcher::WorkerLineMatcher;
use crate::error::Error;

/// Reject glob patterns that could escape the project directory: a fast, readable refusal for
/// the pattern as written. Containment is enforced on what glob walks and returns.
pub fn is_safe_glob_pattern(pattern: &str) -> bool {
    !escapes_glob_root(pattern)
}

/// Does `candidate` (absolute or relative to `root`) resolve outside `root`?
fn is_outside_root(root: &str, candidate: &str) -> bool {
    let rel = js::relative(root, &js::resolve(&[root, candidate]));
    rel == ".."
        || rel.starts_with(&format!("..{}", std::path::MAIN_SEPARATOR))
        || path::is_absolute(&rel)
}

/// Glob confined to the project root: directories outside it are never walked, and a match
/// outside it is never returned.
pub async fn glob_inside_project(
    pattern: &str,
    project_path: &str,
) -> Result<Vec<String>, JsError> {
    let root = js::resolve(&[project_path]);
    let outside = |full: &str| is_outside_root(&root, full);
    let mut options = Glob::new(Path::new(project_path));
    options.nodir = true;
    options.max_depth = Some(20);
    options.ignore = Ignore::Paths(&outside);
    let matches = ready(glob(&[pattern], &options)).await?;
    Ok(matches
        .into_iter()
        .filter(|found| !is_outside_root(&root, found))
        .map(|found| to_reported_path(&found, std::path::MAIN_SEPARATOR))
        .collect())
}

/// A project-relative match as the search tools report it: with forward slashes. Only the
/// separator of `separator` is rewritten: on POSIX a backslash is part of a file name.
pub fn to_reported_path(found: &str, separator: char) -> String {
    if separator == '/' {
        return found.to_owned();
    }
    found.replace(separator, "/")
}

const MAX_RESULTS: usize = 50;
const MAX_CONTENT_RESULTS: usize = 20;
const MAX_REGEX_LENGTH: usize = 500;
/// 1MB per file for grep.
const MAX_GREP_FILE_SIZE: u64 = 1024 * 1024;
/// Time one file's matching may take.
const GREP_FILE_MATCH_TIMEOUT_MS: f64 = 2_000.0;
const SEARCHABLE_EXTENSIONS: [&str; 16] = [
    ".cs", ".shader", ".compute", ".hlsl", ".cginc", ".json", ".xml", ".yaml", ".yml", ".txt",
    ".md", ".asmdef", ".asmref", ".asset", ".prefab", ".unity",
];
/// How many skipped files a verdict names before it only counts the rest.
const MAX_NAMED_SKIPS: usize = 10;

fn name_some(files: &[String]) -> String {
    let named = files[..files.len().min(MAX_NAMED_SKIPS)].join(", ");
    if files.len() > MAX_NAMED_SKIPS {
        format!("{named} and {} more", files.len() - MAX_NAMED_SKIPS)
    } else {
        named
    }
}

/// What `globPatternProblem` throws, under its own name.
fn pattern_error(error: FilePatternError) -> AppError {
    match error {
        FilePatternError::Js(error) => js::js_error(error),
        FilePatternError::Refused(message) => AppError::new(message),
    }
}

/// Glob-based file search.
pub struct GlobSearchTool;

#[async_trait::async_trait(?Send)]
impl IToolBase for GlobSearchTool {
    fn name(&self) -> String {
        "glob_search".to_owned()
    }

    fn description(&self) -> String {
        "Find files by name pattern in the Unity project. Returns matching file paths. Use patterns like '**/*.cs', 'Assets/Modules/**/*.cs'.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"pattern":{"type":"string","description":"Glob pattern (e.g., '**/*.cs', 'Assets/**/ModuleConfig.cs', '**/I*.cs' for interfaces)"}},"required":["pattern"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let shown = string_member(&input, "pattern", "")?;
        if shown.is_empty() {
            return Ok(fail("Error: 'pattern' is required"));
        }
        let pattern = shown.to_string_lossy();

        if !is_safe_glob_pattern(&pattern) {
            return Ok(fail(
                "Error: pattern must not contain '..' or absolute paths",
            ));
        }
        // glob matches it with backtracking RegExps on this thread.
        let problem =
            glob_pattern_problem(shown.units(), Some("pattern")).map_err(pattern_error)?;
        if let Some(problem) = problem {
            return Ok(fail(format!("Error: {problem}").as_str()));
        }

        let found = {
            let (pattern, project) = (pattern.clone(), context.project_path.clone());
            start(async move {
                glob_inside_project(&pattern, &project)
                    .await
                    .map_err(|_| ())
            })
        };
        let Ok(matches) = found.await else {
            return Ok(fail("Error: search failed"));
        };

        if matches.is_empty() {
            return Ok(ok(join(&[
                &JsString::from("No files found matching pattern: "),
                &shown,
            ])));
        }
        let result = matches[..matches.len().min(MAX_RESULTS)].join("\n");
        let suffix = if matches.len() > MAX_RESULTS {
            format!("\n\n... and {} more files", matches.len() - MAX_RESULTS)
        } else {
            String::new()
        };

        Ok(ok(join(&[
            &JsString::from(format!("Found {} file(s) matching '", matches.len()).as_str()),
            &shown,
            &JsString::from(format!("':\n{result}{suffix}").as_str()),
        ])))
    }
}

impl ITool for GlobSearchTool {}

/// Content search (grep-like).
pub struct GrepSearchTool {
    match_timeout_ms: f64,
}

impl GrepSearchTool {
    pub fn new(match_timeout_ms: Option<f64>) -> Self {
        Self {
            match_timeout_ms: match_timeout_ms.unwrap_or(GREP_FILE_MATCH_TIMEOUT_MS),
        }
    }
}

impl Default for GrepSearchTool {
    fn default() -> Self {
        Self::new(None)
    }
}

/// What a search was asked.
struct Asked {
    pattern: JsString,
    file_pattern: JsString,
    project_path: String,
    timeout_ms: f64,
}

/// Why the body of a search stopped: the outer `catch` words every one alike.
struct Failed;

async fn scan(asked: &Asked, matcher: &WorkerLineMatcher) -> Result<ToolExecutionResult, Failed> {
    let (pattern, project) = (
        asked.file_pattern.to_string_lossy(),
        asked.project_path.clone(),
    );
    let files = start(async move {
        glob_inside_project(&pattern, &project)
            .await
            .map_err(|_| ())
    })
    .await
    .map_err(|()| Failed)?;

    let mut results: Vec<String> = Vec::new();
    // Where the scan stopped and how far it got is said in the result.
    let mut files_scanned = 0;
    let mut cap_reached = false;
    let mut stopped_mid_file = false;
    // Files dropped without being searched are counted or named.
    let mut skipped_by_extension = 0;
    let mut too_large = Vec::new();
    let mut refused = Vec::new();
    let mut unreadable = Vec::new();

    for (file_index, file) in files.iter().enumerate() {
        let extension = to_lower_case(path::extname(file));
        if !SEARCHABLE_EXTENSIONS.contains(&extension.as_str()) {
            skipped_by_extension += 1;
            continue;
        }

        // Validate each file path to prevent directory traversal
        let check = js::validate(&asked.project_path, file, ValidatePathOptions::default())
            .await
            .map_err(|_| Failed)?;
        if !check.valid {
            refused.push(file.clone());
            continue;
        }

        let Ok(stats) = ready(fsx::stat(&check.full_path)).await else {
            unreadable.push(file.clone());
            continue;
        };
        if stats.size > MAX_GREP_FILE_SIZE {
            too_large.push(file.clone());
            continue;
        }
        let Ok(content) = ready(fsx::read_utf8(&check.full_path)).await else {
            unreadable.push(file.clone());
            continue;
        };
        files_scanned += 1;

        let matched = match matcher
            .find(content, MAX_CONTENT_RESULTS - results.len())
            .await
        {
            Ok(matched) => matched,
            Err(Error::RegexTimeout(_)) => {
                return Ok(fail(
                    format!(
                        "Error: the regex was stopped after running {}s on {file} without finishing ({} match(es) found before it). Nested or overlapping quantifiers such as (a+)+ or (\\w+\\s?)* can take exponential time on long lines; simplify the pattern and retry.",
                        number_to_string(asked.timeout_ms / 1000.0),
                        results.len()
                    )
                    .as_str(),
                ));
            }
            Err(Error::RegexWorker(_) | Error::Document(_)) => return Err(Failed),
        };
        for (i, line) in &matched.hits {
            results.push(format!("{file}:{}: {}", i + 1, sb_js::trim(line)));
        }
        if results.len() >= MAX_CONTENT_RESULTS {
            // The cap only makes the count non-exhaustive when something
            // was left unscanned: lines below the last hit, or files after it.
            let last_hit = matched.hits.last().map_or(0, |(i, _)| *i);
            stopped_mid_file = last_hit + 1 < matched.line_count;
            cap_reached = stopped_mid_file || file_index + 1 < files.len();
            break;
        }
    }

    let searchable = SEARCHABLE_EXTENSIONS.join(", ");
    let mut notes: Vec<JsString> = Vec::new();
    if skipped_by_extension > 0 {
        notes.push(join(&[
            &JsString::from(
                format!(
                    "{skipped_by_extension} of {} file(s) matching '",
                    files.len()
                )
                .as_str(),
            ),
            &asked.file_pattern,
            &JsString::from(
                format!("' were NOT searched: their extension is outside the searchable set ({searchable}).")
                    .as_str(),
            ),
        ]));
    }
    let note = |text: String| JsString::from(text.as_str());
    if !too_large.is_empty() {
        notes.push(note(format!(
            "{} file(s) over the {}MB grep limit were NOT searched: {}.",
            too_large.len(),
            MAX_GREP_FILE_SIZE / (1024 * 1024),
            name_some(&too_large)
        )));
    }
    if !unreadable.is_empty() {
        notes.push(note(format!(
            "{} file(s) could not be read and were NOT searched: {}.",
            unreadable.len(),
            name_some(&unreadable)
        )));
    }
    if !refused.is_empty() {
        notes.push(note(format!(
            "{} file(s) were NOT searched because the path guard refused them: {}.",
            refused.len(),
            name_some(&refused)
        )));
    }

    if results.is_empty() {
        if files_scanned == 0 && !notes.is_empty() {
            return Ok(ok(join(&[
                &JsString::from("No files were searched for pattern: "),
                &asked.pattern,
                &JsString::from(" — "),
                &js::join_with(&notes, " "),
            ])));
        }
        let mut content = join(&[
            &JsString::from("No matches found for pattern: "),
            &asked.pattern,
            &note(format!(" in the {files_scanned} file(s) searched.")),
        ]);
        for skipped in &notes {
            content.push_str("\n");
            content.push(skipped);
        }
        return Ok(ok(content));
    }

    let cap_note = if cap_reached {
        let mid = if stopped_mid_file { ", mid-file" } else { "" };
        format!(
            " (limit reached — scanning stopped after {files_scanned} of {} files{mid}; narrow file_pattern or the regex to see the rest)",
            files.len()
        )
    } else {
        String::new()
    };

    let mut content = note(format!(
        "Found {} match(es){cap_note}:\n{}",
        results.len(),
        results.join("\n")
    ));
    for skipped in &notes {
        content.push_str("\n(");
        content.push(skipped);
        content.push_str(")");
    }
    Ok(ok(content))
}

#[async_trait::async_trait(?Send)]
impl IToolBase for GrepSearchTool {
    fn name(&self) -> String {
        "grep_search".to_owned()
    }

    fn description(&self) -> String {
        "Search for text or regex patterns within files in the Unity project. Returns matching lines with file paths and line numbers. Use this to find class definitions, method usages, DI registrations, etc.".to_owned()
    }

    fn input_schema(&self) -> Object {
        let searchable = SEARCHABLE_EXTENSIONS.join(", ");
        schema(&format!(
            r#"{{"type":"object","properties":{{"pattern":{{"type":"string","description":"Text or regex pattern to search for (e.g., 'class PlayerSystem', 'Register<I', 'EventBus.Publish')"}},"file_pattern":{{"type":"string","description":"Optional glob pattern to filter which files to search (e.g., '**/*.cs'). Default: '**/*'. Only text source/asset files are opened ({searchable}); files with other extensions are counted and reported as not searched."}},"case_sensitive":{{"type":"boolean","description":"Whether the search is case-sensitive. Default: true."}}}},"required":["pattern"]}}"#
        ))
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let pattern = string_member(&input, "pattern", "")?;
        let file_pattern = string_member(&input, "file_pattern", "**/*")?;
        let case_sensitive = !matches!(input.get("case_sensitive"), Some(Value::Bool(false)));

        if pattern.is_empty() {
            return Ok(fail("Error: 'pattern' is required"));
        }
        if pattern.len() > MAX_REGEX_LENGTH {
            return Ok(fail("Error: pattern too long (max 500 characters)"));
        }
        if !is_safe_glob_pattern(&file_pattern.to_string_lossy()) {
            return Ok(fail(
                "Error: file_pattern must not contain '..' or absolute paths",
            ));
        }
        // glob matches it with backtracking RegExps on this thread.
        let issue = glob_pattern_problem(file_pattern.units(), None).map_err(pattern_error)?;
        if let Some(issue) = issue {
            return Ok(fail(format!("Error: {issue}").as_str()));
        }

        let flags = if case_sensitive { "g" } else { "gi" };
        let Ok(regex) = RegExp::new(pattern.units(), flags) else {
            return Ok(fail("Error: invalid regex pattern"));
        };

        // Matching runs off the main thread under a per-file time limit.
        let matcher = WorkerLineMatcher::new(regex.source(), flags, self.match_timeout_ms);
        let asked = Asked {
            pattern,
            file_pattern,
            project_path: context.project_path,
            timeout_ms: self.match_timeout_ms,
        };
        let outcome = scan(&asked, &matcher).await;
        matcher.close().await;
        Ok(outcome.unwrap_or_else(|Failed| fail("Error: search failed")))
    }
}

impl ITool for GrepSearchTool {}

/// Lists a directory's contents.
pub struct ListDirectoryTool;

#[async_trait::async_trait(?Send)]
impl IToolBase for ListDirectoryTool {
    fn name(&self) -> String {
        "list_directory".to_owned()
    }

    fn description(&self) -> String {
        "List the contents of a directory in the Unity project. Shows files and subdirectories with their types and sizes.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"path":{"type":"string","description":"Relative directory path from project root. Default: '.' (project root)"}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let shown = string_member(&input, "path", ".")?;
        let rel_path = shown.to_string_lossy();

        let check = js::validate(
            &context.project_path,
            &rel_path,
            ValidatePathOptions::default(),
        )
        .await?;
        if !check.valid {
            return Ok(fail(format!("Error: {}", js::refusal(&check)).as_str()));
        }

        let mut entries = match ready(fsx::read_dir(&check.full_path)).await {
            Ok(entries) => entries,
            Err(error) if error.code == "ENOENT" => {
                // file_read answers a miss with the names beside it; listing a
                // directory is the same question.
                let missing = check.full_path.clone();
                let near = start(async move { nearby_names(&missing).await }).await;
                return Ok(fail(join(&[
                    &JsString::from("Error: directory not found: "),
                    &shown,
                    &JsString::from(near.as_str()),
                ])));
            }
            Err(_) => return Ok(fail("Error: could not list directory")),
        };

        entries.sort_by(
            |a, b| match (a.kind == Kind::Directory, b.kind == Kind::Directory) {
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                _ => locale_compare(&a.name, &b.name),
            },
        );

        let mut lines = Vec::new();
        for entry in &entries {
            if entry.kind == Kind::Directory {
                lines.push(format!("  [DIR]  {}/", entry.name));
                continue;
            }
            let full = js::resolve(&[&check.full_path, &entry.name]);
            match ready(fsx::stat(&full)).await {
                Ok(stats) => {
                    let size_kb = number_to_string(round(stats.size as f64 / 1024.0));
                    lines.push(format!("  [FILE] {} ({size_kb}KB)", entry.name));
                }
                Err(_) => lines.push(format!("  [FILE] {}", entry.name)),
            }
        }

        if lines.is_empty() {
            return Ok(ok("Directory is empty."));
        }

        Ok(ok(join(&[
            &JsString::from("Contents of '"),
            &shown,
            &JsString::from(format!("' ({} items):\n{}", entries.len(), lines.join("\n")).as_str()),
        ])))
    }
}

impl ITool for ListDirectoryTool {}
