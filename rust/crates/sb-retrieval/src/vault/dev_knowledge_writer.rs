//! `vault/dev-knowledge-writer.ts`: the notes the living vault is given. The
//! `DevKnowledgeNoteWriter` interface is in `sb-contracts`.

use std::future::ready;
use std::rc::Rc;

use hashlink::LinkedHashSet;
use sb_contracts::LocalFuture;
use sb_contracts::vault::vault_interface::{DevKnowledgeNoteWriter, IVault, VaultKind};
use sb_js::json::Value;
use sb_js::{JsError, JsString};
use sb_log::Meta;
use sb_log::secret_patterns::redact_secrets_js;
use sb_rt::start;
use sb_security::security::prompt_injection::sanitize_prompt_injection;

use super::hash::xxhash64_hex;
use super::vault_registry::VaultRegistry;
use super::write_hook::DebugLog;

const MAX_GOAL_CHARS: i64 = 500;
const MAX_REASON_CHARS: i64 = 500;
const MAX_FILES: usize = 20;
const MAX_ERRORS: usize = 3;
const MAX_SLUG_LEN: usize = 60;

fn js(text: &str) -> JsString {
    JsString::from(text)
}

/// Filesystem-safe, lowercase, hyphenated slug.
pub fn slugify(text: &JsString) -> String {
    let lower = sb_js::to_lower_case(&text.to_string_lossy());
    let mut slug = String::new();
    let mut gap = false;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if gap && !slug.is_empty() {
                slug.push('-');
            }
            gap = false;
            slug.push(c);
        } else {
            gap = true;
        }
    }
    slug.truncate(MAX_SLUG_LEN);
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "task".to_owned()
    } else {
        slug.to_owned()
    }
}

/// Short, stable id suffix for filename dedup keying.
fn short_id(seed: &JsString) -> String {
    let mut hex = xxhash64_hex(seed.to_string_lossy().as_bytes());
    hex.truncate(8);
    hex
}

#[derive(Clone, Debug, Default)]
pub struct CompletionNoteInput {
    pub goal: JsString,
    pub success: bool,
    /// The outcome reason or blocking cause.
    pub reason: Option<JsString>,
    pub task_run_id: Option<JsString>,
    pub files_touched: Vec<JsString>,
    pub iterations_used: f64,
    pub mutations_since_verify: f64,
    pub error_count: f64,
    pub error_history: Vec<JsString>,
    /// ISO timestamp; absent: now.
    pub iso_date: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompletionNote {
    pub rel_path: String,
    pub content: JsString,
}

fn concat(parts: &[&JsString]) -> JsString {
    let mut out = JsString::new();
    for part in parts {
        out.push(part);
    }
    out
}

fn cap(text: &JsString, max: i64) -> JsString {
    if text.len() as i64 > max {
        concat(&[&text.slice(0, Some(max)), &js("\u{2026}")])
    } else {
        text.clone()
    }
}

fn trim(text: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(text.units()).to_vec())
}

/// Secrets redacted, cut, then prompt-injection sanitized.
fn note_text(text: &JsString, max: i64) -> Result<JsString, JsError> {
    sanitize_prompt_injection(cap(&redact_secrets_js(&trim(text))?, max))
}

/// `replace(/\s+/g, ' ')`.
fn collapse_spaces(text: &JsString) -> JsString {
    let mut out = Vec::new();
    let mut in_space = false;
    for &unit in text.units() {
        let space = sb_js::trim_units(&[unit]).is_empty();
        if !space {
            out.push(unit);
        } else if !in_space {
            out.push(u16::from(b' '));
        }
        in_space = space;
    }
    JsString::from_units(out)
}

fn bullet_list(items: &[JsString]) -> JsString {
    if items.is_empty() {
        return js("- (none)");
    }
    let mut out = JsString::new();
    for (i, item) in items.iter().enumerate() {
        out.push_str(if i == 0 { "- " } else { "\n- " });
        out.push(item);
    }
    out
}

/// The task-completion note, every free-text field redacted and sanitized. Fails where the
/// given `iso_date` is no time (`Invalid time value`).
pub fn compose_completion_note(input: &CompletionNoteInput) -> Result<CompletionNote, JsError> {
    let iso = match &input.iso_date {
        Some(iso) => iso.clone(),
        None => js(&sb_js::date::to_iso_string(sb_rt::date_now()).unwrap_or_default()),
    };
    let goal = note_text(&input.goal, MAX_GOAL_CHARS)?;
    let reason = match input.reason.as_ref().filter(|r| !r.is_empty()) {
        Some(reason) => note_text(reason, MAX_REASON_CHARS)?,
        None => JsString::new(),
    };
    let mut title = cap(&trim(&collapse_spaces(&goal)), 80);
    if title.is_empty() {
        title = js("Task");
    }
    let outcome = js(if input.success { "success" } else { "failure" });

    let files = input
        .files_touched
        .iter()
        .take(MAX_FILES)
        .map(|f| sanitize_prompt_injection(redact_secrets_js(f)?))
        .collect::<Result<Vec<_>, _>>()?;
    let skipped = input.error_history.len().saturating_sub(MAX_ERRORS);
    let errors = input
        .error_history
        .iter()
        .skip(skipped)
        .map(|e| note_text(e, 200))
        .collect::<Result<Vec<_>, _>>()?;

    let learning = match (input.success, reason.is_empty()) {
        (true, false) => concat(&[&js("Approach that worked: "), &cap(&reason, 200)]),
        (true, true) => js("Completed successfully."),
        (false, false) => concat(&[&js("Blocked by: "), &cap(&reason, 200)]),
        (false, true) => js("Blocked by: unknown reason"),
    };

    // Quoted, inner quotes stripped, so a goal cannot break the YAML.
    let fm_title = trim(&JsString::from_units(
        title
            .units()
            .iter()
            .map(|&u| {
                if u == u16::from(b'"') || u == u16::from(b'\n') {
                    u16::from(b' ')
                } else {
                    u
                }
            })
            .collect(),
    ));

    let status = js(if input.success { "Completed" } else { "Failed" });
    let outcome_line = if reason.is_empty() {
        status
    } else {
        concat(&[&status, &js(" \u{2014} "), &reason])
    };
    let steps = js(&format!(
        "{} steps; mutations={}; errors={}",
        sb_js::number::number_to_string(input.iterations_used),
        sb_js::number::number_to_string(input.mutations_since_verify),
        sb_js::number::number_to_string(input.error_count),
    ));
    let unknown = js("unknown");
    let lines = [
        js("---"),
        concat(&[&js("title: \""), &fm_title, &js("\"")]),
        concat(&[&js("date: "), &iso]),
        concat(&[&js("outcome: "), &outcome]),
        concat(&[
            &js("taskRunId: "),
            input.task_run_id.as_ref().unwrap_or(&unknown),
        ]),
        js("---"),
        js(""),
        js("## Goal"),
        if goal.is_empty() { js("(empty)") } else { goal },
        js(""),
        js("## Outcome"),
        outcome_line,
        js(""),
        js("## Files Touched"),
        bullet_list(&files),
        js(""),
        js("## Tools / Steps"),
        steps,
        js(""),
        js("## Errors / Recovery"),
        bullet_list(&errors),
        js(""),
        js("## Key Learning"),
        learning,
        js(""),
    ];
    let mut content = JsString::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            content.push_str("\n");
        }
        content.push(line);
    }

    let seed = match input.task_run_id.as_ref().filter(|id| !id.is_empty()) {
        Some(id) => id.clone(),
        None => concat(&[&iso, &js(":"), &title]),
    };
    let run_suffix = short_id(&seed);
    let at = sb_js::date::time_clip(sb_js::date::parse(&iso.to_string_lossy()));
    let Some(mut bucket) = sb_js::date::to_iso_string(at) else {
        return Err(JsError {
            kind: sb_js::ErrorKind::RangeError,
            message: "Invalid time value".to_owned(),
        });
    };
    bucket.truncate(10);
    let rel_path = format!("knowledge/{bucket}/{}-{run_suffix}.md", slugify(&title));
    Ok(CompletionNote { rel_path, content })
}

/// A step of the task's trajectory.
#[derive(Clone, Debug)]
pub struct CompletionTrajectoryStep {
    pub tool_name: String,
    pub input: Option<Value>,
}

#[derive(Clone, Debug, Default)]
pub struct CompletionTaskState {
    pub iterations_used: f64,
    pub mutations_since_verify: f64,
    pub error_history: Vec<JsString>,
}

const FILE_MUTATION_TOOLS: [&str; 7] = [
    "Edit",
    "Write",
    "MultiEdit",
    "file_edit",
    "file_write",
    "file_delete",
    "file_rename",
];

/// The files the mutation tools among the steps touched.
pub fn derive_files_touched(steps: &[CompletionTrajectoryStep]) -> Vec<JsString> {
    let mut out: LinkedHashSet<JsString> = LinkedHashSet::new();
    for step in steps {
        if !FILE_MUTATION_TOOLS
            .iter()
            .any(|t| t.eq_ignore_ascii_case(&step.tool_name))
        {
            continue;
        }
        let Some(Value::Object(input)) = &step.input else {
            continue;
        };
        for key in ["file_path", "path", "filePath", "filename"] {
            if let Some(Value::String(v)) = input.get(key)
                && !v.is_empty()
            {
                if !out.contains(v) {
                    out.insert(v.clone());
                }
                break;
            }
        }
    }
    out.into_iter().collect()
}

#[derive(Clone)]
pub struct CompletionWriteParams {
    pub goal: JsString,
    pub success: bool,
    pub reason: Option<JsString>,
    pub task_run_id: Option<JsString>,
    pub state: CompletionTaskState,
    pub steps: Vec<CompletionTrajectoryStep>,
    pub error_count: f64,
    pub logger: Option<DebugLog>,
}

fn debug(logger: Option<&DebugLog>, message: &str, rel_path: Option<&str>, error: String) {
    if let Some(debug) = logger {
        let mut meta = Meta::new();
        if let Some(rel_path) = rel_path {
            meta.insert("relPath", rel_path);
        }
        meta.insert("error", error);
        debug(message, meta);
    }
}

/// The completion write-back: fired, never awaited, never failing. Trivial chat writes nothing.
pub fn fire_dev_knowledge_completion_note(
    writer: Option<Rc<dyn DevKnowledgeNoteWriter>>,
    params: CompletionWriteParams,
) {
    let Some(writer) = writer else { return };
    drop(start(async move {
        let files_touched = derive_files_touched(&params.steps);
        if !(params.state.iterations_used > 0.0 || !files_touched.is_empty()) {
            return;
        }
        let composed = compose_completion_note(&CompletionNoteInput {
            goal: params.goal,
            success: params.success,
            reason: params.reason,
            task_run_id: params.task_run_id,
            files_touched,
            iterations_used: params.state.iterations_used,
            mutations_since_verify: params.state.mutations_since_verify,
            error_count: params.error_count,
            error_history: params.state.error_history,
            iso_date: None,
        });
        match composed {
            Ok(note) => {
                start(async move {
                    writer.write_note(&note.rel_path, &note.content).await;
                })
                .await;
            }
            Err(error) => debug(
                params.logger.as_ref(),
                "[dev-knowledge] completion note failed",
                None,
                error.message,
            ),
        }
    }));
}

/// The writer over the registry: the vault of kind `knowledge` writes the note and reindexes it.
pub struct DevKnowledgeNoteWriterImpl {
    registry: VaultRegistry,
    logger: Option<DebugLog>,
}

impl DevKnowledgeNoteWriterImpl {
    pub fn new(registry: VaultRegistry, logger: Option<DebugLog>) -> Self {
        Self { registry, logger }
    }

    fn resolve_knowledge_vault(&self) -> Option<Rc<dyn IVault>> {
        self.registry
            .registered()
            .into_iter()
            .find(|v| v.kind() == VaultKind::Knowledge)
    }
}

impl DevKnowledgeNoteWriter for DevKnowledgeNoteWriterImpl {
    fn write_note<'a>(&'a self, rel_path: &'a str, content: &'a JsString) -> LocalFuture<'a, bool> {
        let Some(vault) = self.resolve_knowledge_vault() else {
            return Box::pin(ready(false));
        };
        if vault.write_file(rel_path, content).is_none() {
            return Box::pin(ready(false));
        }
        let logger = self.logger.clone();
        let (path, content) = (rel_path.to_owned(), content.clone());
        // An async function runs to its first `await` at the call.
        let written = {
            let (vault, path) = (vault.clone(), path.clone());
            start(async move {
                match vault.write_file(&path, &content) {
                    Some(written) => written.await,
                    None => Ok(()),
                }
            })
        };
        Box::pin(async move {
            if let Err(error) = written.await {
                debug(
                    logger.as_ref(),
                    "[dev-knowledge] note write failed",
                    Some(&path),
                    error.message,
                );
                return false;
            }
            // The note is on disk either way, so a failed reindex is not a failed write.
            if vault.reindex_file(&path).is_some() {
                let reindexed = {
                    let (vault, path) = (vault.clone(), path.clone());
                    start(async move {
                        match vault.reindex_file(&path) {
                            Some(reindexed) => reindexed.await.map(|_| ()),
                            None => Ok(()),
                        }
                    })
                };
                if let Err(error) = reindexed.await {
                    debug(
                        logger.as_ref(),
                        "[dev-knowledge] note written but not reindexed",
                        Some(&path),
                        error.message,
                    );
                }
            }
            true
        })
    }
}
