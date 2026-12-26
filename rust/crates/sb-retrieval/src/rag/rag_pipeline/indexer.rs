//! Keeping the index in step with the files.

use std::future::Future;
use std::path::Path;

use hashlink::LinkedHashSet;
use sb_contracts::AppError;
use sb_contracts::rag::types::{
    IndexingError, IndexingStats, RAG_INDEXABLE_EXTENSIONS, VectorEntry, is_rag_indexable_file,
};
use sb_js::JsString;
use sb_js::glob::{Glob, Ignore, glob};
use sb_js::json::{Object, Value};
use sb_js::path;
use sb_log::{MetaValue, node_fs, runtime_paths};
use sb_rt::{Task, date_now, set_immediate, start, yield_now};

use super::{RAGPipeline, logged, logger};
use crate::rag::chunker::{chunk_csharp_file, compute_content_hash};
use crate::rag::error::{StoreError, meta};
use crate::rag::fsx;

const IGNORED: [&str; 6] = [
    "**/Library/**",
    "**/Temp/**",
    "**/node_modules/**",
    "**/.git/**",
    "**/dist/**",
    "**/build/**",
];

fn cwd() -> String {
    runtime_paths::safe_current_working_directory("/")
}

/// `await glob(extensions.map(ext => `**/*${ext}`), { cwd, absolute: true, ignore })`.
async fn walk(project_path: &str) -> Result<Vec<String>, AppError> {
    set_immediate().await;
    let root = path::resolve(&[project_path], cwd);
    // The glob hands its root to `readdir`, which refuses a NUL.
    if root.contains('\0') {
        return Err(AppError {
            name: "TypeError".to_owned(),
            code: Some("ERR_INVALID_ARG_VALUE".to_owned()),
            ..AppError::new(node_fs::null_byte_path("path", &root))
        });
    }
    let patterns = RAG_INDEXABLE_EXTENSIONS.map(|extension| format!("**/*{extension}"));
    let patterns: Vec<&str> = patterns.iter().map(String::as_str).collect();
    let mut options = Glob::new(Path::new(&root));
    options.absolute = true;
    options.ignore = Ignore::Patterns(&IGNORED);
    glob(&patterns, &options).map_err(|error| AppError::from(StoreError::from(error)))
}

/// `await readFile(file, "utf8")`. Like the glob it takes a turn of the loop: calls made
/// meanwhile go ahead of it.
async fn read_file(file: &str) -> Result<String, AppError> {
    set_immediate().await;
    fsx::read_text(file).map_err(AppError::from)
}

impl RAGPipeline {
    pub(super) async fn index_one(&self, file_path: &str, content: &str) -> Result<f64, AppError> {
        // Only extensions with a chunker are indexable.
        if !is_rag_indexable_file(file_path) {
            return Ok(0.0);
        }
        let (pipeline, path) = (self.clone(), file_path.to_owned());
        let content = JsString::from(content);
        let run = self.in_turn(file_path, move || async move {
            pipeline.index_content(&path, &content).await
        });
        // `return this.inTurn(..)`: an async function takes a returned promise up a tick later.
        yield_now().await;
        run.await
    }

    /// Runs `update` once every update of `file_path` asked for before it has settled.
    fn in_turn<T, F>(&self, file_path: &str, update: impl FnOnce() -> F + 'static) -> Task<T>
    where
        T: Clone + 'static,
        F: Future<Output = T> + 'static,
    {
        let (number, previous) = {
            let mut state = self.0.state.borrow_mut();
            state.asked += 1;
            let number = state.asked;
            state.last_asked.replace(file_path.to_owned(), number);
            let previous = state.file_updates.get(file_path).map(|(_, t)| t.clone());
            (number, previous)
        };
        let run = match previous {
            None => start(update()),
            Some(previous) => {
                let run = Task::pending();
                let done = run.clone();
                previous.react(move |()| {
                    let updating = start(update());
                    // A promise returned by a reaction is taken up a microtask later.
                    let tick = Task::pending();
                    tick.settle(());
                    tick.react(move |()| {
                        updating.react(move |value: &T| done.settle(value.clone()));
                    });
                });
                run
            }
        };
        let settled = Task::pending();
        let settle = settled.clone();
        run.react(move |_| settle.settle(()));
        self.0
            .state
            .borrow_mut()
            .file_updates
            .replace(file_path.to_owned(), (number, settled.clone()));
        let (pipeline, path) = (self.clone(), file_path.to_owned());
        settled.react(move |()| {
            let mut state = pipeline.0.state.borrow_mut();
            if state
                .file_updates
                .get(&path)
                .is_some_and(|(n, _)| *n == number)
            {
                state.file_updates.remove(&path);
            }
        });
        run
    }

    async fn index_content(&self, file_path: &str, content: &JsString) -> Result<f64, AppError> {
        let content_hash = compute_content_hash(content);

        // Skip unchanged files.
        if self.0.state.borrow().file_hashes.get(file_path) == Some(&content_hash) {
            return Ok(0.0);
        }

        let chunks = chunk_csharp_file(file_path, content)
            .map_err(|error| AppError::from(StoreError::from(error)))?;
        // A file that now chunks to nothing still had chunks.
        self.drop_chunks(file_path).await?;
        if chunks.is_empty() {
            self.0
                .state
                .borrow_mut()
                .file_hashes
                .replace(file_path.to_owned(), content_hash);
            return Ok(0.0);
        }

        // All chunk contents in a single batch.
        let texts = chunks.iter().map(|c| c.base.content.clone()).collect();
        let provider = self.0.embedding_provider.clone();
        let result = start(async move { provider.embed(texts).await }).await?;
        let logger = logger()?;
        let total = chunks.len();
        let mut vectors = result.embeddings.into_iter();
        let mut entries = Vec::new();
        let mut skipped = 0.0;

        for mut chunk in chunks {
            let Some(vector) = vectors.next().filter(|v| !v.is_empty()) else {
                skipped += 1.0;
                continue;
            };
            // The file's hash is what a later boot reads back.
            chunk.base.file_content_hash = Some(content_hash.clone());
            entries.push(VectorEntry {
                id: chunk.base.id.clone(),
                vector,
                chunk: chunk.widen(),
                added_at: date_now(),
                access_count: 0.0,
                last_accessed_at: None,
            });
        }

        if entries.is_empty() {
            let shown = path::relative(&cwd(), file_path, cwd);
            let shown = if shown.is_empty() { file_path } else { &shown };
            return Err(AppError::new(format!(
                "Embedding provider returned no valid vectors for {total} chunk(s) in {shown}"
            )));
        }

        let indexed = entries.len() as f64;
        if skipped > 0.0 {
            logged(logger.warn(
                "[RAGPipeline] Skipping chunk(s) with missing embeddings",
                meta([
                    ("filePath", file_path.into()),
                    ("totalChunks", MetaValue::from(total as f64)),
                    ("indexedChunks", MetaValue::from(indexed)),
                    ("skippedChunks", MetaValue::from(skipped)),
                ]),
            ))?;
        }

        let store = self.store();
        start(async move { store.upsert(entries).await }).await?;

        self.0
            .state
            .borrow_mut()
            .file_hashes
            .replace(file_path.to_owned(), content_hash);
        Ok(indexed)
    }

    pub(super) async fn remove_one(&self, file_path: &str) -> Result<(), AppError> {
        self.forget(file_path).await
    }

    /// The removal of a file, in its turn.
    fn forget(&self, file_path: &str) -> Task<Result<(), AppError>> {
        let (pipeline, path) = (self.clone(), file_path.to_owned());
        self.in_turn(file_path, move || async move {
            pipeline.drop_chunks(&path).await?;
            pipeline.0.state.borrow_mut().file_hashes.remove(&path);
            Ok(())
        })
    }

    /// `await this.removeByFile(filePath)`.
    async fn drop_chunks(&self, file_path: &str) -> Result<(), AppError> {
        let (store, path) = (self.store(), file_path.to_owned());
        start(async move { start(async move { store.remove_by_file(&path).await }).await }).await
    }

    pub(super) async fn index_walk(&self, project_path: &str) -> Result<IndexingStats, AppError> {
        let start_time = date_now();
        let logger = logger()?;
        let began = {
            let mut state = self.0.state.borrow_mut();
            let root = path::resolve(&[project_path], cwd);
            if !state.indexed_roots.contains(&root) {
                state.indexed_roots.insert(root);
            }
            // Updates asked for from here on are newer than anything the walk sees.
            state.asked
        };

        let files = walk(project_path).await?;

        logged(logger.info(
            "[RAGPipeline] Indexing project",
            meta([
                ("projectPath", project_path.into()),
                ("fileCount", MetaValue::from(files.len() as f64)),
            ]),
        ))?;

        let mut changed = 0.0;
        let mut errors: Vec<IndexingError> = Vec::new();

        for file_path in &files {
            // Read in this file's turn.
            let (pipeline, path) = (self.clone(), file_path.clone());
            let indexed = self
                .in_turn(file_path, move || async move {
                    let content = read_file(&path).await?;
                    pipeline
                        .index_content(&path, &JsString::from(content.as_str()))
                        .await
                })
                .await;
            match indexed {
                Ok(indexed) if indexed > 0.0 => changed += 1.0,
                Ok(_) => {}
                Err(error) => {
                    logged(logger.warn(
                        "[RAGPipeline] Failed to index file",
                        meta([
                            ("filePath", file_path.as_str().into()),
                            ("error", error.message.as_str().into()),
                        ]),
                    ))?;
                    errors.push(IndexingError {
                        file_path: file_path.clone(),
                        error: error.message.into(),
                        line: None,
                    });
                }
            }
        }

        // A file that is gone must stop answering; one published while the walk ran stays.
        let present: LinkedHashSet<&String> = files.iter().collect();
        let mut removed = 0.0;
        let known: Vec<String> = self.0.state.borrow().file_hashes.keys().cloned().collect();
        for indexed in known {
            if present.contains(&indexed) {
                continue;
            }
            if self
                .0
                .state
                .borrow()
                .last_asked
                .get(&indexed)
                .is_some_and(|&n| n > began)
            {
                continue;
            }
            match self.forget(&indexed).await {
                Ok(()) => removed += 1.0,
                Err(error) => {
                    logged(logger.warn(
                        "[RAGPipeline] Failed to drop a deleted file from the index",
                        meta([
                            ("filePath", indexed.as_str().into()),
                            ("error", error.message.as_str().into()),
                        ]),
                    ))?;
                    errors.push(IndexingError {
                        file_path: indexed,
                        error: error.message.into(),
                        line: None,
                    });
                }
            }
        }
        if removed > 0.0 {
            logged(logger.info(
                "[RAGPipeline] Dropped files that no longer exist",
                meta([("removedFiles", MetaValue::from(removed))]),
            ))?;
        }

        let chunk_count = self.store().count()?;

        let stats = IndexingStats {
            total_files: files.len() as f64,
            total_chunks: chunk_count,
            indexed_at: date_now(),
            duration_ms: date_now() - start_time,
            changed_files: changed,
            errors,
        };
        *self.0.stats.borrow_mut() = stats.clone();

        logged(logger.info("[RAGPipeline] Indexing complete", stats_meta(&stats)))?;
        Ok(stats)
    }
}

/// The statistics as the log line holds them.
fn stats_meta(stats: &IndexingStats) -> Option<sb_log::Meta> {
    let errors = stats
        .errors
        .iter()
        .map(|error| {
            let mut member = Object::new();
            member.insert("filePath", Value::String(error.file_path.as_str().into()));
            member.insert("error", Value::String(error.error.clone()));
            Value::Object(member)
        })
        .collect();
    meta([
        ("totalFiles", MetaValue::from(stats.total_files)),
        ("totalChunks", MetaValue::from(stats.total_chunks)),
        ("indexedAt", MetaValue::from(stats.indexed_at)),
        ("durationMs", MetaValue::from(stats.duration_ms)),
        ("changedFiles", MetaValue::from(stats.changed_files)),
        ("errors", MetaValue::Data(Value::Array(errors))),
    ])
}
