//! Which store the pipeline writes to, how it is opened, and what it already holds.

use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::rag::traits::IVectorStore;
use sb_js::json::{Object, Value};
use sb_log::MetaValue;
use sb_rt::start;

use super::{RAGPipeline, logged, logger};
use crate::rag::error::meta;
use crate::rag::fsx;
use crate::rag::hnsw::hnsw_vector_store::create_hnsw_vector_store;
use crate::rag::vector_store::FileVectorStore;

/// Recorded for a file whose hash the store cannot report. It matches no digest, so the file is
/// indexed again, and is still known to the sweep of deleted files.
const UNKNOWN_FILE_HASH: &str = "unknown";

/// The store the pipeline was given. Only a [`FileVectorStore`] has a folder an HNSW index can
/// be opened in.
#[derive(Clone)]
pub enum CodeStore {
    File(FileVectorStore),
    Other(Rc<dyn IVectorStore>),
}

impl CodeStore {
    pub(super) fn as_store(&self) -> Rc<dyn IVectorStore> {
        match self {
            Self::File(store) => Rc::new(store.clone()),
            Self::Other(store) => store.clone(),
        }
    }
}

impl RAGPipeline {
    pub(super) async fn open(&self) -> Result<(), AppError> {
        let store_path = match &self.0.vector_store {
            CodeStore::File(store) if self.0.state.borrow().use_hnsw => {
                Some(store.store_path().to_owned()).filter(|p| !p.is_empty())
            }
            _ => None,
        };
        match store_path {
            Some(store_path) => {
                let pipeline = self.clone();
                start(async move { pipeline.initialize_hnsw(store_path).await }).await?;
            }
            None => self.initialize_given().await?,
        }
        self.rebuild_file_hashes()
    }

    async fn initialize_given(&self) -> Result<(), AppError> {
        let store = self.0.vector_store.as_store();
        start(async move { store.initialize().await }).await
    }

    /// A boot has to know what the index already has: the hash each chunk was stamped with.
    fn rebuild_file_hashes(&self) -> Result<(), AppError> {
        let Some(indexed) = self.store().list_indexed_files() else {
            return logged(logger()?.debug(
                "[RAGPipeline] Store cannot list indexed files; every file will be re-indexed",
                None,
            ));
        };

        let mut rebuilt = LinkedHashMap::new();
        let mut unknown = 0.0;
        for entry in indexed? {
            if entry.file_path.is_empty() {
                continue;
            }
            if entry.file_content_hash.is_none() {
                unknown += 1.0;
            }
            let hash = entry
                .file_content_hash
                .unwrap_or_else(|| UNKNOWN_FILE_HASH.to_owned());
            rebuilt.replace(entry.file_path, hash);
        }

        let files = rebuilt.len() as f64;
        self.0.state.borrow_mut().file_hashes = rebuilt;
        logged(logger()?.info(
            "[RAGPipeline] Recovered indexed-file hashes from the store",
            meta([
                ("files", MetaValue::from(files)),
                ("unknownHashes", MetaValue::from(unknown)),
            ]),
        ))
    }

    async fn initialize_hnsw(&self, store_path: String) -> Result<(), AppError> {
        if let Err(error) = self.open_hnsw(&store_path).await {
            logged(logger()?.warn(
                "[RAGPipeline] HNSW initialization failed, falling back to legacy store",
                meta([("error", error.message.as_str().into())]),
            ))?;
            self.0.state.borrow_mut().use_hnsw = false;
            self.initialize_given().await?;
        }
        Ok(())
    }

    async fn open_hnsw(&self, store_path: &str) -> Result<(), AppError> {
        let hnsw_path = fsx::join(&[store_path, "hnsw"]);
        let legacy_vectors = fsx::join(&[store_path, "vectors.bin"]);
        let legacy_chunks = fsx::join(&[store_path, "chunks.json"]);
        let index_path = fsx::join(&[&hnsw_path, "hnsw.index"]);

        let exists = fsx::exists(&index_path);
        let legacy = fsx::exists(&legacy_vectors) && fsx::exists(&legacy_chunks);
        // The store loads, migrates or starts an index by itself; only the line differs.
        let line = if exists {
            "[RAGPipeline] Loading existing HNSW index"
        } else if legacy {
            "[RAGPipeline] Migrating to HNSW index"
        } else {
            "[RAGPipeline] Creating new HNSW index"
        };
        logged(logger()?.info(line, None))?;

        let dimensions = self.0.embedding_provider.dimensions();
        let overrides = self.0.config.hnsw_config;
        let mut config = Object::new();
        for (key, value) in [
            ("dimensions", dimensions),
            ("maxElements", overrides.max_elements.unwrap_or(100_000.0)),
            ("M", overrides.m.unwrap_or(16.0)),
            ("efConstruction", overrides.ef_construction.unwrap_or(200.0)),
            ("efSearch", overrides.ef_search.unwrap_or(128.0)),
        ] {
            config.insert(key, Value::Number(value));
        }
        config.insert("metric", Value::String("cosine".into()));
        let path = hnsw_path.clone();
        let store = start(async move { create_hnsw_vector_store(&path, &config).await }).await?;
        self.0.state.borrow_mut().hnsw_store = Some(Rc::new(store));

        logged(logger()?.info(
            "[RAGPipeline] HNSW initialized",
            meta([
                (
                    "dimensions",
                    MetaValue::from(self.0.embedding_provider.dimensions()),
                ),
                ("storePath", hnsw_path.as_str().into()),
            ]),
        ))
    }
}
