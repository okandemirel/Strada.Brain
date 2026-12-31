//! `agents/multi/delegation/delegation-root-deps-measure.test.ts`: what each root dependency
//! changes about a delegated run, measured. The real manager, orchestrator, runner, memory, limiter,
//! decomposer, policy and persona; the model is scripted.
//!
//! Stand-ins: the retrieval crate is no dependency of this one, so the pipelines are [`Rag`]; the
//! memory manager is watched through [`Watched`]; the retriever's asks are counted by the
//! retrieval metric each one writes.
#![allow(clippy::unwrap_used)]

mod delt1_runs;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use delt1_runs::learning::{seed, storage};
use delt1_runs::{Model, Rig, Say, Tool, answer, factory, read_only, run};
use sb_agent::agents::orchestrator::{ComplexityThreshold, OrchestratorOptions};
use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::learning::types::InstinctType;
use sb_contracts::memory::entry::*;
use sb_contracts::memory::manager::*;
use sb_contracts::memory::query::*;
use sb_contracts::memory::unified::unified_memory_interface::{
    QuantizationType, default_memory_config,
};
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline, IndexProjectOptions};
use sb_contracts::rag::types::*;
use sb_contracts::supervisor::supervisor_types::{SupervisorContext, SupervisorResult};
use sb_contracts::traits::NodeSupervisor;
use sb_goals::goals::decompose::decomposer::{DecomposerSettings, GoalDecomposer};
use sb_js::JsString;
use sb_js::json::Object;
use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, PatternMatcherOptions};
use sb_log::runtime_paths::Env;
use sb_memory::memory::unified::agentdb_adapter::AgentDbAdapter;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_orchestrate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;
use sb_prompt::agents::soul::soul_loader::{SoulLoader, SoulLoaderOptions};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_records::identity::identity_state::IdentityState;
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_security::security::dm_policy::{AutonomousPreferences, DMPolicy};
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use sb_values::common::token_estimator::estimate_text_tokens;

const PROJECT: &str = "weather-station";
const TASK: &str = "Check the north anemometer reading";
const ANSWER: &str = "The north anemometer reads 12 knots.";

/// What one delegated run did.
struct Measure {
    provider_calls: usize,
    worker_calls: usize,
    auxiliary_calls: usize,
    /// Every call's system prompt and messages, estimated with the shared estimator.
    input_tokens: f64,
    /// Input and output tokens the provider reported, summed over every call.
    billed_tokens: f64,
    /// Tokens the delegation's budget was charged with.
    metered_tokens: f64,
    content: String,
    /// The system prompt of the first worker call.
    system: String,
}

impl Measure {
    fn chars(&self) -> usize {
        self.system.encode_utf16().count()
    }
}

type SharedChange = Box<dyn Fn(&mut SharedOrchestratorDeps)>;
type OptionsChange = Rc<dyn Fn(&mut OrchestratorOptions)>;

/// What a case adds to what the delegated site is handed.
#[derive(Default)]
struct Extra {
    shared: Option<SharedChange>,
    options: Option<OptionsChange>,
    rag: Option<Rc<dyn IRAGPipeline>>,
}

impl Extra {
    fn shared(change: impl Fn(&mut SharedOrchestratorDeps) + 'static) -> Self {
        Extra {
            shared: Some(Box::new(change)),
            ..Extra::default()
        }
    }
    fn options(change: impl Fn(&mut OrchestratorOptions) + 'static) -> Self {
        Extra {
            options: Some(Rc::new(change)),
            ..Extra::default()
        }
    }
    fn rag(rag: Rc<dyn IRAGPipeline>) -> Self {
        Extra {
            rag: Some(rag),
            ..Extra::default()
        }
    }
}

struct Case {
    rig: Rig,
    model: Rc<Model>,
    /// Tool turns the delegate takes before it answers.
    tool_turns: Rc<Cell<usize>>,
}

impl Case {
    fn new() -> Self {
        let tool_turns = Rc::new(Cell::new(1));
        let turns = tool_turns.clone();
        let model = Model::new(move |call, _| {
            let transcript = call.transcript();
            if call.tools.is_empty() {
                // Tool-less calls are planning/review calls. A decomposition gets a plan.
                return if transcript.contains("Decompose this task") {
                    Say::Text(
                        r#"{"nodes":[{"id":"read","task":"Read the north anemometer","dependsOn":[]},{"id":"report","task":"Report the reading","dependsOn":["read"]}]}"#,
                    )
                } else {
                    Say::Text("OK")
                };
            }
            let done = (0..=turns.get())
                .filter(|n| transcript.contains(&format!("north-{n}: 12 knots")))
                .count();
            if done >= turns.get() {
                Say::Text(ANSWER)
            } else {
                Say::Tool(
                    "anemometer_read",
                    format!(r#"{{"station":"north-{done}"}}"#),
                )
            }
        });
        model.set_usage(|call| {
            let input =
                estimate_text_tokens(&call.system) + estimate_text_tokens(&call.transcript());
            (input, 20.0)
        });
        Case {
            rig: Rig::new(PROJECT),
            model,
            tool_turns,
        }
    }

    fn anemometer() -> Rc<dyn ITool> {
        Tool::new(
            "anemometer_read",
            "Read a weather station's anemometer.",
            r#"{"type":"object","properties":{"station":{"type":"string"}}}"#,
            |input: Object, _| {
                let station = input
                    .get("station")
                    .and_then(|s| s.as_str())
                    .map_or("north".to_owned(), JsString::to_string_lossy);
                answer(format!("{station}: 12 knots"))
            },
        )
    }

    fn metered(&self) -> f64 {
        self.rig
            .daemon_rows("SELECT tokens_in, tokens_out FROM budget_entries")
            .iter()
            .map(|row| {
                let number = |key: &str| row.get(key).and_then(|v| v.as_number()).unwrap_or(0.0);
                number("tokens_in") + number("tokens_out")
            })
            .sum()
    }

    /// One delegated run of `task`, with `extra` added.
    async fn delegate(&self, extra: Extra, task: &str) -> Measure {
        self.model.calls.borrow_mut().clear();
        let before = self.metered();
        let mut setup = self.rig.setup(PROJECT, &self.model);
        setup.parent_tools = vec![Self::anemometer()];
        setup.metadata = Rc::new(RefCell::new(read_only(&["anemometer_read"])));
        if let Some(change) = &extra.shared {
            change(&mut setup.shared);
        }
        if let Some(change) = extra.options.clone() {
            setup.factory = factory(&self.model, move |options| change(options));
        }
        setup.rag = extra.rag;
        let manager = self.rig.manager(setup);
        let result = delt1_runs::delegate(&manager, task).await.unwrap();

        let calls = self.model.calls.borrow();
        let worker: Vec<_> = calls.iter().filter(|c| !c.tools.is_empty()).collect();
        Measure {
            provider_calls: calls.len(),
            worker_calls: worker.len(),
            auxiliary_calls: calls.len() - worker.len(),
            input_tokens: calls
                .iter()
                .map(|c| estimate_text_tokens(&c.system) + estimate_text_tokens(&c.transcript()))
                .sum(),
            billed_tokens: calls.iter().map(|c| c.usage.0 + c.usage.1).sum(),
            metered_tokens: self.metered() - before,
            content: result.content.to_string_lossy(),
            system: worker
                .first()
                .map_or_else(String::new, |c| c.system.clone()),
        }
    }

    async fn base(&self) -> Measure {
        self.delegate(Extra::default(), TASK).await
    }
}

/// The root's memory: a real AgentDB holding one conversation of the user's.
async fn root_memory(case: &Case) -> Rc<AgentDbAdapter> {
    let mut config = default_memory_config();
    config.db_path = case.rig.path("memory");
    config.dimensions = 8.0;
    config.max_entries_per_tier.working = 50.0;
    config.max_entries_per_tier.ephemeral = 50.0;
    config.max_entries_per_tier.persistent = 50.0;
    config.hnsw_params.ef_construction = 50.0;
    config.hnsw_params.m = 8.0;
    config.hnsw_params.ef_search = 32.0;
    config.quantization_type = QuantizationType::None;
    config.cache_size = 10.0;
    config.enable_auto_tiering = false;
    config.ephemeral_ttl_ms = 60_000.0;
    config.embedding_provider = Some(Rc::new(|text: JsString| {
        Box::pin(async move {
            let len = text.to_string_lossy().encode_utf16().count();
            Ok((0..8).map(|i| ((len + i) % 7) as f64 / 7.0).collect())
        })
    }));
    std::fs::create_dir_all(&config.db_path).unwrap();
    let memory = AgentDbMemory::new(config, case.rig.db.clone());
    memory.initialize().await.unwrap();
    let adapter = Rc::new(AgentDbAdapter::new(memory));
    adapter
        .store_conversation(
            "owner-chat",
            &"The owner asked about the north anemometer calibration last week.".into(),
            Some(StoreConversationOptions {
                user_id: Some("owner".to_owned()),
                user_message: Some("How is the north anemometer calibrated?".into()),
                assistant_message: Some("Against the reference mast, every spring.".into()),
                ..StoreConversationOptions::default()
            }),
        )
        .await
        .unwrap()
        .unwrap();
    adapter
}

/// The memory manager, its recalls counted and what it was asked to file kept.
struct Watched {
    inner: Rc<AgentDbAdapter>,
    retrieves: Cell<usize>,
    stored: RefCell<Vec<(String, Option<String>)>>,
}

#[async_trait::async_trait(?Send)]
impl IMemoryManager for Watched {
    async fn initialize(&self) -> Result<MemoryResult<()>, AppError> {
        self.inner.initialize().await
    }

    async fn shutdown(&self) -> Result<MemoryResult<()>, AppError> {
        self.inner.shutdown().await
    }

    async fn cache_analysis(
        &self,
        analysis: StradaProjectAnalysis,
        project_path: &str,
        options: Option<CacheAnalysisOptions>,
    ) -> Result<MemoryResult<()>, AppError> {
        self.inner
            .cache_analysis(analysis, project_path, options)
            .await
    }

    async fn get_cached_analysis(
        &self,
        project_path: &str,
        max_age_ms: Option<f64>,
    ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError> {
        self.inner
            .get_cached_analysis(project_path, max_age_ms)
            .await
    }

    async fn invalidate_analysis(&self, project_path: &str) -> Result<MemoryResult<()>, AppError> {
        self.inner.invalidate_analysis(project_path).await
    }

    async fn store_conversation(
        &self,
        chat_id: &str,
        summary: &JsString,
        options: Option<StoreConversationOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        self.stored.borrow_mut().push((
            chat_id.to_owned(),
            options.as_ref().and_then(|o| o.user_id.clone()),
        ));
        self.inner
            .store_conversation(chat_id, summary, options)
            .await
    }

    async fn get_chat_history(
        &self,
        chat_id: &str,
        options: Option<ChatHistoryOptions>,
    ) -> Result<MemoryResult<Vec<ConversationMemoryEntry>>, AppError> {
        self.inner.get_chat_history(chat_id, options).await
    }

    async fn store_note(
        &self,
        content: &JsString,
        options: Option<StoreNoteOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        self.inner.store_note(content, options).await
    }

    async fn store_error(
        &self,
        error: &AppError,
        context: StoreErrorContext,
        options: Option<StoreErrorOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        self.inner.store_error(error, context, options).await
    }

    async fn resolve_error(
        &self,
        id: &str,
        resolution: &JsString,
    ) -> Result<MemoryResult<()>, AppError> {
        self.inner.resolve_error(id, resolution).await
    }

    async fn store_entry(
        &self,
        entry: NewMemoryEntry,
    ) -> Result<MemoryResult<MemoryEntry>, AppError> {
        self.inner.store_entry(entry).await
    }

    async fn get_entry(&self, id: &str) -> Result<MemoryResult<Option<MemoryEntry>>, AppError> {
        self.inner.get_entry(id).await
    }

    async fn update_entry(
        &self,
        id: &str,
        updates: Object,
    ) -> Result<MemoryResult<MemoryEntry>, AppError> {
        self.inner.update_entry(id, updates).await
    }

    async fn delete_entry(&self, id: &str) -> Result<MemoryResult<bool>, AppError> {
        self.inner.delete_entry(id).await
    }

    async fn retrieve(
        &self,
        options: RetrievalOptions,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        self.retrieves.set(self.retrieves.get() + 1);
        self.inner.retrieve(options).await
    }

    async fn retrieve_paginated(
        &self,
        options: RetrievalOptions,
        pagination: Pagination,
    ) -> Result<MemoryResult<PaginatedRetrievalResult>, AppError> {
        self.inner.retrieve_paginated(options, pagination).await
    }

    async fn retrieve_semantic(
        &self,
        query: &JsString,
        options: Option<SemanticSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        self.inner.retrieve_semantic(query, options).await
    }

    async fn retrieve_from_chat(
        &self,
        chat_id: &str,
        options: Option<ChatSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult<ConversationMemoryEntry>>>, AppError> {
        self.inner.retrieve_from_chat(chat_id, options).await
    }

    async fn archive_old_entries(&self, before: f64) -> Result<MemoryResult<f64>, AppError> {
        self.inner.archive_old_entries(before).await
    }

    async fn compact(&self) -> Result<MemoryResult<Compaction>, AppError> {
        self.inner.compact().await
    }

    fn get_stats(&self) -> Result<MemoryStats, AppError> {
        self.inner.get_stats()
    }

    fn get_health(&self) -> Result<MemoryHealth, AppError> {
        self.inner.get_health()
    }

    fn get_decay_stats(&self) -> Option<Result<DecayStats, AppError>> {
        self.inner.get_decay_stats()
    }

    async fn export(
        &self,
        options: Option<ExportOptions>,
    ) -> Result<MemoryResult<Object>, AppError> {
        self.inner.export(options).await
    }

    async fn import(&self, data: Object) -> Result<MemoryResult<f64>, AppError> {
        self.inner.import(data).await
    }
}

#[test]
fn memory_manager_recall_finds_nothing_of_the_users_and_every_run_files_the_brief_as_a_conversation()
 {
    run(async || {
        let case = Case::new();
        let base = case.base().await;
        let adapter = root_memory(&case).await;
        // The conversation is there to be recalled, by a caller no user scope excludes.
        let unscoped = RetrievalOptions {
            base: BaseRetrievalOptions::default(),
            mode: RetrievalMode::Text(TextMode {
                query: TASK.into(),
                use_tf_idf: None,
            }),
        };
        let found = adapter.retrieve(unscoped).await.unwrap().unwrap();
        assert!(!found.is_empty(), "nothing is recallable at all");
        let watched = Rc::new(Watched {
            inner: adapter.clone(),
            retrieves: Cell::default(),
            stored: RefCell::default(),
        });
        let entries = || adapter.get_stats().unwrap().total_entries;
        let before = entries();
        let manager: Rc<dyn IMemoryManager> = watched.clone();
        let with = case
            .delegate(
                Extra::options(move |o| o.memory_manager = Some(manager.clone())),
                TASK,
            )
            .await;

        // The user's conversation is scoped to the user: the delegate never sees it.
        assert!(!with.system.contains("reference mast"));
        assert!(watched.retrieves.get() > 0);
        // What it does instead: files the delegate's transcript in the user's memory DB.
        let stored = watched.stored.borrow();
        assert!(!stored.is_empty());
        assert!(
            stored
                .iter()
                .all(|(chat, user)| chat.starts_with("delegation-") && user.is_none()),
            "{stored:?}"
        );
        assert!(entries() > before);
        assert_eq!(with.content, base.content);
    });
}

/// A pipeline that answers what it is told and keeps whether each search came with an embedding.
struct Rag {
    results: Vec<SearchResult>,
    searches: RefCell<Vec<bool>>,
}

impl Rag {
    fn of(results: usize) -> Rc<Self> {
        let results = (0..results)
            .map(|i| {
                let text = format!(
                    "// Station{i}.cs\npublic sealed class Station{i} {{ public float WindKnots; }}\n"
                )
                .repeat(12);
                SearchResult {
                    chunk: Chunk {
                        base: BaseChunk {
                            id: format!("c{i}"),
                            content: JsString::from(text.as_str()),
                            content_hash: format!("h{i}"),
                            file_content_hash: None,
                            file_path: format!("Assets/Station{i}.cs"),
                            indexed_at: 0.0,
                            embedding: None,
                            read_from: Object::new(),
                        },
                        body: ChunkBody::Code(CodeFields {
                            kind: ChunkKind::from("class"),
                            start_line: 1.0,
                            end_line: 24.0,
                            symbol: None,
                            parent_symbol: None,
                            namespace: None,
                            language: "csharp".to_owned(),
                            access_modifier: None,
                            type_parameters: None,
                        }),
                    },
                    vector_score: 0.8,
                    rerank_score: None,
                    final_score: 0.8,
                    matched_keywords: None,
                    match_explanation: None,
                }
            })
            .collect();
        Rc::new(Rag {
            results,
            searches: RefCell::default(),
        })
    }

    fn formatted(&self) -> String {
        self.format_context(&self.results, None)
            .unwrap()
            .to_string_lossy()
    }
}

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Rag {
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
        _: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        self.get_stats()
    }
    async fn search(
        &self,
        _: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        let embedded = options.is_some_and(|o| o.query_embedding.is_some());
        self.searches.borrow_mut().push(embedded);
        Ok(self.results.clone())
    }
    fn format_context(
        &self,
        results: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        let sections: Vec<String> = results
            .iter()
            .map(|r| {
                format!(
                    "### {}\n{}",
                    r.chunk.base.file_path,
                    r.chunk.base.content.to_string_lossy()
                )
            })
            .collect();
        Ok(JsString::from(sections.join("\n").as_str()))
    }
    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        Ok(IndexingStats {
            total_files: 0.0,
            total_chunks: 0.0,
            indexed_at: 0.0,
            duration_ms: 0.0,
            changed_files: 0.0,
            errors: Vec::new(),
        })
    }
}

#[test]
fn rag_pipeline_one_search_per_run_its_code_context_rides_on_every_worker_call() {
    run(async || {
        let case = Case::new();
        let base = case.base().await;
        let rag = Rag::of(6);
        let with = case.delegate(Extra::rag(rag.clone()), TASK).await;

        assert_eq!(rag.searches.borrow().len(), 1);
        assert!(with.system.contains("re-retrieval:rag:start"));
        let added = with.chars() - base.chars();
        assert!(added > rag.formatted().encode_utf16().count());
        let per_call = estimate_text_tokens(&with.system) - estimate_text_tokens(&base.system);
        assert!(
            with.input_tokens - base.input_tokens > per_call * (with.worker_calls as f64 - 1.0)
        );
    });
}

/// An embedder that keeps the length of every text it is handed.
#[derive(Default)]
struct Counting(RefCell<Vec<usize>>);

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Counting {
    fn name(&self) -> String {
        "counting-embedder".to_owned()
    }
    fn dimensions(&self) -> f64 {
        8.0
    }
    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.0.borrow_mut().extend(
            texts
                .iter()
                .map(|t| t.to_string_lossy().encode_utf16().count()),
        );
        Ok(EmbeddingBatch {
            embeddings: texts.iter().map(|_| vec![0.1; 8]).collect(),
            usage: EmbeddingUsage {
                total_tokens: texts.len() as f64,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

fn embedder(counting: &Rc<Counting>) -> impl Fn(&mut OrchestratorOptions) + 'static {
    let counting = counting.clone();
    move |o| o.embedding_provider = Some(counting.clone())
}

#[test]
fn embedding_provider_one_embedding_of_the_whole_brief_per_run_read_by_nothing_a_delegate_has() {
    run(async || {
        let case = Case::new();
        let base = case.base().await;
        let counting: Rc<Counting> = Rc::default();
        let with = case
            .delegate(Extra::options(embedder(&counting)), TASK)
            .await;

        let embedded = counting.0.borrow();
        assert_eq!(embedded.len(), 1);
        assert!(embedded[0] > TASK.encode_utf16().count());
        assert_eq!(with.chars(), base.chars());
        assert_eq!(with.provider_calls, base.provider_calls);
    });
}

#[test]
fn embedding_provider_beside_rag_pipeline_passed_since_66_the_code_search_reuses_the_briefs_one_embedding()
 {
    run(async || {
        let case = Case::new();
        let rag = Rag::of(0);
        let base = case.delegate(Extra::rag(rag.clone()), TASK).await;
        let counting: Rc<Counting> = Rc::default();
        let extra = Extra {
            rag: Some(rag.clone()),
            ..Extra::options(embedder(&counting))
        };
        let with = case.delegate(extra, TASK).await;

        assert_eq!(*rag.searches.borrow(), [false, true]);
        assert_eq!(counting.0.borrow().len(), 1);
        assert_eq!(with.chars(), base.chars());
        assert_eq!(with.provider_calls, base.provider_calls);
    });
}

/// config-schema's reRetrieval defaults (`RE_RETRIEVAL_*`).
fn re_retrieval(o: &mut OrchestratorOptions) {
    o.re_retrieval_config = Some(ReRetrievalConfig {
        enabled: true,
        interval: 5.0,
        topic_shift_enabled: true,
        topic_shift_threshold: 0.4,
        max_re_retrievals: 10.0,
        timeout_ms: 5000.0,
        memory_limit: 3.0,
        rag_top_k: 6.0,
    });
}

#[test]
fn re_retrieval_config_with_the_delegates_instinct_retriever_it_re_asks_it_mid_run_alone_it_changes_nothing()
 {
    run(async || {
        let case = Case::new();
        case.tool_turns.set(7);
        let learning = storage(&case.rig);
        seed(
            &learning,
            "inst-1",
            InstinctType::UserTeaching,
            TASK,
            "Calibrate against the reference mast.",
            None,
        );
        let metrics = Rc::new(MetricsStorage::new(
            case.rig.db.clone(),
            case.rig.path("metrics.db"),
        ));
        metrics.initialize().unwrap();
        let retriever = Rc::new(InstinctRetriever::new(
            PatternMatcher::new(learning.clone(), PatternMatcherOptions::default()),
            InstinctRetrieverOptions {
                storage: Some(learning.clone()),
                metrics_recorder: Some(Rc::new(MetricsRecorder::new(metrics.clone()))),
                ..InstinctRetrieverOptions::default()
            },
        ));
        let asked = || metrics.get_retrieval_metrics(None).unwrap().len();
        let with_retriever = |reread: bool| {
            let retriever = retriever.clone();
            let mut extra = Extra::shared(move |s| s.instinct_retriever = Some(retriever.clone()));
            if reread {
                extra.options = Some(Rc::new(re_retrieval));
            }
            extra
        };
        let base_alone = case.base().await;
        let alone = case.delegate(Extra::options(re_retrieval), TASK).await;
        let base = case.delegate(with_retriever(false), TASK).await;
        let base_asks = asked();
        let with = case.delegate(with_retriever(true), TASK).await;

        assert!(asked() - base_asks > base_asks);
        assert_eq!(with.provider_calls, base.provider_calls);
        assert_eq!(alone.input_tokens, base_alone.input_tokens);
    });
}

fn limiter() -> Rc<RateLimiter> {
    Rc::new(
        RateLimiter::new(
            RateLimitOptions {
                tokens_per_day: Some(1_000_000.0),
                ..RateLimitOptions::default()
            },
            None,
        )
        .unwrap(),
    )
}

#[test]
fn rate_limiter_the_delegates_tokens_land_in_the_global_daily_counter_nothing_in_the_run_is_refused()
 {
    run(async || {
        let case = Case::new();
        let base = case.base().await;
        let rate_limiter = limiter();
        let shared = rate_limiter.clone();
        let with = case
            .delegate(
                Extra::shared(move |s| s.rate_limiter = Some(shared.clone())),
                TASK,
            )
            .await;

        assert_eq!(rate_limiter.get_snapshot().tokens_today, with.billed_tokens);
        assert_eq!(with.provider_calls, base.provider_calls);
        assert_eq!(with.input_tokens, base.input_tokens);
        assert_eq!(with.content, base.content);
    });
}

/// The root's decomposer, over the scripted model.
fn decomposer(case: &Case) -> impl Fn(&mut OrchestratorOptions) + 'static {
    let provider = case.model.manager().get_provider("").unwrap();
    let decomposer = GoalDecomposer::new(
        Some(provider),
        ProviderHealthRegistry::new(Default::default(), Default::default()),
        Rc::new(Env::default()),
        DecomposerSettings {
            max_depth: 3.0,
            outage_backoff_ms: vec![0.0],
            streaming_enabled: Some(false),
        },
    );
    move |o| o.goal_decomposer = Some(decomposer.clone())
}

#[test]
fn goal_decomposer_every_token_a_delegations_decomposition_calls_bill_is_charged_to_its_budget() {
    run(async || {
        let case = Case::new();
        let base = case.base().await;
        let with = case.delegate(Extra::options(decomposer(&case)), TASK).await;

        assert!(with.auxiliary_calls > base.auxiliary_calls);
        let billed = with.billed_tokens - base.billed_tokens;
        assert!(billed > 0.0);
        assert_eq!(with.metered_tokens - base.metered_tokens, billed);
    });
}

#[test]
fn goal_decomposer_beside_the_shared_rate_limiter_the_daily_counter_takes_each_decomposition_token_once()
 {
    run(async || {
        let case = Case::new();
        let rate_limiter = limiter();
        let shared = rate_limiter.clone();
        let mut extra = Extra::shared(move |s| s.rate_limiter = Some(shared.clone()));
        extra.options = Some(Rc::new(decomposer(&case)));
        let with = case.delegate(extra, TASK).await;

        assert!(with.auxiliary_calls > 0);
        assert_eq!(rate_limiter.get_snapshot().tokens_today, with.billed_tokens);
        assert_eq!(with.metered_tokens, with.billed_tokens);
    });
}

/// A supervisor that keeps what it was asked.
#[derive(Default)]
struct Brain(RefCell<Vec<&'static str>>);

#[async_trait::async_trait(?Send)]
impl NodeSupervisor for Brain {
    fn should_execute(&self, _: String, _: Option<GoalTree>) -> Result<bool, AppError> {
        self.0.borrow_mut().push("should_execute");
        Ok(false)
    }
    async fn execute(
        &self,
        _: String,
        _: SupervisorContext,
    ) -> Result<Option<SupervisorResult>, AppError> {
        self.0.borrow_mut().push("execute");
        Ok(None)
    }
}

#[test]
fn supervisor_brain_a_delegated_run_never_asks_it() {
    run(async || {
        let case = Case::new();
        let base = case.base().await;
        let brain: Rc<Brain> = Rc::default();
        let held = brain.clone();
        let mut extra = Extra::shared(|s| {
            // The original's "simple" is no threshold of the type: it reads as "complex".
            s.supervisor_complexity_threshold = Some(ComplexityThreshold::Complex);
        });
        extra.options = Some(Rc::new(move |o| o.supervisor_brain = Some(held.clone())));
        let with = case.delegate(extra, TASK).await;

        assert!(brain.0.borrow().is_empty());
        assert_eq!(with.provider_calls, base.provider_calls);
        assert_eq!(with.input_tokens, base.input_tokens);
    });
}

#[test]
fn user_profile_store_a_delegates_brief_in_another_language_creates_a_sub_agent_profile_that_later_delegates_read()
 {
    const TURKISH: &str =
        "Kuzey istasyonundaki anemometrenin okumasını kontrol et ve bana sonucu bildir lütfen";
    run(async || {
        let case = Case::new();
        let base = case.delegate(Extra::default(), TURKISH).await;
        let adapter = root_memory(&case).await;
        let store = adapter.get_user_profile_store().unwrap();
        let held = store.clone();
        let with = case
            .delegate(
                Extra::options(move |o| o.user_profile_store = Some(held.clone())),
                TURKISH,
            )
            .await;

        assert!(store.get_profile("owner").unwrap().is_none());
        assert!(
            store.get_profile("sub-agent").unwrap().is_some(),
            "the delegate created a profile for the user id 'sub-agent'"
        );
        assert_eq!(with.provider_calls, base.provider_calls);
    });
}

#[test]
fn dm_policy_alone_it_is_asked_and_changes_nothing_with_profiles_the_roots_policy_keeps_one_entry_per_delegation()
 {
    run(async || {
        let case = Case::new();
        let base = case.base().await;
        let policy = Rc::new(DMPolicy::new());
        let approve_all = AutonomousPreferences {
            autonomous_mode: true,
            autonomous_expires_at: None,
        };
        policy.init_from_profile("owner-chat", approve_all, Some("owner"));
        let held = policy.clone();
        let alone = case
            .delegate(
                Extra::options(move |o| o.dm_policy = Some(held.clone())),
                TASK,
            )
            .await;
        assert_eq!(policy.session_keys_for_tests(), ["owner:owner-chat"]);

        let adapter = root_memory(&case).await;
        let profiles = adapter.get_user_profile_store().unwrap();
        let held = policy.clone();
        let with_profiles = move || {
            let (held, profiles) = (held.clone(), profiles.clone());
            Extra::options(move |o| {
                o.dm_policy = Some(held.clone());
                o.user_profile_store = Some(profiles.clone());
            })
        };
        case.delegate(with_profiles(), TASK).await;
        case.delegate(with_profiles(), TASK).await;

        assert_eq!(alone.input_tokens, base.input_tokens);
        let delegates = policy
            .session_keys_for_tests()
            .into_iter()
            .filter(|key| key.starts_with("sub-agent:delegation-"))
            .count();
        assert_eq!(delegates, 2);
        // The user's own per-chat state is keyed by their id and chat: a delegate never
        // reaches it.
        assert!(policy.is_autonomous_active("owner-chat", Some("owner")));
        assert_eq!(alone.provider_calls, base.provider_calls);
    });
}

#[test]
fn soul_loader_the_persona_file_rides_on_every_worker_call() {
    run(async || {
        let case = Case::new();
        let base = case.base().await;
        let soul_dir = case.rig.path("config-root");
        std::fs::create_dir_all(&soul_dir).unwrap();
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../../soul.md"),
            format!("{soul_dir}/soul.md"),
        )
        .unwrap();
        let soul = SoulLoader::new(
            &soul_dir,
            SoulLoaderOptions {
                soul_file: Some("soul.md".to_owned()),
                channel_overrides: Vec::new(),
                watch_interval_ms: None,
            },
        );
        soul.clone().initialize().await.unwrap();
        let held = soul.clone();
        let with = case
            .delegate(
                Extra::options(move |o| o.soul_loader = Some(held.clone())),
                TASK,
            )
            .await;

        let soul_chars = soul.get_content(Some("cli")).encode_utf16().count();
        assert!(with.system.contains("## Agent Personality"));
        assert!(with.chars() - base.chars() >= soul_chars);
        assert_eq!(with.provider_calls, base.provider_calls);
        soul.shutdown();
    });
}

#[test]
fn get_identity_state_the_daemons_identity_section_rides_on_every_worker_call() {
    run(async || {
        let case = Case::new();
        let base = case.base().await;
        let now = delt1_runs::now();
        let identity = IdentityState {
            agent_uuid: "0f9b2c4e-6a71-4d3e-9b8a-5c1d2e3f4a5b".to_owned(),
            agent_name: "Strada Brain".to_owned(),
            first_boot_ts: now - 30.0 * 86_400_000.0,
            boot_count: 42.0,
            cumulative_uptime_ms: 200.0 * 3_600_000.0,
            last_activity_ts: now - 60_000.0,
            total_messages: 1200.0,
            total_tasks: 310.0,
            project_context: JsString::default(),
            clean_shutdown: true,
            previous_session_activity_ts: None,
        };
        let with = case
            .delegate(
                Extra::options(move |o| {
                    let identity = identity.clone();
                    o.get_identity_state = Some(Rc::new(move || identity.clone()));
                }),
                TASK,
            )
            .await;

        assert!(with.system.contains("## Agent Identity"));
        assert!(with.chars() > base.chars());
        assert_eq!(with.provider_calls, base.provider_calls);
    });
}
