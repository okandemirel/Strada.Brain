//! `rag/docs/composite-rag-pipeline.ts`: the code index and the documentation index behind one
//! [`IRAGPipeline`], merged with framework-aware reranking.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::docs::doc_rag_interface::{FrameworkSearchOptions, PackageRoot};
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline, IndexProjectOptions};
use sb_contracts::rag::types::{
    ChunkBody, ContextBudget, FormattedContext, IndexingStats, SearchOptions, SearchResult,
    VectorSearchHit, estimate_tokens, is_code_chunk, is_documentation_chunk,
};
use sb_js::JsString;
use sb_js::number::number_to_string;
use sb_rt::{Task, all, start, yield_now};

use super::chunk_members::{framework_members, member_text};
use super::doc_rag_pipeline::DocRAGPipeline;
use super::framework_reranker::rerank_with_framework_priority;
use crate::rag::rag_pipeline::RAGPipeline;
use crate::rag::rag_pipeline::context_format::cut;
use crate::rag::rag_pipeline::retriever::{head, js_max};

const DEFAULT_DOC_TOP_K: f64 = 5.0;
const DEFAULT_CODE_TOP_K: f64 = 8.0;
/// Tokens kept so that every source that contributed renders at least one span.
const GUARANTEED_SOURCE_TOKENS: f64 = 150.0;
/// What joins two spans in the prompt. It counts against the budget.
const SPAN_SEPARATOR: &str = "\n\n---\n\n";

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ContextSource {
    Code,
    Docs,
}

fn source_of(result: &SearchResult) -> ContextSource {
    if is_documentation_chunk(&result.chunk) {
        ContextSource::Docs
    } else {
        ContextSource::Code
    }
}

/// `Math.min(a, b)`, which keeps a NaN.
fn js_min(a: f64, b: f64) -> f64 {
    -js_max(-a, -b)
}

/// One merged hit as it appears in the prompt.
fn render_span(result: &SearchResult) -> JsString {
    let chunk = &result.chunk;
    let file = member_text(chunk, "filePath", || chunk.base.file_path.clone());
    let mut out = JsString::new();
    let doc = match &chunk.body {
        ChunkBody::Doc(doc) => Some(doc),
        ChunkBody::FrameworkDoc(framework) => Some(&framework.doc),
        _ => None,
    };
    if is_documentation_chunk(chunk) {
        out.push_str("// Doc ");
        if let Some(title) = doc.and_then(|d| d.title.as_ref()).filter(|t| !t.is_empty()) {
            out.push_str("[");
            out.push(title);
            out.push_str("]");
        }
        if let Some((package, _)) = framework_members(chunk) {
            out.push_str(&format!(" ({package})"));
        }
        out.push_str(&format!(" — {file}\n"));
        out.push(&chunk.base.content);
    } else if let ChunkBody::Code(code) = &chunk.body
        && is_code_chunk(chunk)
    {
        out.push_str("// ");
        out.push_str(&member_text(chunk, "kind", || {
            chunk.kind().as_str().to_owned()
        }));
        if let Some(symbol) = code.symbol.as_ref().filter(|s| !s.is_empty()) {
            out.push_str(": ");
            out.push(symbol);
        }
        let line = member_text(chunk, "startLine", || number_to_string(code.start_line));
        out.push_str(&format!(" ({file}:{line})\n```csharp\n"));
        out.push(&chunk.base.content);
        out.push_str("\n```");
    } else {
        out.push_str(&format!("// ({file})\n"));
        out.push(&chunk.base.content);
    }
    out
}

/// The span with its content cut so that its rendered form fits `max_tokens`.
fn clamp_to_tokens(result: &SearchResult, max_tokens: f64) -> SearchResult {
    let rendered = render_span(result);
    if estimate_tokens(&rendered) <= max_tokens {
        return result.clone();
    }
    let overhead = rendered.len() as f64 - result.chunk.base.content.len() as f64;
    let allowed = js_max(1.0, max_tokens * 4.0 - overhead);
    let mut copy = result.clone();
    copy.chunk.base.content = cut(&copy.chunk.base.content, allowed);
    copy
}

struct Inner {
    code: RAGPipeline,
    docs: DocRAGPipeline,
    embedding_provider: Rc<dyn IEmbeddingProvider>,
    package_roots: Vec<PackageRoot>,
}

/// A handle; clones are one pipeline.
#[derive(Clone)]
pub struct CompositeRAGPipeline(Rc<Inner>);

impl CompositeRAGPipeline {
    pub fn new(
        code: RAGPipeline,
        docs: DocRAGPipeline,
        embedding_provider: Rc<dyn IEmbeddingProvider>,
        package_roots: Vec<PackageRoot>,
    ) -> Self {
        CompositeRAGPipeline(Rc::new(Inner {
            code,
            docs,
            embedding_provider,
            package_roots,
        }))
    }

    /// The code pipeline's `search`, as a promise: it runs from the call.
    fn search_code(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Task<Result<Vec<SearchResult>, AppError>> {
        let (code, query) = (self.0.code.clone(), query.clone());
        start(async move { code.search(&query, options).await })
    }

    /// `return this.codePipeline.search(..)`: an async function takes a returned promise up a
    /// tick later.
    async fn pass_search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        let found = self.search_code(query, options);
        yield_now().await;
        found.await
    }

    /// `search` with the options that name a source. Through the trait there are none.
    pub async fn search_framework(
        &self,
        query: &JsString,
        options: Option<FrameworkSearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        let flag = |of: fn(&FrameworkSearchOptions) -> Option<bool>| {
            options.as_ref().and_then(of).unwrap_or(false)
        };
        let framework_only = flag(|o| o.framework_only);
        let project_only = flag(|o| o.project_only);
        let options = options.map(|o| o.search);
        let top_k = options
            .as_ref()
            .and_then(|o| o.top_k)
            .unwrap_or(DEFAULT_CODE_TOP_K);

        // The query is embedded once, for both pipelines.
        let given = options.as_ref().and_then(|o| o.query_embedding.clone());
        let query_embedding = match given {
            Some(vector) => Some(vector),
            None => {
                let provider = self.0.embedding_provider.clone();
                let texts = vec![query.clone()];
                match start(async move { provider.embed(texts).await }).await {
                    Ok(result) => result.embeddings.into_iter().next(),
                    // The code pipeline is left to do the whole search.
                    Err(_) => return self.pass_search(query, options).await,
                }
            }
        };
        let Some(query_embedding) = query_embedding.filter(|v| !v.is_empty()) else {
            return self.pass_search(query, options).await;
        };

        let mut merged = Vec::new();

        if !framework_only {
            let mut with = options.clone().unwrap_or_default();
            with.query_embedding = Some(query_embedding.clone());
            with.top_k = Some(top_k * 2.0);
            let results = self.search_code(query, Some(with)).await?;
            merged.extend(results.into_iter().map(|r| VectorSearchHit {
                id: r.chunk.base.id.clone(),
                chunk: r.chunk,
                score: r.vector_score,
                distance_metric: None,
            }));
        }

        if !project_only {
            let doc_top_k = if framework_only {
                top_k
            } else {
                DEFAULT_DOC_TOP_K
            };
            let docs = self.0.docs.clone();
            let hits = start(async move { docs.search(&query_embedding, doc_top_k).await }).await?;
            // The doc store takes no file pattern, so its hits are filtered here.
            let in_scope = self.0.code.file_scope_filter(options.as_ref())?;
            merged.extend(hits.into_iter().filter(|hit| {
                in_scope
                    .as_ref()
                    .is_none_or(|scope| scope.matches(&hit.chunk.base.file_path))
            }));
        }

        if merged.is_empty() {
            return Ok(Vec::new());
        }

        let reranked = rerank_with_framework_priority(&query.to_string_lossy(), &merged, None);
        Ok(head(reranked, top_k))
    }

    /// What was shown is what fit, and every source that contributed shows something: each keeps
    /// a reserved slice, and the lists say what was rendered.
    fn spans(&self, results: &[SearchResult], budget: Option<&ContextBudget>) -> FormattedContext {
        if results.is_empty() {
            return FormattedContext {
                text: JsString::new(),
                included: Vec::new(),
                dropped: Vec::new(),
            };
        }

        let max_tokens = budget.map_or_else(|| self.0.code.context_max_tokens(), |b| b.max_tokens);
        // In the order each first appears.
        let mut sources: Vec<ContextSource> = Vec::new();
        for source in results.iter().map(source_of) {
            if !sources.contains(&source) {
                sources.push(source);
            }
        }
        let count = sources.len() as f64;
        // One slice for each source beyond the first; the greedy pass spends the rest in rank
        // order.
        let guaranteed = js_max(
            1.0,
            js_min(
                GUARANTEED_SOURCE_TOKENS,
                (max_tokens / js_max(1.0, count)).floor(),
            ),
        );
        let greedy = js_max(0.0, max_tokens - guaranteed * (count - 1.0));

        let mut parts: Vec<JsString> = Vec::new();
        let mut included: Vec<SearchResult> = Vec::new();
        let mut shown = vec![false; results.len()];
        let separator = estimate_tokens(&JsString::from(SPAN_SEPARATOR));
        let mut tokens = 0.0;
        let cost = |formatted: &JsString, first: bool| {
            estimate_tokens(formatted) + if first { 0.0 } else { separator }
        };

        for (result, shown) in results.iter().zip(shown.iter_mut()) {
            let formatted = render_span(result);
            let price = cost(&formatted, parts.is_empty());
            if tokens + price > greedy {
                break;
            }
            tokens += price;
            parts.push(formatted);
            included.push(result.clone());
            *shown = true;
        }

        let missing: Vec<usize> = sources
            .iter()
            .filter(|source| !included.iter().any(|r| source_of(r) == **source))
            .filter_map(|source| results.iter().position(|r| source_of(r) == *source))
            .collect();

        for (i, &at) in missing.iter().enumerate() {
            let Some(top) = results.get(at) else {
                continue;
            };
            // What is left is shared with the sources still waiting.
            let waiting = (missing.len() - i) as f64;
            let free = max_tokens - tokens - if parts.is_empty() { 0.0 } else { separator };
            let room = js_min(guaranteed, (js_max(0.0, free) / waiting).floor());
            if room <= 0.0 {
                continue;
            }
            let clamped = clamp_to_tokens(top, room);
            let formatted = render_span(&clamped);
            let price = cost(&formatted, parts.is_empty());
            if tokens + price > max_tokens {
                continue;
            }
            tokens += price;
            parts.push(formatted);
            included.push(clamped);
            if let Some(shown) = shown.get_mut(at) {
                *shown = true;
            }
        }

        let mut text = JsString::new();
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                text.push_str(SPAN_SEPARATOR);
            }
            text.push(part);
        }

        FormattedContext {
            text,
            included,
            dropped: results
                .iter()
                .zip(shown)
                .filter(|(_, shown)| !shown)
                .map(|(result, _)| result.clone())
                .collect(),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for CompositeRAGPipeline {
    async fn initialize(&self) -> Result<(), AppError> {
        let (code, docs) = (self.0.code.clone(), self.0.docs.clone());
        // `Promise.allSettled`: neither failure stops the other.
        all(vec![
            start(async move {
                let _ = code.initialize().await;
            }),
            start(async move {
                let _ = docs.initialize().await;
            }),
        ])
        .await;
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        let (code, docs) = (self.0.code.clone(), self.0.docs.clone());
        all(vec![
            start(async move {
                let _ = code.shutdown().await;
            }),
            start(async move {
                let _ = docs.shutdown().await;
            }),
        ])
        .await;
        Ok(())
    }

    async fn index_file(&self, file_path: &str, content: &str) -> Result<f64, AppError> {
        let (code, path, content) = (
            self.0.code.clone(),
            file_path.to_owned(),
            content.to_owned(),
        );
        let indexed = start(async move { code.index_file(&path, &content).await });
        yield_now().await;
        indexed.await
    }

    async fn remove_file(&self, file_path: &str) -> Result<(), AppError> {
        let (code, path) = (self.0.code.clone(), file_path.to_owned());
        let removed = start(async move { code.remove_file(&path).await });
        yield_now().await;
        removed.await
    }

    async fn index_project(
        &self,
        project_path: &str,
        options: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        let (code, path) = (self.0.code.clone(), project_path.to_owned());
        let stats = start(async move { code.index_project(&path, options).await }).await?;

        // A failure of the documentation never blocks the code.
        for package in &self.0.package_roots {
            let (docs, package) = (self.0.docs.clone(), package.clone());
            let _ = start(async move { docs.index_package(&package).await }).await;
        }

        Ok(stats)
    }

    async fn search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        let options = options.map(|search| FrameworkSearchOptions {
            search,
            ..FrameworkSearchOptions::default()
        });
        self.search_framework(query, options).await
    }

    fn format_context(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        Ok(self.spans(results, budget).text)
    }

    fn format_context_with_spans(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Option<Result<FormattedContext, AppError>> {
        Some(Ok(self.spans(results, budget)))
    }

    fn context_max_tokens(&self) -> Option<f64> {
        Some(self.0.code.context_max_tokens())
    }

    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        self.0.code.get_stats()
    }
}
