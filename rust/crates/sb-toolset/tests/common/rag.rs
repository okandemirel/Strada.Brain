//! An `IRAGPipeline` that nothing calls.

#![allow(clippy::unimplemented)]

use sb_contracts::AppError;
use sb_contracts::rag::traits::{IRAGPipeline, IndexProjectOptions};
use sb_contracts::rag::types::{ContextBudget, IndexingStats, SearchOptions, SearchResult};
use sb_js::JsString;

pub struct Rag;

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Rag {
    async fn initialize(&self) -> Result<(), AppError> {
        unimplemented!()
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        unimplemented!()
    }

    async fn index_file(&self, _: &str, _: &str) -> Result<f64, AppError> {
        unimplemented!()
    }

    async fn remove_file(&self, _: &str) -> Result<(), AppError> {
        unimplemented!()
    }

    async fn index_project(
        &self,
        _: &str,
        _: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        unimplemented!()
    }

    async fn search(
        &self,
        _: &JsString,
        _: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        unimplemented!()
    }

    fn format_context(
        &self,
        _: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        unimplemented!()
    }

    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        unimplemented!()
    }
}
