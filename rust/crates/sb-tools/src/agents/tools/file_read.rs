//! `agents/tools/file-read.ts`: a file's lines, numbered, from the project (vault first) or a
//! path the user named.

use std::cell::Cell;
use std::future::ready;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_input::integer_arg;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::vault::vault_interface::IVault;
use sb_js::json::{Object, Value};
use sb_js::number::{js_min, number_to_string, round};
use sb_js::{JsString, to_lower_case};
use sb_log::get_logger_safe;
use sb_log::logger::Meta;
use sb_retrieval::vault::path_policy::is_vault_inside_project;
use sb_rt::{Thrown, detach, start};
use sb_security::security::path_guard::{ValidatePathOptions, is_sensitive_path};
use sb_security::security::user_authorized_paths::{
    is_user_authorized_path, resolve_user_named_path,
};
use sb_security::vault::path_policy::canonical_vault_path;
use sb_values::common::constants::FILE_LIMITS;

use super::document_text::{RICH_DOCUMENT_EXTENSIONS, extract_document_text};
use super::fsx;
use super::js::{self, fail, join, ok, schema, string_member};
use super::nearby_names::{nearby_names, same_name_elsewhere};

/// Filesystem mtime can drift by sub-ms across stat calls on some hosts.
const VAULT_MTIME_TOLERANCE_MS: f64 = 1.0;
/// Upper bound on the symbol matches pulled when resolving a range read.
const VAULT_CHUNK_FETCH_LIMIT: f64 = 32.0;
/// Cap on a symbol name, against pathological inputs.
pub const MAX_SYMBOL_LEN: usize = 200;

thread_local! {
    // Process-wide, shared across sessions; all of them run on the one thread.
    static HITS: Cell<u64> = const { Cell::new(0) };
    static MISSES: Cell<u64> = const { Cell::new(0) };
    static STALE: Cell<u64> = const { Cell::new(0) };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaultFileReadStats {
    pub hits: u64,
    pub misses: u64,
    pub stale: u64,
}

pub fn get_vault_file_read_stats() -> VaultFileReadStats {
    VaultFileReadStats {
        hits: HITS.get(),
        misses: MISSES.get(),
        stale: STALE.get(),
    }
}

pub struct FileReadTool;

/// `lines.slice(start, end)` for numbers as JavaScript takes them.
fn slice_lines<T>(lines: &[T], start: f64, end: f64) -> &[T] {
    let length = lines.len() as f64;
    let at = |n: f64| {
        let n = if n.is_nan() { 0.0 } else { n.trunc() };
        let n = if n < 0.0 {
            (length + n).max(0.0)
        } else {
            n.min(length)
        };
        n as usize
    };
    let (start, end) = (at(start), at(end));
    lines.get(start..end.max(start)).unwrap_or_default()
}

/// Each line behind its number, `padStart(5)` and a bar.
fn numbered(lines: &[&str], first: f64) -> String {
    lines
        .iter()
        .enumerate()
        .map(|(i, line)| format!("{:>5} | {line}", number_to_string(first + i as f64)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Is the size gate meaningful for this file? Containers are judged on what comes out of them.
fn is_rich_document(file: &str) -> bool {
    let lower = to_lower_case(file);
    RICH_DOCUMENT_EXTENSIONS
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// `Error: file too large (…)`.
fn too_large(size: u64) -> String {
    format!(
        "Error: file too large ({}KB). Max: {}KB. Use offset/limit.",
        number_to_string(round(size as f64 / 1024.0)),
        number_to_string(FILE_LIMITS.max_file_size / 1024.0)
    )
}

/// What to add to a miss: the name it asked for, wherever that name actually is, before the
/// names beside where it looked.
async fn miss_help(project_root: String, full_path: String) -> String {
    let (root, asked) = (project_root, full_path.clone());
    let elsewhere = start(async move { same_name_elsewhere(&root, &asked, 3).await }).await;
    if elsewhere.is_empty() {
        start(async move { nearby_names(&full_path).await }).await
    } else {
        format!(" — that name is at: {}", elsewhere.join(", "))
    }
}

/// `String(error)` for a failed file call.
fn system_error(code: &str, message: &str) -> String {
    match code {
        "ERR_INVALID_ARG_VALUE" => format!("TypeError [{code}]: {message}"),
        "ERR_FS_FILE_TOO_LARGE" => format!("RangeError [{code}]: {message}"),
        _ => format!("Error: {message}"),
    }
}

/// A file the user named themselves: no vault lookup, no reindexing, no write path.
async fn read_authorized_file(file: String, offset: f64, limit: f64) -> ToolExecutionResult {
    let could_not = |why: String| fail(format!("Error: could not read {file}: {why}").as_str());
    let stats = match ready(fsx::stat(&file)).await {
        Ok(stats) => stats,
        Err(error) => return could_not(system_error(&error.code, &error.message)),
    };
    if !stats.is_file {
        return fail(format!("Error: {file} is not a file").as_str());
    }
    if !is_rich_document(&file) && stats.size as f64 > FILE_LIMITS.max_file_size {
        return fail(too_large(stats.size).as_str());
    }

    let raw = match ready(fsx::read(&file)).await {
        Ok(raw) => raw,
        Err(error) => return could_not(system_error(&error.code, &error.message)),
    };
    let text = match extract_document_text(&file, &raw) {
        Ok(Some(text)) => text,
        Ok(None) => {
            return fail(
                format!("Error: {file} is not a text document this tool can read").as_str(),
            );
        }
        Err(error) => return could_not(error.to_string()),
    };
    let lines: Vec<&str> = text.split('\n').collect();
    let selected = slice_lines(&lines, offset - 1.0, offset - 1.0 + limit);
    let total = lines.len();
    ok(format!(
        "File: {file} ({total} lines total, showing {}-{})\nRead on your authority: you named this path.\n\n{}",
        number_to_string(offset),
        number_to_string((offset + limit - 1.0).min(total as f64)),
        numbered(selected, offset)
    )
    .as_str())
}

/// What a range read of the vault asks for.
pub struct VaultRead {
    pub vault: Rc<dyn IVault>,
    pub vault_rel_path: String,
    pub abs_path: String,
    pub display_path: JsString,
    pub offset: Option<f64>,
    pub limit: Option<f64>,
    pub symbol: Option<JsString>,
}

/// Attempt to satisfy a read from the vault: `None` when it has no data for the file or the data
/// is stale.
pub async fn vault_file_read(read: VaultRead) -> Result<Option<ToolExecutionResult>, AppError> {
    let VaultRead {
        vault,
        vault_rel_path,
        abs_path,
        display_path,
        offset,
        limit,
        symbol,
    } = read;

    // An empty name asks for no symbol.
    let symbol = symbol.filter(|name| !name.is_empty());

    let files = vault.list_files()?;
    let Some(indexed) = files.into_iter().find(|f| f.path == vault_rel_path) else {
        return Ok(None);
    };

    // Staleness check: mtime or size drift → bail to disk.
    let Ok(disk) = ready(fsx::stat(&abs_path)).await else {
        return Ok(None);
    };
    if !disk.is_file {
        return Ok(None);
    }
    let mtime_delta = (disk.mtime_ms - indexed.mtime_ms).abs();
    if mtime_delta > VAULT_MTIME_TOLERANCE_MS || disk.size as f64 != indexed.size {
        STALE.set(STALE.get() + 1);
        return Ok(None);
    }

    // Resolve the desired [startLine, endLine] range.
    let mut wanted_start = offset.unwrap_or(1.0);
    let mut wanted_end = None;

    if let Some(symbol) = &symbol {
        let (asked, name) = (Rc::clone(&vault), symbol.to_string_lossy());
        let found = start(async move {
            match asked.find_symbols_by_name(&name, Some(VAULT_CHUNK_FETCH_LIMIT)) {
                Some(search) => Some(search.await),
                None => None,
            }
        });
        // A vault without the method is not awaited; one that fails falls back.
        let has_method = found.peek().is_none_or(|answer| answer.is_some());
        if has_method
            && let Some(Ok(matches)) = found.await
            && let Some(same) = matches.iter().find(|s| s.path == vault_rel_path)
        {
            wanted_start = same.start_line;
            wanted_end = Some(same.end_line);
        }
    }

    // Read from the vault, which may be FS-backed or API-backed.
    let (asked, rel) = (Rc::clone(&vault), vault_rel_path.clone());
    let Ok(content) = start(async move { asked.read_file(&rel).await }).await else {
        return Ok(None);
    };
    let lines: Vec<&str> = content.split('\n').collect();
    let total = lines.len();

    let wanted_end = wanted_end.unwrap_or_else(|| {
        let limit = limit.unwrap_or(FILE_LIMITS.max_lines);
        js_min(wanted_start + limit - 1.0, total as f64)
    });
    let selected = slice_lines(&lines, wanted_start - 1.0, wanted_end);
    let id = vault.id();

    let named = match &symbol {
        Some(symbol) => join(&[
            &JsString::from(", symbol=\""),
            symbol,
            &JsString::from("\""),
        ]),
        None => JsString::from(""),
    };
    let text = |s: String| JsString::from(s.as_str());
    let content = join(&[
        &JsString::from("File: "),
        &display_path,
        &text(format!(
            " (vault-cached, {total} lines total, showing {}-{}",
            number_to_string(wanted_start),
            number_to_string(js_min(wanted_end, total as f64))
        )),
        &named,
        &text(format!(
            ", source=vault:{id})\n{}",
            numbered(selected, wanted_start)
        )),
    ]);

    // Counted here, where the vault actually answered, for every caller.
    HITS.set(HITS.get() + 1);
    let mut extra = Object::new();
    extra.insert("source", Value::String(text(format!("vault:{id}"))));
    Ok(Some(ToolExecutionResult {
        content,
        is_error: None,
        metadata: Some(ToolResultMetadata {
            execution_time_ms: Some(0.0),
            extra,
            ..ToolResultMetadata::default()
        }),
    }))
}

/// Vault-relative (POSIX) form of an absolute path, both sides canonical.
pub fn to_vault_relative(vault: &dyn IVault, abs_path: &str) -> String {
    js::relative(
        &canonical_vault_path(&vault.root_path()),
        &canonical_vault_path(abs_path),
    )
    .replace('\\', "/")
}

/// Fire-and-forget reindex when a file drifts from the vault snapshot.
fn schedule_reindex_if_stale(
    vault: &Rc<dyn IVault>,
    abs_path: &str,
    mtime_ms: f64,
    size: u64,
) -> Result<(), AppError> {
    let rel = to_vault_relative(vault.as_ref(), abs_path);
    let files = vault.list_files()?;
    let Some(indexed) = files.into_iter().find(|f| f.path == rel) else {
        return Ok(());
    };
    let mtime_delta = (indexed.mtime_ms - mtime_ms).abs();
    if mtime_delta <= VAULT_MTIME_TOLERANCE_MS && indexed.size == size as f64 {
        return Ok(());
    }
    schedule_reindex(vault, rel);
    Ok(())
}

fn schedule_reindex(vault: &Rc<dyn IVault>, vault_rel_path: String) {
    let Some(reindex) = vault.reindex_file(vault_rel_path.clone()) else {
        return;
    };
    let reindexed = start(reindex);
    let id = vault.id();
    detach("vault reindex", async move {
        if let Err(error) = reindexed.await {
            let meta: Meta = [
                ("path", vault_rel_path),
                ("vaultId", id.to_string()),
                ("error", error.message),
            ]
            .into_iter()
            .collect();
            get_logger_safe()
                .warn("[vault] reindex failed", Some(meta))
                .map_err(|e| Thrown(e.to_string()))?;
        }
        Ok(())
    });
}

#[async_trait::async_trait(?Send)]
impl IToolBase for FileReadTool {
    fn name(&self) -> String {
        "file_read".to_owned()
    }

    fn description(&self) -> String {
        format!(
            "Read the contents of a file. Returns the file content with line numbers. Reads files in the Unity project, and ALSO any file the user named by path in their own message — a design document on their desktop, for example — so you never need to ask them to move or convert one you were given. Documents are decoded to text automatically ({}); do not assume a format is unreadable without trying. Use this to understand existing code before making changes. For code/symbol lookup, prefer `vault_search` or `vault_graph_explore`. Only use `file_read` when you need exact byte-level content or the file is not yet indexed in the vault. When a Codebase Memory Vault is active, this tool serves from the vault cache whenever possible.",
            RICH_DOCUMENT_EXTENSIONS.join(", ")
        )
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"path":{"type":"string","description":"Relative path from the project root (e.g., 'Assets/Scripts/PlayerController.cs')"},"offset":{"type":"number","description":"Starting line number (1-based). Optional."},"limit":{"type":"number","description":"Maximum number of lines to return. Default: 2000."},"symbol":{"type":"string","description":"Optional symbol name (class / method / function). When provided with an active vault, the vault resolves the line range instead of a numeric offset/limit."}},"required":["path"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let shown = string_member(&input, "path", "")?;
        let rel_path = shown.to_string_lossy();
        let offset_provided = js::defined(&input, "offset");
        let limit_provided = js::defined(&input, "limit");
        let symbol = match input.get("symbol") {
            // sec-M3: capped up-front so a pathological input never reaches the vault.
            Some(Value::String(s)) if s.len() > MAX_SYMBOL_LEN => {
                return Ok(fail(
                    format!("Error: 'symbol' exceeds {MAX_SYMBOL_LEN} characters").as_str(),
                ));
            }
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        };
        let offset_arg = match integer_arg(&input, "offset") {
            Ok(value) => value,
            Err(error) => return Ok(fail(error.as_str())),
        };
        let limit_arg = match integer_arg(&input, "limit") {
            Ok(value) => value,
            Err(error) => return Ok(fail(error.as_str())),
        };
        let offset = offset_arg.unwrap_or(1.0).max(1.0);
        let limit = limit_arg
            .unwrap_or(FILE_LIMITS.max_lines)
            .clamp(1.0, FILE_LIMITS.max_lines);

        if shown.is_empty() {
            return Ok(fail("Error: 'path' is required"));
        }
        let project = context.project_path.as_str();

        let check = js::validate(project, &rel_path, ValidatePathOptions::default()).await?;
        if !check.valid {
            // One exception, and only for reads: a file the user named in their own
            // message.
            if is_user_authorized_path(&rel_path, context.user_authorized_paths.as_deref()) {
                // Naming a path relaxes confinement only; the sensitive-file
                // blocklist holds regardless of who named it, checked against the
                // real path so a symlink cannot hide the name.
                let named = resolve_user_named_path(&rel_path);
                let real = ready(fsx::real_path(&named))
                    .await
                    .unwrap_or_else(|_| named.clone());
                if is_sensitive_path(&named).map_err(js::js_error)?
                    || is_sensitive_path(&real).map_err(js::js_error)?
                {
                    return Ok(fail(
                        "Error: Access to sensitive files is not permitted (the path was named in your message, but the sensitive-file blocklist is not relaxed by naming a path)",
                    ));
                }
                return Ok(start(read_authorized_file(named, offset, limit)).await);
            }
            // The same help the ENOENT path gives. A reader is told a path with no
            // parent directory is a file that is not there.
            let missing = check.error.as_deref() == Some("Parent directory does not exist");
            let message = if missing {
                format!("file not found: {rel_path}")
            } else {
                check
                    .error
                    .clone()
                    .unwrap_or_else(|| "path rejected".to_owned())
            };
            let help = if message.starts_with("file not found") {
                let full = js::resolve(&[project, &rel_path]);
                start(miss_help(project.to_owned(), full)).await
            } else {
                String::new()
            };
            return Ok(fail(format!("Error: {message}{help}").as_str()));
        }

        // ── Vault-first read path ────────────────────────────────────────────
        if let Some(registry) = &context.vault_registry {
            let vault = registry
                .resolve_vault_for_path(check.full_path.clone(), Some(project.to_owned()))?;
            // sec-H2: even if a vault owns the resolved path, the read stays
            // confined to the session's projectPath.
            if let Some(vault) = vault.filter(|v| is_vault_inside_project(&v.root_path(), project))
            {
                let read = VaultRead {
                    vault_rel_path: to_vault_relative(vault.as_ref(), &check.full_path),
                    vault,
                    abs_path: check.full_path.clone(),
                    display_path: shown.clone(),
                    offset: offset_provided.then_some(offset),
                    limit: limit_provided.then_some(limit),
                    symbol,
                };
                if let Some(result) = start(vault_file_read(read)).await? {
                    return Ok(result);
                }
            }
        }

        // ── Fallback: disk read (unchanged behaviour) ────────────────────────
        let full = check.full_path.as_str();
        let could_not = || Ok(fail("Error: could not read file"));
        let stats = match ready(fsx::stat(full)).await {
            Ok(stats) => stats,
            Err(error) if error.code == "ENOENT" => {
                return Ok(not_found(project, full, &shown).await);
            }
            Err(_) => return could_not(),
        };
        if !stats.is_file {
            return Ok(fail("Error: target is not a file"));
        }
        if !is_rich_document(full) && stats.size as f64 > FILE_LIMITS.max_file_size {
            return Ok(fail(too_large(stats.size).as_str()));
        }

        let raw = match ready(fsx::read(full)).await {
            Ok(raw) => raw,
            Err(error) if error.code == "ENOENT" => {
                return Ok(not_found(project, full, &shown).await);
            }
            Err(_) => return could_not(),
        };
        let content = match extract_document_text(full, &raw) {
            Ok(Some(content)) => content,
            Ok(None) => {
                return Ok(fail(join(&[
                    &JsString::from("Error: "),
                    &shown,
                    &JsString::from(" is not a text document this tool can read"),
                ])));
            }
            Err(_) => return could_not(),
        };
        let lines: Vec<&str> = content.split('\n').collect();
        let total = lines.len();
        let selected = slice_lines(&lines, offset - 1.0, offset - 1.0 + limit);

        let result = join(&[
            &JsString::from("File: "),
            &shown,
            &JsString::from(
                format!(
                    " ({total} lines total, showing {}-{})\n{}",
                    number_to_string(offset),
                    number_to_string((offset + limit - 1.0).min(total as f64)),
                    numbered(selected, offset)
                )
                .as_str(),
            ),
        ]);

        // Count disk path + fire-and-forget reindex if vault is out of sync.
        if let Some(registry) = &context.vault_registry {
            MISSES.set(MISSES.get() + 1);
            let scheduled = registry
                .resolve_vault_for_path(full.to_owned(), Some(project.to_owned()))
                .and_then(|vault| match vault {
                    Some(vault) => {
                        schedule_reindex_if_stale(&vault, full, stats.mtime_ms, stats.size)
                    }
                    None => Ok(()),
                });
            if scheduled.is_err() {
                return could_not();
            }
        }

        Ok(ok(result))
    }
}

async fn not_found(project: &str, full: &str, shown: &JsString) -> ToolExecutionResult {
    let help = start(miss_help(project.to_owned(), full.to_owned())).await;
    fail(join(&[
        &JsString::from("Error: file not found: "),
        shown,
        &JsString::from(help.as_str()),
    ]))
}

impl ITool for FileReadTool {}
