//! `src/core/bootstrap-stages.test.ts`: the embedding check and the knowledge stage.

#![allow(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::string_slice,
    clippy::type_complexity
)]

#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
#[path = "w10_itg1_bootstrap_stages_support/mod.rs"]
mod support;
#[path = "w10_boot3_support/mod.rs"]
mod w10_boot3_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::bootstrap_providers::is_transient_embedding_verification_error;
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, EmbeddingState, KnowledgeStageDeps, LearningResult, RagResult,
};
use sb_app::core::bootstrap_stages::stage_knowledge::initialize_knowledge_stage;
use sb_app::core::bootstrap_stages::stage_providers::{
    VerifiedEmbedder, verify_embedding_provider_connection,
};
use sb_contracts::AppError;
use sb_contracts::learning::types::DEFAULT_LEARNING_CONFIG;
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline};
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_js::JsString;
use sb_learning::learning::pipeline::learning_pipeline::LearningPipeline;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_log::Level;
use sb_retrieval::rag::embeddings::embedding_cache::{
    CachedEmbeddingProvider, CachedEmbeddingProviderOptions,
};
use support::messages;
use w10_boot3_support::{TempDir, resolved, run};

/// A provider whose every embedding fails with `.0`.
struct Failing(&'static str);

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Failing {
    fn name(&self) -> String {
        "failing".to_owned()
    }
    fn dimensions(&self) -> f64 {
        4.0
    }
    async fn embed(&self, _: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        Err(AppError::new(self.0))
    }
}

impl VerifiedEmbedder for Failing {
    fn adopt_measured_dimensions(&self, dimensions: f64) {
        panic!("nothing was measured, yet {dimensions} was adopted")
    }
}

/// Declares 16 dimensions and returns 32.
struct Wider;

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Wider {
    fn name(&self) -> String {
        "ollama:invented-embedding".to_owned()
    }
    fn dimensions(&self) -> f64 {
        16.0
    }
    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        Ok(EmbeddingBatch {
            embeddings: texts.iter().map(|_| vec![0.1; 32]).collect(),
            usage: EmbeddingUsage {
                total_tokens: 1.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

fn active(configured: &str, dimensions: Option<f64>) -> BootstrapEmbeddingStatus {
    BootstrapEmbeddingStatus {
        state: EmbeddingState::Active,
        rag_enabled: true,
        configured_provider: configured.to_owned(),
        configured_model: None,
        configured_dimensions: None,
        resolved_provider_name: None,
        resolution_source: None,
        active_dimensions: dimensions,
        verified: false,
        using_hash_fallback: false,
        notice: None,
    }
}

#[test]
fn keeps_live_embeddings_active_for_transient_verification_failures() {
    run(async {
        let dir = TempDir::new().unwrap();
        let logger = stage::logger(&resolved(&dir));
        let provider = Rc::new(Failing("fetch failed"));
        let result = verify_embedding_provider_connection(
            Some(provider.clone()),
            active("auto", None),
            logger,
            is_transient_embedding_verification_error,
        )
        .await;

        assert!(Rc::ptr_eq(
            result.cached_embedding_provider.as_ref().unwrap(),
            &provider
        ));
        let status = result.embedding_status;
        assert!(status.state == EmbeddingState::Active);
        assert!(!status.verified);
        assert!(!status.using_hash_fallback);
        assert!(status.notice.unwrap().contains("retrying on demand"));
    });
}

#[test]
fn adopts_the_size_the_provider_s_vectors_really_have_and_says_so() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let logger = stage::logger(&root);
        // The cache writes to the process's logger, as the original's case sets one up.
        sb_log::logger::create_logger_with_console(
            "error",
            &format!("{root}/verify-size.log"),
            Box::new(std::io::sink()),
        )
        .unwrap();
        let provider = Rc::new(CachedEmbeddingProvider::new(
            Rc::new(Wider),
            CachedEmbeddingProviderOptions {
                persist_path: Some(format!("{root}/embedding-cache")),
                ..Default::default()
            },
        ));
        let result = verify_embedding_provider_connection(
            Some(provider.clone()),
            active("ollama", Some(16.0)),
            logger,
            is_transient_embedding_verification_error,
        )
        .await;

        assert!(Rc::ptr_eq(
            result.cached_embedding_provider.as_ref().unwrap(),
            &provider
        ));
        assert_eq!(IEmbeddingProvider::dimensions(provider.as_ref()), 32.0);
        let status = result.embedding_status;
        assert!(status.verified);
        assert_eq!(status.active_dimensions, Some(32.0));
        let notice = status.notice.unwrap();
        let at = notice.find("16").unwrap();
        assert!(notice[at + 2..].contains("32"), "{notice}");
    });
}

#[test]
fn falls_back_to_hash_embeddings_for_non_transient_verification_failures() {
    run(async {
        let dir = TempDir::new().unwrap();
        let logger = stage::logger(&resolved(&dir));
        let result = verify_embedding_provider_connection(
            Some(Rc::new(Failing("OpenAI API error 401: invalid_api_key"))),
            active("openai", None),
            logger,
            is_transient_embedding_verification_error,
        )
        .await;

        assert!(result.cached_embedding_provider.is_none());
        let status = result.embedding_status;
        assert!(status.state == EmbeddingState::Degraded);
        assert!(!status.verified);
        assert!(status.using_hash_fallback);
        assert!(
            status
                .notice
                .unwrap()
                .contains("falling back to hash embeddings")
        );
        assert_eq!(messages(logger, Level::Warn).len(), 1);
    });
}

struct Index;

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Index {
    async fn initialize(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn shutdown(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn index_file(&self, _: &str, _: &str) -> Result<f64, AppError> {
        Ok(0.0)
    }
    async fn remove_file(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    async fn index_project(
        &self,
        _: &str,
        _: Option<sb_contracts::rag::traits::IndexProjectOptions>,
    ) -> Result<sb_contracts::rag::types::IndexingStats, AppError> {
        Err(AppError::new("not indexed here"))
    }
    async fn search(
        &self,
        _: &JsString,
        _: Option<sb_contracts::rag::types::SearchOptions>,
    ) -> Result<Vec<sb_contracts::rag::types::SearchResult>, AppError> {
        Ok(Vec::new())
    }
    fn format_context(
        &self,
        _: &[sb_contracts::rag::types::SearchResult],
        _: Option<&sb_contracts::rag::types::ContextBudget>,
    ) -> Result<JsString, AppError> {
        Ok(JsString::from(""))
    }
    fn get_stats(&self) -> Result<sb_contracts::rag::types::IndexingStats, AppError> {
        Err(AppError::new("not indexed here"))
    }
}

#[test]
fn aggregates_rag_and_learning_notices_in_the_knowledge_stage() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let storage = LearningStorage::new(
            sb_sqlite::Db::spawn().unwrap(),
            format!("{root}/learning.db"),
        );
        storage.initialize().unwrap();
        let learning = Rc::new(
            LearningPipeline::new(storage, DEFAULT_LEARNING_CONFIG.clone(), None, None, None)
                .unwrap(),
        );
        let index: Rc<dyn IRAGPipeline> = Rc::new(Index);
        let given: Rc<RefCell<(Rc<dyn IRAGPipeline>, Rc<LearningPipeline>)>> =
            Rc::new(RefCell::new((index.clone(), learning.clone())));
        let (rag, learnt) = (given.clone(), given);
        let deps = KnowledgeStageDeps::<Failing> {
            initialize_rag: Box::new(move |_, _| {
                let pipeline = rag.borrow().0.clone();
                Box::pin(async move {
                    Ok(RagResult {
                        pipeline: Some(pipeline),
                        cached_provider: None,
                        notice: Some("rag notice".to_owned()),
                    })
                })
            }),
            initialize_learning: Box::new(move |_, _, _| {
                let pipeline = learnt.borrow().1.clone();
                Box::pin(async move {
                    Ok(LearningResult {
                        pipeline: Some(pipeline),
                        notices: vec!["learning notice".to_owned()],
                        ..LearningResult::default()
                    })
                })
            }),
        };
        let result = initialize_knowledge_stage(
            Rc::new(stage::config(&root, &[])),
            None,
            vec!["provider notice".to_owned()],
            None,
            Rc::new(deps),
        )
        .await
        .unwrap();

        assert!(Rc::ptr_eq(result.rag_pipeline.as_ref().unwrap(), &index));
        assert!(Rc::ptr_eq(
            result.learning_result.pipeline.as_ref().unwrap(),
            &learning
        ));
        assert_eq!(
            result.startup_notices,
            ["provider notice", "rag notice", "learning notice"]
        );
    });
}
