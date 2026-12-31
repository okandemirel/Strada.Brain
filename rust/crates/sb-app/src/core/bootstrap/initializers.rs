//! The auth, RAG and learning initializers at the end of `core/bootstrap.ts`.

use std::cell::RefCell;
use std::rc::Rc;

use sb_config::config::config_types::Config;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::core::event_bus::{LearningEvent, typed_event_bus};
use sb_contracts::learning::types::{DEFAULT_LEARNING_CONFIG, LearningConfig};
use sb_contracts::rag::rag_interface::IRAGPipeline;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::IndexingStats;
use sb_js::json::{Object, Value};
use sb_learning::learning::hooks::error_learning_hooks::ErrorLearningHooks;
use sb_learning::learning::intervention::intervention_engine::InterventionEngine;
use sb_learning::learning::matching::pattern_matcher::{
    PatternMatcher, PatternMatcherOptions, embedder_from_provider,
};
use sb_learning::learning::pipeline::learning_pipeline::{LearningPipeline, SettlementBarrier};
use sb_learning::learning::pipeline::learning_queue::{
    EnqueueOptions, LearningQueue, LearningQueueOptions,
};
use sb_learning::learning::scoring::confidence_scorer::{ConfidenceScorer, ConfidenceScorerConfig};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_learning::learning::storage::migrations::MigrationRunner;
use sb_learning::learning::storage::migrations::cross_session_provenance_001::migration_001_cross_session_provenance;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_log::runtime_paths::Env;
use sb_retrieval::rag::embeddings::embedding_cache::CachedEmbeddingProvider;
use sb_retrieval::rag::rag_pipeline::CodeStore;
use sb_retrieval::rag::rag_pipeline::{HnswOverrides, RAGPipeline, RAGPipelineConfig};
use sb_retrieval::rag::vector_store::FileVectorStore;
use sb_rt::{BusListener, Handled, start, yield_now};
use sb_security::security::auth::{AuthManager, AuthOptions};
use sb_sqlite::Db;
use sb_values::channels::channel_spec::parse_channel_spec;
use sb_values::common::constants::LEARNING_DEFAULTS;

use crate::core::bootstrap_stages::bootstrap_stages_types::{LearningResult, RagResult};
use crate::core::promise::resolved;

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

pub fn initialize_auth(
    config: &Config,
    channel_type: &str,
    logger: &'static Logger,
) -> Rc<AuthManager> {
    // A spec may name several channels ("web,telegram"); warn for each member.
    let members = parse_channel_spec(Some(channel_type));
    let has = |name: &str| members.iter().any(|member| member.as_str() == name);
    let telegram: Vec<i64> = config
        .telegram
        .allowed_user_ids
        .iter()
        .map(|id| *id as i64)
        .collect();
    if has("telegram") && telegram.is_empty() {
        let _ = logger.warn(
            "ALLOWED_TELEGRAM_USER_IDS is empty — all Telegram users will be denied access",
            None,
        );
    }
    let discord_ids: std::collections::HashSet<String> =
        config.discord.allowed_user_ids.iter().cloned().collect();
    let discord_roles: std::collections::HashSet<String> =
        config.discord.allowed_role_ids.iter().cloned().collect();
    if has("discord") && discord_ids.is_empty() && discord_roles.is_empty() {
        let _ = logger.warn(
            "ALLOWED_DISCORD_USER_IDS and ALLOWED_DISCORD_ROLE_IDS are empty — all Discord users will be denied access",
            None,
        );
    }
    Rc::new(AuthManager::new(
        &telegram,
        AuthOptions {
            allowed_discord_ids: discord_ids,
            allowed_discord_roles: discord_roles,
        },
    ))
}

/// `chunks.length` of whatever the file parsed to; `None` is the throw of a `null`.
fn js_length(value: &Value) -> Option<Option<f64>> {
    match value {
        Value::Null => None,
        Value::Array(items) => Some(Some(items.len() as f64)),
        Value::String(text) => Some(Some(text.len() as f64)),
        Value::Object(members) => Some(match members.get("length") {
            Some(Value::Number(n)) => Some(*n),
            _ => None,
        }),
        _ => Some(None),
    }
}

fn stats_meta(stats: &IndexingStats) -> Option<Meta> {
    let errors = stats
        .errors
        .iter()
        .map(|error| {
            let mut out = Object::new();
            out.insert("filePath", Value::from(error.file_path.as_str()));
            out.insert("error", Value::String(error.error.clone()));
            if let Some(line) = error.line {
                out.insert("line", line);
            }
            Value::Object(out)
        })
        .collect();
    meta([
        ("totalFiles", stats.total_files.into()),
        ("totalChunks", stats.total_chunks.into()),
        ("indexedAt", stats.indexed_at.into()),
        ("durationMs", stats.duration_ms.into()),
        ("changedFiles", stats.changed_files.into()),
        ("errors", Value::Array(errors)),
    ])
}

/// Removes a stored index whose dimensions are not the provider's.
async fn drop_mismatched_index(dir: &str, dimensions: f64, logger: &'static Logger) {
    let chunks_path = sb_js::path::join(&[dir, "chunks.json"]);
    let vectors_path = sb_js::path::join(&[dir, "vectors.bin"]);
    if !std::path::Path::new(&chunks_path).exists() || !std::path::Path::new(&vectors_path).exists()
    {
        return;
    }
    // If the data cannot be read, the vector store handles it.
    let Ok(vectors) = std::fs::read(&vectors_path) else {
        return;
    };
    let Ok(raw) = std::fs::read(&chunks_path) else {
        return;
    };
    let Ok(chunks) = sb_js::json::parse(&String::from_utf8_lossy(&raw)) else {
        return;
    };
    let Some(Some(length)) = js_length(&chunks) else {
        return;
    };
    if length > 0.0 && !vectors.is_empty() {
        let stored = vectors.len() as f64 / 4.0 / length;
        if stored != dimensions {
            let _ = logger.warn(
                format!(
                    "RAG: dimension mismatch (stored: {}, provider: {}). Clearing vector index for re-indexing.",
                    sb_js::number::number_to_string(stored),
                    sb_js::number::number_to_string(dimensions),
                ),
                None,
            );
            // `await import("node:fs")`.
            yield_now().await;
            if std::fs::remove_file(&chunks_path).is_err() {
                return;
            }
            let _ = std::fs::remove_file(&vectors_path);
        }
    }
}

pub async fn initialize_rag(
    config: Rc<Config>,
    logger: &'static Logger,
    env: Rc<Env>,
    cached: Option<Rc<CachedEmbeddingProvider>>,
    // Takes the pipeline as its own type, which the documentation wrapper needs.
    code_pipeline: Rc<RefCell<Option<RAGPipeline>>>,
) -> RagResult<CachedEmbeddingProvider> {
    let empty = |notice: Option<String>| RagResult {
        pipeline: None,
        cached_provider: None,
        notice,
    };
    if !config.rag.enabled {
        let _ = logger.info("RAG: disabled by configuration", None);
        return empty(None);
    }
    let Some(cached) = cached else {
        // No provider was resolved upstream: RAG cannot function.
        let notice =
            "RAG disabled: no embedding provider available. Semantic code search is unavailable.";
        let _ = logger.warn("RAG: disabled — no embedding provider available", None);
        return empty(Some(notice.to_owned()));
    };

    let dir = sb_js::path::join(&[&config.memory.db_path, "vectors"]);
    let dimensions = cached.dimensions();
    let vector_store = FileVectorStore::new(&dir, dimensions);
    drop_mismatched_index(&dir, dimensions, logger).await;

    // HNSW configuration from environment or defaults.
    let number = |name: &str, default: &str| {
        Some(sb_js::number::parse_int(
            env.get(name).map(String::as_str).unwrap_or(default),
            10,
        ))
    };
    let hnsw_config = HnswOverrides {
        m: number("HNSW_M", "16"),
        ef_construction: number("HNSW_EF_CONSTRUCTION", "200"),
        ef_search: number("HNSW_EF_SEARCH", "128"),
        max_elements: number("HNSW_MAX_ELEMENTS", "100000"),
    };
    let use_hnsw = env.get("HNSW_DISABLED").map(String::as_str) != Some("true");
    let pipeline = RAGPipeline::new(
        cached.clone() as Rc<dyn IEmbeddingProvider>,
        CodeStore::File(vector_store),
        RAGPipelineConfig {
            use_hnsw: Some(use_hnsw),
            hnsw_config,
            context_max_tokens: Some(config.rag.context_max_tokens),
        },
    );
    let opened = {
        let pipeline = pipeline.clone();
        start(async move { IRAGPipeline::initialize(&pipeline).await }).await
    };
    if let Err(error) = opened {
        let notice =
            "RAG disabled: embedding initialization failed. Semantic code search is unavailable.";
        let _ = logger.warn(
            "RAG initialization failed",
            meta([("error", error.message.as_str().into())]),
        );
        return empty(Some(notice.to_owned()));
    }

    let _ = logger.info(
        "RAG pipeline initialized",
        meta([
            ("provider", cached.name().as_str().into()),
            ("dimensions", dimensions.into()),
            ("hnsw", pipeline.is_using_hnsw().into()),
        ]),
    );

    // Background indexing.
    {
        let pipeline = pipeline.clone();
        let root = config.unity_project_path.clone();
        drop(start(async move {
            match IRAGPipeline::index_project(&pipeline, &root, None).await {
                Ok(stats) => {
                    let _ = logger.info("Initial RAG indexing complete", stats_meta(&stats));
                }
                Err(error) => {
                    let _ = logger.warn(
                        "Initial RAG indexing failed",
                        meta([("error", error.message.as_str().into())]),
                    );
                }
            }
        }));
    }

    *code_pipeline.borrow_mut() = Some(pipeline.clone());
    RagResult {
        pipeline: Some(Rc::new(pipeline)),
        cached_provider: Some(cached),
        notice: None,
    }
}

struct Built {
    result: LearningResult,
}

async fn build_learning(
    config: &Config,
    logger: &'static Logger,
    embedder: Option<Rc<CachedEmbeddingProvider>>,
    strada_deps: Option<Rc<StradaDepsStatus>>,
    db: Db,
    notices: &mut Vec<String>,
) -> Result<Built, String> {
    let db_path = sb_js::path::join(&[&config.memory.db_path, "learning.db"]);
    let storage = LearningStorage::new(db, db_path.as_str());
    storage.initialize().map_err(|e| e.to_string())?;

    // Cross-session migrations, degrading gracefully.
    if let Some((db, handle)) = storage.get_database() {
        let runner = MigrationRunner::new(db, handle, db_path.as_str());
        match runner.run(vec![migration_001_cross_session_provenance()]) {
            Ok(result) => {
                if !result.applied.is_empty() {
                    let applied = result
                        .applied
                        .iter()
                        .map(|name| Value::from(name.as_str()))
                        .collect();
                    let _ = logger.info(
                        "Learning DB migrations applied",
                        meta([("applied", Value::Array(applied))]),
                    );
                }
            }
            Err(error) => {
                let _ = logger.warn(
                    "Learning DB migration failed, cross-session features degraded",
                    meta([("error", error.to_string().as_str().into())]),
                );
            }
        }
    }

    // The bus is made before the pipeline so that it can be injected.
    let event_bus = typed_event_bus::<LearningEvent>();
    let queue = LearningQueue::new(LearningQueueOptions::default());

    if embedder.is_none() {
        let notice = "Instinct embeddings disabled: learning continues with lexical matching only.";
        notices.push(notice.to_owned());
        let _ = logger.warn(
            "Learning initialized without embedding provider; semantic instinct features disabled",
            None,
        );
    }
    let provider = embedder.map(|p| p as Rc<dyn IEmbeddingProvider>);

    let settings = &config.learning_pipeline_v2;
    let pipeline = LearningPipeline::new(
        storage.clone(),
        LearningConfig {
            db_path: db_path.clone(),
            enabled: LEARNING_DEFAULTS.enabled,
            batch_size: settings.detection_window_size,
            detection_interval_ms: settings.periodic_extraction_interval,
            evolution_interval_ms: LEARNING_DEFAULTS.evolution_interval_ms,
            min_confidence_for_creation: LEARNING_DEFAULTS.min_confidence_for_creation,
            max_instincts: settings.max_instincts,
            ..DEFAULT_LEARNING_CONFIG.clone()
        },
        provider.clone(),
        Some(config.bayesian.clone()),
        Some(event_bus.clone()),
    )
    .map_err(|e| e.to_string())?;

    pipeline.start(strada_deps.map(|deps| (*deps).clone()));

    // `await import("../learning/intervention/intervention-engine.js")`.
    yield_now().await;
    let intervention = InterventionEngine::new(storage.clone());

    // The retrieval matcher gets the same provider the pipeline embeds every instinct with.
    let matcher = PatternMatcher::new(
        storage.clone(),
        PatternMatcherOptions {
            event_bus: Some(Rc::new(event_bus.clone())),
            embedder: provider.map(embedder_from_provider),
        },
    );
    let scorer = ConfidenceScorer::new(ConfidenceScorerConfig {
        confidence_weights: Some(settings.confidence_weights.clone()),
        prior_alpha: None,
        prior_beta: None,
    });
    let hooks = ErrorLearningHooks::new(pipeline.clone(), matcher.clone(), scorer, storage.clone());
    // The engine the original builds around them turns them on; the engine itself is left out.
    hooks.enable();

    // Tool results reach the pipeline through the serial queue.
    {
        let (queue, pipeline) = (queue.clone(), pipeline.clone());
        let listener: BusListener<LearningEvent> = Rc::new(move |event| {
            if let LearningEvent::ToolResult(event) = event {
                let (pipeline, event) = (pipeline.clone(), event.clone());
                queue.enqueue(
                    Box::new(move || {
                        start(async move {
                            pipeline
                                .handle_tool_result(event)
                                .await
                                .map_err(|e| sb_contracts::AppError::new(e.to_string()))
                        })
                    }),
                    EnqueueOptions::default(),
                );
            }
            Handled::Done(Ok(()))
        });
        event_bus.on("tool:result", &listener);
    }

    // Terminal settlement goes on the same queue, behind the tool events of its run.
    {
        let queue = queue.clone();
        let barrier: SettlementBarrier = Rc::new(move |task, options| {
            Ok(Some(queue.enqueue(
                Box::new(move || resolved(task())),
                EnqueueOptions {
                    durable: true,
                    label: Some(options.label),
                    on_abandoned: Some(options.on_abandoned),
                },
            )))
        });
        pipeline.set_settlement_barrier(barrier);
    }

    let stats = pipeline.get_stats().map_err(|e| e.to_string())?;
    let mut shown = Object::new();
    for (name, value) in [
        ("instinctCount", stats.instinct_count),
        ("activeInstinctCount", stats.active_instinct_count),
        ("trajectoryCount", stats.trajectory_count),
        ("errorPatternCount", stats.error_pattern_count),
        ("observationCount", stats.observation_count),
        (
            "unprocessedObservationCount",
            stats.unprocessed_observation_count,
        ),
        ("runtimeArtifactCount", stats.runtime_artifact_count),
        (
            "activeRuntimeArtifactCount",
            stats.active_runtime_artifact_count,
        ),
    ] {
        shown.insert(name, value);
    }
    let _ = logger.info(
        "Learning pipeline initialized",
        meta([
            ("dbPath", db_path.as_str().into()),
            ("stats", Value::Object(shown)),
        ]),
    );

    Ok(Built {
        result: LearningResult {
            pipeline: Some(Rc::new(pipeline)),
            storage: Some(storage),
            pattern_matcher: Some(Rc::new(matcher)),
            error_learning_hooks: Some(Rc::new(hooks)),
            event_bus: Some(event_bus),
            learning_queue: Some(Rc::new(queue)),
            intervention_engine: Some(Rc::new(intervention)),
            notices: Vec::new(),
        },
    })
}

pub async fn initialize_learning(
    config: Rc<Config>,
    logger: &'static Logger,
    embedder: Option<Rc<CachedEmbeddingProvider>>,
    strada_deps: Option<Rc<StradaDepsStatus>>,
    db: Db,
) -> LearningResult {
    let mut notices = Vec::new();
    match build_learning(&config, logger, embedder, strada_deps, db, &mut notices).await {
        Ok(built) => LearningResult {
            notices,
            ..built.result
        },
        Err(error) => {
            let notice = "Learning pipeline disabled: startup initialization failed. Core chat remains available.";
            notices.push(notice.to_owned());
            let _ = logger.warn(
                "Learning pipeline initialization failed",
                meta([("error", error.as_str().into())]),
            );
            LearningResult {
                notices,
                ..LearningResult::default()
            }
        }
    }
}
