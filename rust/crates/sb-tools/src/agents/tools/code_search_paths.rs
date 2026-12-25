//! `agents/tools/code-search-paths.ts`: how a run is shown the file a code chunk came from.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::rag_interface::{
    ContextBudget, FormattedContext, IRAGPipeline, IndexProjectOptions, IndexingStats,
    SearchOptions, SearchResult,
};
use sb_js::JsString;
use sb_rt::start;
use sb_security::security::path_guard::redirect_real_checkout_path;

/// The path of a chunk as a run rooted at `run_root` is shown it.
///
/// The index is built from the real checkout, so every chunk carries that checkout's absolute
/// path. A run in a workspace lease is shown the path relative to its own root. A run in the
/// checkout itself, or a chunk from anywhere else, is shown the path as indexed.
pub fn chunk_path_for_run(run_root: &str, file_path: &str) -> String {
    match redirect_real_checkout_path(run_root, file_path) {
        Some(rel) if rel != "." => rel.replace(std::path::MAIN_SEPARATOR, "/"),
        _ => file_path.to_owned(),
    }
}

/// The results with each chunk's path as [`chunk_path_for_run`] shows it.
pub fn results_for_run(mut results: Vec<SearchResult>, run_root: &str) -> Vec<SearchResult> {
    for result in &mut results {
        let shown = chunk_path_for_run(run_root, &result.chunk.base.file_path);
        result.chunk.base.file_path = shown;
    }
    results
}

struct PipelineForRun {
    target: Rc<dyn IRAGPipeline>,
    run_root: String,
}

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for PipelineForRun {
    async fn initialize(&self) -> Result<(), AppError> {
        self.target.initialize().await
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        self.target.shutdown().await
    }

    async fn index_file(&self, file_path: &str, content: &str) -> Result<f64, AppError> {
        self.target.index_file(file_path, content).await
    }

    async fn remove_file(&self, file_path: &str) -> Result<(), AppError> {
        self.target.remove_file(file_path).await
    }

    async fn index_project(
        &self,
        project_path: &str,
        options: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        self.target.index_project(project_path, options).await
    }

    async fn search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        let (target, query) = (Rc::clone(&self.target), query.clone());
        let found = start(async move { target.search(&query, options).await }).await?;
        Ok(results_for_run(found, &self.run_root))
    }

    fn format_context(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        self.target.format_context(results, budget)
    }

    fn format_context_with_spans(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Option<Result<FormattedContext, AppError>> {
        self.target.format_context_with_spans(results, budget)
    }

    fn context_max_tokens(&self) -> Option<f64> {
        self.target.context_max_tokens()
    }

    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        self.target.get_stats()
    }
}

/// The code index as a run rooted at `run_root` sees it: search() answers through
/// [`results_for_run`], everything else is the pipeline's own.
pub fn rag_pipeline_for_run(
    rag: Option<Rc<dyn IRAGPipeline>>,
    run_root: &str,
) -> Option<Rc<dyn IRAGPipeline>> {
    let target = rag?;
    Some(Rc::new(PipelineForRun {
        target,
        run_root: run_root.to_owned(),
    }))
}
