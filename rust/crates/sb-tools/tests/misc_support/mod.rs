//! Helpers the ported test files share, beside the replay harness of `common`.

// Test code may unwrap, and not every test file uses every helper.
#![allow(clippy::unwrap_used, dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::rag::rag_interface::{
    Chunk, ContextBudget, IRAGPipeline, IndexProjectOptions, IndexingStats, SearchOptions,
    SearchResult, is_rag_indexable_file,
};
use sb_contracts::rag::types::VectorEntry;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_retrieval::rag::chunker::chunk_csharp_file;
use sb_retrieval::rag::file_pattern::{FilterOptions, create_file_pattern_filter};
use sb_retrieval::rag::reranker::{Candidate, rerank_results};
use sb_retrieval::rag::vector_store::FileVectorStore;

use crate::common::{object, text};

#[derive(Clone, Debug)]
pub struct Reply {
    pub content: String,
    pub is_error: Option<bool>,
}

impl Reply {
    pub fn failed(&self) -> bool {
        self.is_error == Some(true)
    }
}

/// A project folder of its own, with the logger up.
pub fn project() -> (sb_replay::TempDir, String) {
    let dir = sb_replay::TempDir::new().unwrap();
    let root = dir.path();
    let log = std::env::temp_dir().join(format!("misc-{}.log", std::process::id()));
    sb_log::create_logger("error", &log.to_string_lossy()).unwrap();
    (dir, root)
}

/// `createToolContext` rooted at `root`.
pub fn context(root: &str) -> ToolContext {
    ToolContext {
        project_path: root.to_owned(),
        working_directory: root.to_owned(),
        ..ToolContext::default()
    }
}

pub async fn call(tool: &dyn ITool, input: Vec<(&str, Value)>, context: ToolContext) -> Reply {
    let mut object = Object::new();
    for (key, value) in input {
        object.insert(key, value);
    }
    let result = tool.execute(object, context).await.unwrap();
    Reply {
        content: result.content.to_string_lossy(),
        is_error: result.is_error,
    }
}

pub fn write(root: &str, rel: &str, body: impl AsRef<[u8]>) {
    let at = Path::new(root).join(rel);
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    fs::write(at, body).unwrap();
}

/// `text.match(/pattern/flags) !== null`.
pub fn matches_with(text: &str, pattern: &str, flags: &str) -> bool {
    let units = JsString::from(pattern);
    let mut regex = RegExp::new(units.units(), flags).unwrap();
    let text: Vec<u16> = text.encode_utf16().collect();
    regex.try_test(&text).unwrap()
}

pub fn matches(text: &str, pattern: &str) -> bool {
    matches_with(text, pattern, "")
}

// ── The code index ────────────────────────────────────────────────────────────

type Embed = Box<dyn Fn(&str) -> Vec<f64>>;

/// Stands in for `rag/rag-pipeline.ts`, which is not ported: its `search`, `indexFile` and
/// `indexProject` over the ported chunker, vector store, file pattern filter and reranker.
pub struct StandInRag {
    pub store: FileVectorStore,
    embed: Embed,
    hashes: RefCell<HashMap<String, String>>,
}

/// A class chunk of `file_path`.
pub fn chunk(id: &str, file_path: &str, content: &str, kind: &str) -> Chunk {
    #[allow(clippy::disallowed_methods)] // Lines.
    let lines = content.lines().count().max(1);
    sb_retrieval::rag::chunk_json::chunk_from_value(&object(vec![
        ("id", text(id)),
        ("filePath", text(file_path)),
        ("content", text(content)),
        ("startLine", Value::Number(1.0)),
        ("endLine", Value::Number(lines as f64)),
        ("kind", text(kind)),
        ("contentHash", text(id)),
        ("indexedAt", Value::Number(0.0)),
    ]))
}

pub fn vector_entry(vector: Vec<f64>, chunk: Chunk) -> VectorEntry {
    VectorEntry {
        id: chunk.base.id.clone(),
        vector,
        chunk,
        added_at: 0.0,
        access_count: 0.0,
        last_accessed_at: None,
    }
}

fn failed(error: impl std::fmt::Display) -> AppError {
    AppError::new(error.to_string())
}

fn sources(dir: &Path, out: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path().to_string_lossy().into_owned();
        if entry.file_type().unwrap().is_dir() {
            sources(&entry.path(), out);
        } else if is_rag_indexable_file(&path) {
            out.push(path);
        }
    }
}

impl StandInRag {
    pub fn new(
        store_path: &str,
        dimensions: usize,
        embed: impl Fn(&str) -> Vec<f64> + 'static,
    ) -> Self {
        let store = FileVectorStore::new(store_path, dimensions as f64);
        store.initialize().unwrap();
        Self {
            store,
            embed: Box::new(embed),
            hashes: RefCell::default(),
        }
    }

    async fn index_content(&self, file_path: &str, content: &str) -> Result<f64, AppError> {
        if self
            .hashes
            .borrow()
            .get(file_path)
            .is_some_and(|h| h == content)
        {
            return Ok(0.0);
        }
        self.store.remove_by_file(file_path).await.map_err(failed)?;
        let entries: Vec<VectorEntry> = chunk_csharp_file(file_path, &JsString::from(content))
            .map_err(failed)?
            .into_iter()
            .map(|made| {
                let made = made.widen();
                let vector = (self.embed)(&made.base.content.to_string_lossy());
                vector_entry(vector, made)
            })
            .collect();
        let count = entries.len() as f64;
        self.store.upsert(entries).await.map_err(failed)?;
        self.hashes
            .borrow_mut()
            .insert(file_path.to_owned(), content.to_owned());
        Ok(count)
    }
}

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for StandInRag {
    async fn initialize(&self) -> Result<(), AppError> {
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        self.store.shutdown().map_err(failed)
    }

    async fn index_file(&self, file_path: &str, content: &str) -> Result<f64, AppError> {
        if !is_rag_indexable_file(file_path) {
            return Ok(0.0);
        }
        self.index_content(file_path, content).await
    }

    async fn remove_file(&self, file_path: &str) -> Result<(), AppError> {
        self.hashes.borrow_mut().remove(file_path);
        self.store.remove_by_file(file_path).await.map_err(failed)
    }

    async fn index_project(
        &self,
        project_path: &str,
        _: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        let mut files = Vec::new();
        // As glob's `absolute: true` answers: normalised, with the system's separator.
        sources(Path::new(&sb_js::path::join(&[project_path])), &mut files);
        let mut changed = 0.0;
        for file in &files {
            let content = fs::read_to_string(file).map_err(failed)?;
            if self.index_content(file, &content).await? > 0.0 {
                changed += 1.0;
            }
        }
        // A file that is gone, or was never under this root, stops answering.
        let gone: Vec<String> = self
            .hashes
            .borrow()
            .keys()
            .filter(|known| !files.contains(known))
            .cloned()
            .collect();
        for file in gone {
            self.remove_file(&file).await?;
        }
        Ok(IndexingStats {
            total_files: files.len() as f64,
            total_chunks: self.store.count(),
            indexed_at: 0.0,
            duration_ms: 0.0,
            changed_files: changed,
            errors: Vec::new(),
        })
    }

    async fn search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        let options = options.unwrap_or_default();
        let top_k = options.top_k.unwrap_or(8.0);
        let query = query.to_string_lossy();
        let in_scope = match &options.file_pattern {
            Some(pattern) => Some(
                create_file_pattern_filter(
                    pattern.units(),
                    &[options.file_pattern_root.as_deref().unwrap_or(".")],
                    FilterOptions::default(),
                )
                .map_err(failed)?,
            ),
            None => None,
        };
        // A scoped search ranks the whole store.
        let window = if in_scope.is_some() {
            self.store.count().max(top_k * 3.0)
        } else {
            top_k * 3.0
        };
        let hits: Vec<Candidate> = self
            .store
            .search(&(self.embed)(&query), window)
            .map_err(failed)?
            .into_iter()
            .filter(|hit| {
                options
                    .kinds
                    .as_ref()
                    .is_none_or(|k| k.contains(&hit.chunk.kind()))
                    && in_scope
                        .as_ref()
                        .is_none_or(|f| f.matches(&hit.chunk.base.file_path))
            })
            .map(Candidate::from)
            .collect();
        let min_score = options.min_score.unwrap_or(0.15);
        Ok(rerank_results(&hits, &query, None)
            .into_iter()
            .filter(|r| r.final_score >= min_score)
            .take(top_k as usize)
            .collect())
    }

    fn format_context(
        &self,
        _: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        Err(failed("not used"))
    }

    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        Err(failed("not used"))
    }
}
