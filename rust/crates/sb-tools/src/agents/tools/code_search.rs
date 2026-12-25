//! `agents/tools/code-search.ts`: semantic (vector) code search.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::rag::rag_interface::{
    ChunkBody, ChunkKind, IRAGPipeline, SearchOptions, is_code_chunk,
};
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_fixed};
use sb_js::{JsString, to_upper_case};
use sb_retrieval::rag::file_pattern::file_pattern_problem;
use sb_rt::start;

use super::code_search_paths::results_for_run;
use super::js::{fail, join, ok, schema, string_member, trimmed};
use super::search::is_safe_glob_pattern;

const DEFAULT_LIMIT: f64 = 8.0;
const MAX_LIMIT: f64 = 15.0;
const MIN_LIMIT: f64 = 1.0;

/// Exposes semantic code search to the model.
pub struct CodeSearchTool {
    rag: Rc<dyn IRAGPipeline>,
}

impl CodeSearchTool {
    pub fn new(rag: Rc<dyn IRAGPipeline>) -> Self {
        Self { rag }
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for CodeSearchTool {
    fn name(&self) -> String {
        "code_search".to_owned()
    }

    fn description(&self) -> String {
        "Search the codebase using natural language. Unlike grep (literal text matching), this uses semantic understanding to find relevant code. Examples: 'damage calculation logic', 'systems that use PhysicsComponent', 'how modules are registered'. Use grep_search for exact text; use code_search for conceptual queries.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"query":{"type":"string","description":"Natural language description of what you're looking for"},"kind":{"type":"string","enum":["class","struct","method","constructor","file_header"],"description":"Optional: filter by code structure type"},"file_pattern":{"type":"string","description":"Optional: glob over project-relative paths to restrict the search, as in grep_search (e.g., '**/Combat/**', 'Assets/Scripts/**/*.{cs,shader}'; case-insensitive on macOS and Windows); a directory path also takes the files under it"},"limit":{"type":"number","description":"Maximum results to return (default: 8, max: 15)"}},"required":["query"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let query = string_member(&input, "query", "")?;
        if query.is_empty() {
            return Ok(fail("Error: 'query' is required"));
        }

        let raw_limit = match input.get("limit") {
            Some(Value::Number(n)) => n.floor(),
            _ => DEFAULT_LIMIT,
        };
        // `Math.min` and `Math.max` give NaN for a NaN, which `clamp` does too.
        let limit = raw_limit.clamp(MIN_LIMIT, MAX_LIMIT);

        let kind = match input.get("kind") {
            None | Some(Value::Undefined) => None,
            Some(Value::String(s)) => Some(ChunkKind::from(s.to_string_lossy().as_str())),
            // No chunk has a kind that is not text.
            Some(_) => Some(ChunkKind::Other("\u{0}".to_owned())),
        };
        let file_pattern = match input.get("file_pattern") {
            Some(Value::String(s)) => Some(trimmed(s)).filter(|s| !s.is_empty()),
            _ => None,
        };
        if let Some(pattern) = &file_pattern {
            // Refused as grep_search refuses it: an absolute pattern never matched
            // a project-relative path, so it answered "No results found".
            if !is_safe_glob_pattern(&pattern.to_string_lossy()) {
                return Ok(fail(
                    "Error: file_pattern must not contain '..' or absolute paths",
                ));
            }
            if let Some(problem) = file_pattern_problem(pattern.units(), None) {
                return Ok(fail(format!("Error: {problem}").as_str()));
            }
        }

        let options = SearchOptions {
            top_k: Some(limit),
            kinds: kind.map(|kind| vec![kind]),
            file_pattern: file_pattern.clone(),
            file_pattern_root: file_pattern.as_ref().map(|_| context.project_path.clone()),
            ..SearchOptions::default()
        };
        // A scoped answer names its scope: "No results found" alone read as an
        // absence over the whole codebase.
        let scope = match &file_pattern {
            Some(pattern) => join(&[
                &JsString::from(" in files matching '"),
                pattern,
                &JsString::from("'"),
            ]),
            None => JsString::from(""),
        };

        // A run in a workspace lease is shown its own copy's path, not the checkout's.
        let rag = Rc::clone(&self.rag);
        let asked = query.clone();
        let Ok(found) = start(async move { rag.search(&asked, Some(options)).await }).await else {
            return Ok(fail("Error: code search failed"));
        };
        let results = results_for_run(found, &context.project_path);

        if results.is_empty() {
            let outside = if file_pattern.is_some() {
                " (a glob relative to the project root). Files outside that pattern were NOT searched; retry without file_pattern to search the whole index."
            } else {
                ""
            };
            return Ok(ok(join(&[
                &JsString::from("No results found for: \""),
                &query,
                &JsString::from("\""),
                &scope,
                &JsString::from(outside),
            ])));
        }

        let text = |s: &str| JsString::from(s);
        let mut lines = vec![join(&[
            &text(&format!("Found {} result(s) for: \"", results.len())),
            &query,
            &text("\""),
            &scope,
            &text("\n"),
        ])];

        for result in &results {
            let chunk = &result.chunk;
            let Ok(score) = to_fixed(result.final_score * 100.0, 1) else {
                return Ok(fail("Error: code search failed"));
            };
            let kind_label = to_upper_case(chunk.kind().as_str());

            let mut symbol = JsString::from("");
            let mut namespace = JsString::from("");
            let mut line_range = String::new();
            if is_code_chunk(chunk)
                && let ChunkBody::Code(code) = &chunk.body
            {
                if let Some(name) = code.symbol.as_ref().filter(|s| !s.is_empty()) {
                    symbol = join(&[&text(" — "), name]);
                }
                if let Some(name) = code.namespace.as_ref().filter(|s| !s.is_empty()) {
                    namespace = join(&[&text(" ["), name, &text("]")]);
                }
                line_range = format!(
                    ":L{}–{}",
                    number_to_string(code.start_line),
                    number_to_string(code.end_line)
                );
            }

            lines.push(join(&[
                &text(&format!(
                    "### [{kind_label}] {}{line_range}",
                    chunk.base.file_path
                )),
                &symbol,
                &namespace,
                &text(&format!(" ({score}% match)")),
            ]));
            lines.push(text("```"));
            lines.push(chunk.base.content.clone());
            lines.push(text("```"));
            lines.push(text(""));
        }

        Ok(ok(super::js::join_with(&lines, "\n")))
    }
}

impl ITool for CodeSearchTool {}
