//! `rag/docs/doc-rag-pipeline.ts`: framework documentation (markdown, XML doc comments,
//! examples) indexed into a store of its own.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use hashlink::LinkedHashSet;
use sb_contracts::AppError;
use sb_contracts::rag::docs::doc_rag_interface::{DocSourceType, FrameworkDocChunk, PackageRoot};
use sb_contracts::rag::traits::{IEmbeddingProvider, IVectorStore};
use sb_contracts::rag::types::{VectorEntry, VectorSearchHit};
use sb_js::JsString;
use sb_js::glob::{Glob, Ignore, glob};
use sb_js::path;
use sb_log::{get_logger_safe, node_fs, runtime_paths};
use sb_rt::{date_now, set_immediate, start, yield_now};

use super::doc_chunker::{chunk_csharp_example, chunk_markdown, chunk_xml_docs};
use crate::rag::chunker::compute_content_hash;
use crate::rag::error::StoreError;
use crate::rag::fsx;

/// What "already indexed" compares: the content and the package's version, which the chunk ids
/// embed.
fn source_hash(package: &PackageRoot, content: &str) -> String {
    format!(
        "{}:{}",
        package.version,
        compute_content_hash(&JsString::from(content))
    )
}

fn js_error(error: sb_js::JsError) -> AppError {
    AppError::from(StoreError::from(error))
}

/// `await glob(pattern, { cwd, absolute: true, ignore })`.
async fn find(root: &str, pattern: &str, ignore: &[&str]) -> Result<Vec<String>, AppError> {
    set_immediate().await;
    let root = path::resolve(&[root], || {
        runtime_paths::safe_current_working_directory("/")
    });
    // The glob hands its root to `readdir`, which refuses a NUL.
    if root.contains('\0') {
        return Err(AppError {
            name: "TypeError".to_owned(),
            code: Some("ERR_INVALID_ARG_VALUE".to_owned()),
            ..AppError::new(node_fs::null_byte_path("path", &root))
        });
    }
    let mut options = Glob::new(Path::new(&root));
    options.absolute = true;
    options.ignore = Ignore::Patterns(ignore);
    glob(&[pattern], &options).map_err(js_error)
}

/// `await readFile(file, "utf-8")`.
async fn read_file(file: &str) -> Result<String, AppError> {
    set_immediate().await;
    fsx::read_text(file).map_err(AppError::from)
}

#[derive(Clone, Copy)]
enum SourceKind {
    Markdown,
    XmlDocs,
    Example,
}

#[derive(Default)]
struct State {
    file_hashes: HashMap<String, String>,
    /// The chunk ids each source produced when last indexed, keyed like `file_hashes`.
    chunk_ids: HashMap<String, Vec<String>>,
}

struct Inner {
    embedding_provider: Rc<dyn IEmbeddingProvider>,
    vector_store: Rc<dyn IVectorStore>,
    state: RefCell<State>,
}

/// A handle; clones are one pipeline.
#[derive(Clone)]
pub struct DocRAGPipeline(Rc<Inner>);

impl DocRAGPipeline {
    pub fn new(
        embedding_provider: Rc<dyn IEmbeddingProvider>,
        vector_store: Rc<dyn IVectorStore>,
    ) -> Self {
        DocRAGPipeline(Rc::new(Inner {
            embedding_provider,
            vector_store,
            state: RefCell::default(),
        }))
    }

    pub async fn initialize(&self) -> Result<(), AppError> {
        let store = self.0.vector_store.clone();
        start(async move { store.initialize().await }).await
    }

    pub async fn shutdown(&self) -> Result<(), AppError> {
        let store = self.0.vector_store.clone();
        start(async move { store.shutdown().await }).await
    }

    /// Indexes the documentation of one package root; the number of chunks stored.
    pub async fn index_package(&self, package: &PackageRoot) -> Result<f64, AppError> {
        let logger = get_logger_safe();
        let mut total = 0.0;
        let mut seen = LinkedHashSet::new();

        let sources = [
            (
                SourceKind::Markdown,
                "**/*.md",
                &["**/node_modules/**", "**/.git/**"][..],
                "Doc RAG",
            ),
            // XML doc comments of the C# sources.
            (
                SourceKind::XmlDocs,
                "**/*.cs",
                &[
                    "**/Tests/**",
                    "**/bin/**",
                    "**/obj/**",
                    "**/node_modules/**",
                ][..],
                "Doc RAG XML",
            ),
            (
                SourceKind::Example,
                "{**/Examples/**/*.cs,**/Samples/**/*.cs}",
                &["**/bin/**", "**/obj/**"][..],
                "Doc RAG example",
            ),
        ];
        for (kind, pattern, ignore, label) in sources {
            let files = find(&package.path, pattern, ignore).await?;
            for file_path in files {
                let (pipeline, path, of) = (self.clone(), file_path.clone(), package.clone());
                let indexed =
                    start(async move { pipeline.index_source(kind, path, of).await }).await;
                match indexed {
                    Ok(chunks) => total += chunks,
                    Err(error) => logger
                        .debug(
                            format!("{label}: skipping {file_path}: {}", error.message),
                            None,
                        )
                        .map_err(js_error)?,
                }
                if !seen.contains(&file_path) {
                    seen.insert(file_path);
                }
            }
        }

        let (pipeline, of) = (self.clone(), package.clone());
        start(async move { pipeline.remove_stale_chunks(of, seen).await }).await?;

        logger
            .debug(
                format!(
                    "Doc RAG: indexed {} chunks from {}",
                    sb_js::number::number_to_string(total),
                    package.name
                ),
                None,
            )
            .map_err(js_error)?;
        Ok(total)
    }

    /// Removes this package's chunks that no current source produces: sections a shrunk file
    /// lost, every chunk of an older version, and the chunks of files that are gone. The store
    /// outlives the process, so it is asked what it holds.
    async fn remove_stale_chunks(
        &self,
        package: PackageRoot,
        seen: LinkedHashSet<String>,
    ) -> Result<(), AppError> {
        let separator = std::path::MAIN_SEPARATOR;
        let mut prefix = package.path.clone();
        if !prefix.ends_with(separator) {
            prefix.push(separator);
        }
        let mut files = seen.clone();
        if let Some(indexed) = self.0.vector_store.list_indexed_files() {
            for file in indexed? {
                if file.file_path.starts_with(&prefix) && !files.contains(&file.file_path) {
                    files.insert(file.file_path);
                }
            }
        }
        let mut stale = Vec::new();
        for file_path in &files {
            let mut live: Vec<String> = Vec::new();
            if seen.contains(file_path) {
                let state = self.0.state.borrow();
                for key in [file_path.clone(), format!("xml:{file_path}")] {
                    live.extend(state.chunk_ids.get(&key).into_iter().flatten().cloned());
                }
            }
            for id in self.0.vector_store.get_file_chunk_ids(file_path)? {
                if !live.contains(&id) {
                    stale.push(id);
                }
            }
        }
        if !stale.is_empty() {
            let store = self.0.vector_store.clone();
            start(async move { store.remove(stale).await }).await?;
        }
        Ok(())
    }

    /// Searches the documentation by the query's vector.
    pub async fn search(
        &self,
        query_embedding: &[f64],
        top_k: f64,
    ) -> Result<Vec<VectorSearchHit>, AppError> {
        let (store, query) = (self.0.vector_store.clone(), query_embedding.to_vec());
        let found = start(async move { store.search(&query, top_k).await });
        yield_now().await;
        found.await
    }

    /// `indexMarkdownFile`, `indexXmlDocFile` and `indexExampleFile`.
    async fn index_source(
        &self,
        kind: SourceKind,
        file_path: String,
        package: PackageRoot,
    ) -> Result<f64, AppError> {
        let content = read_file(&file_path).await?;
        let key = match kind {
            SourceKind::XmlDocs => format!("xml:{file_path}"),
            _ => file_path.clone(),
        };
        // A source without XML doc comments gives no chunks; the sweep drops its old ones.
        if matches!(kind, SourceKind::XmlDocs) && !content.contains("/// <summary>") {
            let mut state = self.0.state.borrow_mut();
            state.chunk_ids.remove(&key);
            state.file_hashes.remove(&key);
            return Ok(0.0);
        }
        let hash = source_hash(&package, &content);
        if self.0.state.borrow().file_hashes.get(&key) == Some(&hash) {
            return Ok(0.0);
        }

        let chunks = match kind {
            SourceKind::Markdown => {
                let name = sb_js::to_lower_case(path::basename(&file_path));
                let source = match name.as_str() {
                    "readme.md" => DocSourceType::FrameworkReadme,
                    "changelog.md" => DocSourceType::FrameworkChangelog,
                    _ => DocSourceType::FrameworkDocs,
                };
                chunk_markdown(&content, &file_path, &package, source, None)
            }
            SourceKind::XmlDocs => chunk_xml_docs(&content, &file_path, &package),
            SourceKind::Example => chunk_csharp_example(&content, &file_path, &package, None),
        }
        .map_err(js_error)?;
        let count = chunks.len() as f64;
        let pipeline = self.clone();
        start(async move { pipeline.store_source_chunks(key, hash, chunks).await }).await?;
        Ok(count)
    }

    /// Embeds and stores one source's chunks, and only then records it as indexed, so that a
    /// failed file is tried again.
    async fn store_source_chunks(
        &self,
        key: String,
        hash: String,
        chunks: Vec<FrameworkDocChunk>,
    ) -> Result<(), AppError> {
        let ids = chunks.iter().map(|c| c.base.id.clone()).collect();
        let pipeline = self.clone();
        start(async move { pipeline.embed_and_store(chunks).await }).await?;
        let mut state = self.0.state.borrow_mut();
        state.chunk_ids.insert(key.clone(), ids);
        state.file_hashes.insert(key, hash);
        Ok(())
    }

    async fn embed_and_store(&self, chunks: Vec<FrameworkDocChunk>) -> Result<(), AppError> {
        if chunks.is_empty() {
            return Ok(());
        }
        let texts = chunks.iter().map(|c| c.base.content.clone()).collect();
        let provider = self.0.embedding_provider.clone();
        let result = start(async move { provider.embed(texts).await }).await?;

        let mut vectors = result.embeddings.into_iter();
        let entries: Vec<VectorEntry> = chunks
            .into_iter()
            .filter_map(|chunk| {
                let vector = vectors.next().filter(|v| !v.is_empty())?;
                Some(VectorEntry {
                    id: chunk.base.id.clone(),
                    vector,
                    chunk: chunk.widen(),
                    added_at: date_now(),
                    access_count: 0.0,
                    last_accessed_at: None,
                })
            })
            .collect();

        if !entries.is_empty() {
            let store = self.0.vector_store.clone();
            start(async move { store.upsert(entries).await }).await?;
        }
        Ok(())
    }
}
