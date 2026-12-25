//! `agents/tools/rag-index.ts`: lets the model trigger indexing.
//!
//! THE INDEX IS SHARED; A LEASE IS NOT. A lease run indexes the checkout its owner file names,
//! whole or file by file, with that checkout's content under that checkout's paths.

use std::future::ready;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::rag::rag_interface::{
    IRAGPipeline, RAG_INDEXABLE_EXTENSIONS, is_rag_indexable_file,
};
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_fixed};
use sb_js::{JsString, path};
use sb_rt::start;
use sb_security::security::path_guard::{
    ValidatePathOptions, lease_owner_root_of, project_relative_target,
};

use super::fsx;
use super::js::{self, fail, join, ok, schema, trimmed};

/// Appended to what the tool reports in a workspace lease, so the run knows which tree it
/// indexed.
const LEASE_NOTE: &str = " (indexed from the project this workspace lease was copied from, not from the lease: the code index is shared and holds that project's files, so this lease's own edits become searchable when the lease publishes them into that project, which updates the index)";

pub struct RAGIndexTool {
    rag: Rc<dyn IRAGPipeline>,
}

impl RAGIndexTool {
    pub fn new(rag: Rc<dyn IRAGPipeline>) -> Self {
        Self { rag }
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for RAGIndexTool {
    fn name(&self) -> String {
        "rag_index".to_owned()
    }

    fn description(&self) -> String {
        "Index the project codebase for semantic code search. Run without arguments for a full project index, or specify a file path for incremental update. Indexing is incremental — only changed files are re-embedded.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"file_path":{"type":"string","description":"Optional: specific file to re-index (relative path). If omitted, indexes the entire project."}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let file_path = match input.get("file_path") {
            Some(Value::String(s)) => trimmed(s),
            _ => JsString::from(""),
        };

        let rag = Rc::clone(&self.rag);
        if !file_path.is_empty() {
            return start(index_single_file(rag, file_path, context.project_path)).await;
        }

        start(index_project(rag, context.project_path)).await
    }
}

impl ITool for RAGIndexTool {}

async fn index_single_file(
    rag: Rc<dyn IRAGPipeline>,
    shown: JsString,
    project_path: String,
) -> Result<ToolExecutionResult, AppError> {
    let file_path = shown.to_string_lossy();
    let said = |before: &str, after: &str| {
        join(&[&JsString::from(before), &shown, &JsString::from(after)])
    };
    let path_check =
        js::validate(&project_path, &file_path, ValidatePathOptions::default()).await?;
    if !path_check.valid {
        return Ok(fail(
            format!("Error: {}", js::refusal(&path_check)).as_str(),
        ));
    }

    // In a lease: the checkout's copy of the file, at the same project-relative
    // path, whichever spelling validatePath accepted.
    let checkout = lease_owner_root_of(&project_path);
    let mut absolute_path = js::resolve(&[&project_path, &file_path]);
    let mut lease_copy = None;
    if let Some(checkout) = &checkout {
        let Some(rel) = project_relative_target(&project_path, &file_path) else {
            return Ok(fail(said("Error: not a file in the project: ", "")));
        };
        absolute_path = js::resolve(&[checkout, &rel]);
        lease_copy = Some(js::resolve(&[&project_path, &rel]));
    }
    let note = if checkout.is_none() { "" } else { LEASE_NOTE };

    // indexFile returns 0 both for "unchanged" and for "no chunker for this
    // extension"; name the real reason (audited 2026-09-02).
    if !is_rag_indexable_file(&absolute_path) {
        let ext = match path::extname(&absolute_path) {
            "" => "(no extension)",
            ext => ext,
        };
        return Ok(ok(join(&[
            &JsString::from(
                format!("Not indexable: {ext} is not a supported source type for ").as_str(),
            ),
            &shown,
            &JsString::from(
                format!(
                    " (RAG indexes {} only)",
                    RAG_INDEXABLE_EXTENSIONS.join(", ")
                )
                .as_str(),
            ),
        ])));
    }

    let Ok(content) = ready(fsx::read_utf8(&absolute_path)).await else {
        if lease_copy.is_some_and(|copy| Path::new(&copy).exists()) {
            return Ok(ok(said(
                "Not indexed: ",
                " is in this workspace lease but not yet in the project it was copied from. The code index is shared and holds that project's files; this lease's own files become searchable when the lease publishes them into that project, which updates the index.",
            )));
        }
        return Ok(fail(said("Error: file not found or unreadable: ", "")));
    };

    let indexed = start(async move { rag.index_file(&absolute_path, &content).await }).await;
    Ok(match indexed {
        Ok(0.0) => ok(said("Skipped: no changes detected in ", note)),
        Ok(chunks) => ok(said(
            &format!("Indexed {} chunk(s) from ", number_to_string(chunks)),
            note,
        )),
        Err(error) => fail(said(
            "Error: failed to index ",
            &format!(": {}", error.message),
        )),
    })
}

async fn index_project(
    rag: Rc<dyn IRAGPipeline>,
    project_path: String,
) -> Result<ToolExecutionResult, AppError> {
    let checkout = lease_owner_root_of(&project_path);
    let root = checkout.clone().unwrap_or(project_path);
    let stats = match start(async move { rag.index_project(&root, None).await }).await {
        Ok(stats) => stats,
        Err(error) => {
            return Ok(fail(
                format!("Error: project indexing failed: {}", error.message).as_str(),
            ));
        }
    };

    let changed = format!(" ({} changed)", number_to_string(stats.changed_files));
    let duration = match to_fixed(stats.duration_ms / 1000.0, 1) {
        Ok(duration) => duration,
        Err(error) => {
            return Ok(fail(
                format!("Error: project indexing failed: {}", error.message).as_str(),
            ));
        }
    };

    // totalFiles counts files with an indexable extension that were handed
    // to the chunker. A zero here means the scan found nothing it could
    // index — say so rather than let it read as a clean pass (audited 2026-09-02).
    let empty_note = if stats.total_files == 0.0 {
        format!(
            " — no {} sources found under project path",
            RAG_INDEXABLE_EXTENSIONS.join("/")
        )
    } else {
        String::new()
    };
    let note = if checkout.is_none() { "" } else { LEASE_NOTE };

    Ok(ok(format!(
        "Indexed project: {} file(s){changed}, {} chunk(s) in {duration}s{empty_note}{note}",
        number_to_string(stats.total_files),
        number_to_string(stats.total_chunks),
    )
    .as_str()))
}
