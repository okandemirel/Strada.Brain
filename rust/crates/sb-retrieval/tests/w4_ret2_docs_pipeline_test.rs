//! `src/rag/docs/doc-rag-pipeline.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::fs;
use std::rc::Rc;

use hashlink::LinkedHashSet;
use sb_contracts::AppError;
use sb_contracts::rag::docs::doc_rag_interface::PackageRoot;
use sb_contracts::rag::traits::{IEmbeddingProvider, IVectorStore};
use sb_contracts::rag::types::{
    ChunkBody, EmbeddingBatch, EmbeddingUsage, IndexedFile, VectorEntry, VectorSearchHit,
};
use sb_js::JsString;
use sb_replay::TempDir;
use sb_retrieval::rag::docs::DocRAGPipeline;
use support::run;

#[derive(Default)]
struct Memory {
    entries: RefCell<Vec<VectorEntry>>,
}

impl Memory {
    fn size(&self) -> usize {
        self.entries.borrow().len()
    }

    fn ids(&self) -> Vec<String> {
        self.entries.borrow().iter().map(|e| e.id.clone()).collect()
    }
}

#[async_trait::async_trait(?Send)]
impl IVectorStore for Memory {
    async fn initialize(&self) -> Result<(), AppError> {
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        Ok(())
    }

    async fn upsert(&self, added: Vec<VectorEntry>) -> Result<(), AppError> {
        let mut entries = self.entries.borrow_mut();
        for e in added {
            match entries.iter_mut().find(|o| o.id == e.id) {
                Some(held) => *held = e,
                None => entries.push(e),
            }
        }
        Ok(())
    }

    async fn remove(&self, ids: Vec<String>) -> Result<(), AppError> {
        self.entries.borrow_mut().retain(|e| !ids.contains(&e.id));
        Ok(())
    }

    async fn remove_by_file(&self, file_path: &str) -> Result<(), AppError> {
        self.entries
            .borrow_mut()
            .retain(|e| e.chunk.base.file_path != file_path);
        Ok(())
    }

    async fn search(&self, _v: &[f64], _k: f64) -> Result<Vec<VectorSearchHit>, AppError> {
        Ok(Vec::new())
    }

    fn count(&self) -> Result<f64, AppError> {
        Ok(self.size() as f64)
    }

    fn has(&self, id: &str) -> Result<bool, AppError> {
        Ok(self.entries.borrow().iter().any(|e| e.id == id))
    }

    fn get_file_chunk_ids(&self, file_path: &str) -> Result<Vec<String>, AppError> {
        Ok(self
            .entries
            .borrow()
            .iter()
            .filter(|e| e.chunk.base.file_path == file_path)
            .map(|e| e.id.clone())
            .collect())
    }

    fn list_indexed_files(&self) -> Option<Result<Vec<IndexedFile>, AppError>> {
        let paths: LinkedHashSet<String> = self
            .entries
            .borrow()
            .iter()
            .map(|e| e.chunk.base.file_path.clone())
            .collect();
        Some(Ok(paths
            .into_iter()
            .map(|file_path| IndexedFile {
                file_path,
                file_content_hash: None,
            })
            .collect()))
    }
}

/// Fails its first `failures` calls.
struct Fake {
    failures: Cell<u32>,
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Fake {
    fn name(&self) -> String {
        "fake".to_owned()
    }

    fn dimensions(&self) -> f64 {
        4.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        if self.failures.get() > 0 {
            self.failures.set(self.failures.get() - 1);
            return Err(AppError::new("provider down"));
        }
        Ok(EmbeddingBatch {
            embeddings: texts.iter().map(|_| vec![0.1, 0.2, 0.3, 0.4]).collect(),
            usage: EmbeddingUsage {
                total_tokens: 0.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

fn pipeline(store: &Rc<Memory>, failures: u32) -> DocRAGPipeline {
    let embedder = Rc::new(Fake {
        failures: Cell::new(failures),
    });
    DocRAGPipeline::new(embedder, store.clone())
}

fn package(dir: &TempDir, version: &str) -> PackageRoot {
    PackageRoot {
        name: "strada.core".to_owned(),
        path: dir.path(),
        version: version.to_owned(),
    }
}

fn readme(sections: usize) -> String {
    let parts: Vec<String> = (0..sections)
        .map(|i| format!("# Section {i}\n\nBody of section {i}.\n"))
        .collect();
    parts.join("\n")
}

/// DocRAGPipeline keeps the doc store in step with the sources (MEM-12).
fn with_dir<F: Future<Output = ()> + 'static>(body: impl FnOnce(TempDir) -> F + 'static) {
    let dir = TempDir::new().unwrap();
    run(async move { body(dir).await });
}

#[test]
fn drops_the_previous_version_s_chunks_after_an_upgrade() {
    with_dir(|dir| async move {
        fs::write(dir.join("README.md"), readme(3)).unwrap();
        let store = Rc::new(Memory::default());
        let pipeline = pipeline(&store, 0);
        pipeline
            .index_package(&package(&dir, "1.0.0"))
            .await
            .unwrap();
        let first = store.ids();
        assert!(!first.is_empty());

        // Same text, new version: the ids change, so the old ones must go.
        pipeline
            .index_package(&package(&dir, "1.1.0"))
            .await
            .unwrap();

        let versions: BTreeSet<String> = store
            .entries
            .borrow()
            .iter()
            .map(|e| match &e.chunk.body {
                ChunkBody::FrameworkDoc(doc) => doc.package_version.clone(),
                other => panic!("not a framework doc chunk: {other:?}"),
            })
            .collect();
        assert_eq!(versions, BTreeSet::from(["1.1.0".to_owned()]));
        let now = store.ids();
        for id in &first {
            assert!(!now.contains(id));
        }
    });
}

#[test]
fn removes_the_sections_a_shrunk_document_lost() {
    with_dir(|dir| async move {
        let package = package(&dir, "1.0.0");
        fs::write(dir.join("README.md"), readme(5)).unwrap();
        let store = Rc::new(Memory::default());
        let pipeline = pipeline(&store, 0);
        pipeline.index_package(&package).await.unwrap();
        let before = store.size();

        fs::write(dir.join("README.md"), readme(2)).unwrap();
        pipeline.index_package(&package).await.unwrap();
        assert!(store.size() < before);
        assert_eq!(store.size(), 2);
    });
}

#[test]
fn retries_a_file_whose_embedding_failed() {
    with_dir(|dir| async move {
        let package = package(&dir, "1.0.0");
        fs::write(dir.join("README.md"), readme(2)).unwrap();
        let store = Rc::new(Memory::default());
        let pipeline = pipeline(&store, 1);

        pipeline.index_package(&package).await.unwrap();
        assert_eq!(store.size(), 0);
        pipeline.index_package(&package).await.unwrap();
        assert_eq!(store.size(), 2);
    });
}

#[test]
fn forgets_the_chunks_of_a_file_that_was_deleted() {
    with_dir(|dir| async move {
        let package = package(&dir, "1.0.0");
        fs::write(dir.join("README.md"), readme(1)).unwrap();
        fs::write(dir.join("GUIDE.md"), readme(2)).unwrap();
        let store = Rc::new(Memory::default());
        let pipeline = pipeline(&store, 0);
        pipeline.index_package(&package).await.unwrap();

        fs::remove_file(dir.join("GUIDE.md")).unwrap();
        pipeline.index_package(&package).await.unwrap();
        assert!(
            store
                .entries
                .borrow()
                .iter()
                .all(|e| e.chunk.base.file_path.ends_with("README.md"))
        );
    });
}
