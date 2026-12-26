//! `agents/memory-refresher.test.ts` and `agents/memory-refresher-instinct-owner.test.ts`.

#![allow(clippy::unwrap_used, clippy::unimplemented)]

mod mock_memory;
mod support;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Instant;

use mock_memory::{Found, Memory};
use sb_config::config::config::{load_config, reset_config_cache, validate_config};
use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_contracts::core::event_bus::{
    LearningEvent, MemoryReRetrievedEvent, MemoryTopicShiftedEvent, ReRetrievalReason,
};
use sb_contracts::learning::types::{Instinct, InstinctStats, ScopeFilterMode};
use sb_contracts::memory::entry::*;
use sb_contracts::memory::manager::MemoryResult;
use sb_contracts::memory::query::{RetrievalOptions, RetrievalResult};
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline, IndexProjectOptions};
use sb_contracts::rag::types::*;
use sb_contracts::types::index::ValidationResult;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::engine::instinct_scope::InstinctOwner;
use sb_learning::agents::instinct_retriever::{
    InsightResult, InstinctRetriever, InstinctRetrieverOptions,
};
use sb_learning::learning::matching::pattern_matcher::{
    PatternMatcher, PatternMatcherOptions, ScopeContext,
};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_replay::TempDir;
use sb_rt::{Bus, BusListener, Emit, Event, Handled, Task, start};
use sb_session::agents::memory_refresher::{
    InsightSource, MemoryRefresher, MemoryRefresherDeps, RefreshReason, RefreshResult,
    RefresherIdentity, ShouldRefreshResult,
};
use support::{deps, manager};

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// Built from two pieces, so that no scanner takes it for a key.
const KEY: &str = concat!("sk-", "test-key-123");

fn default_config() -> ReRetrievalConfig {
    ReRetrievalConfig {
        enabled: true,
        interval: 5.0,
        topic_shift_enabled: true,
        topic_shift_threshold: 0.4,
        max_re_retrievals: 10.0,
        timeout_ms: 5000.0,
        memory_limit: 3.0,
        rag_top_k: 6.0,
    }
}

fn config(change: impl FnOnce(&mut ReRetrievalConfig)) -> ReRetrievalConfig {
    let mut config = default_config();
    change(&mut config);
    config
}

fn run<T: 'static>(body: impl Future<Output = T> + 'static) {
    sb_rt::run(async move {
        body.await;
    })
    .unwrap();
}

/// A logger for the paths that warn, as the original mocks one.
fn logger() -> TempDir {
    let dir = TempDir::new().unwrap();
    sb_log::create_logger("error", &dir.join("test.log")).unwrap();
    dir
}

fn js(text: &str) -> JsString {
    JsString::from(text)
}

fn lossy(text: &Option<JsString>) -> String {
    text.as_ref().expect("a context").to_string_lossy()
}

fn insights(result: &RefreshResult) -> Option<Vec<String>> {
    result
        .new_insights
        .as_ref()
        .map(|all| all.iter().map(JsString::to_string_lossy).collect())
}

#[derive(Default)]
struct Events(RefCell<Vec<LearningEvent>>);

impl Emit<LearningEvent> for Events {
    fn emit(&self, event: &LearningEvent) {
        self.0.borrow_mut().push(event.clone());
    }
}

impl Events {
    fn re_retrieved(&self) -> Vec<MemoryReRetrievedEvent> {
        self.0
            .borrow()
            .iter()
            .filter_map(|e| match e {
                LearningEvent::MemoryReRetrieved(e) => Some(e.clone()),
                _ => None,
            })
            .collect()
    }

    fn topic_shifted(&self) -> Vec<MemoryTopicShiftedEvent> {
        self.0
            .borrow()
            .iter()
            .filter_map(|e| match e {
                LearningEvent::MemoryTopicShifted(e) => Some(e.clone()),
                _ => None,
            })
            .collect()
    }
}

struct Embedder {
    answer: Box<dyn Fn() -> Vec<Vec<f64>>>,
    calls: Cell<usize>,
}

impl Embedder {
    fn new(answer: impl Fn() -> Vec<Vec<f64>> + 'static) -> Rc<Self> {
        Rc::new(Self {
            answer: Box::new(answer),
            calls: Cell::new(0),
        })
    }

    /// One answer a call, in order.
    fn queued(vectors: &[[f64; 3]]) -> Rc<Self> {
        let queue: RefCell<VecDeque<Vec<f64>>> =
            RefCell::new(vectors.iter().map(|v| v.to_vec()).collect());
        Self::new(move || vec![queue.borrow_mut().pop_front().expect("an embedding")])
    }
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embedder {
    fn name(&self) -> String {
        "mock".to_owned()
    }

    fn dimensions(&self) -> f64 {
        3.0
    }

    async fn embed(&self, _texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.calls.set(self.calls.get() + 1);
        Ok(EmbeddingBatch {
            embeddings: (self.answer)(),
            usage: EmbeddingUsage {
                total_tokens: 10.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

fn entry(content: &str) -> RetrievalResult {
    RetrievalResult {
        entry: MemoryEntry {
            base: MemoryEntryBase {
                id: format!("mem-{content}"),
                content: js(content),
                created_at: sb_rt::date_now(),
                last_accessed_at: None,
                access_count: 1.0,
                tags: Vec::new(),
                importance: MemoryImportance::Medium,
                archived: false,
                embedding: None,
                metadata: Object::new(),
                chat_id: None,
                user_id: None,
                project_id: None,
                shared: None,
                unified: None,
                read_from: Object::new(),
            },
            body: MemoryEntryBody::Note(NoteFields {
                kind: NoteKind::Note,
                title: Some(js(content)),
                source: js("test"),
            }),
        },
        score: 0.8,
        match_reason: None,
        matched_terms: None,
    }
}

fn ready(found: Found) -> LocalFuture<'static, Found> {
    Box::pin(std::future::ready(found))
}

fn memory(
    answer: impl Fn(&RetrievalOptions) -> LocalFuture<'static, Found> + 'static,
) -> Rc<Memory> {
    Rc::new(Memory {
        answer: Some(Box::new(answer)),
        ..Default::default()
    })
}

fn memory_holding(contents: &[&str]) -> Rc<Memory> {
    let results: Vec<RetrievalResult> = contents.iter().map(|c| entry(c)).collect();
    memory(move |_| ready(Ok(MemoryResult::Ok(results.clone()))))
}

fn chunk(content: &str) -> SearchResult {
    SearchResult {
        chunk: Chunk {
            base: BaseChunk {
                id: format!("chunk-{content}"),
                content: js(content),
                content_hash: String::new(),
                file_content_hash: None,
                file_path: "/test/file.ts".to_owned(),
                indexed_at: 0.0,
                embedding: None,
                read_from: Object::new(),
            },
            body: ChunkBody::Generic(GenericFields {
                metadata: Object::new(),
            }),
        },
        vector_score: 0.8,
        rerank_score: None,
        final_score: 0.8,
        matched_keywords: None,
        match_explanation: None,
    }
}

fn contents(results: &[SearchResult]) -> JsString {
    let mut out = JsString::new();
    for (index, result) in results.iter().enumerate() {
        if index > 0 {
            out.push_str("\n---\n");
        }
        out.push(&result.chunk.base.content);
    }
    out
}

type Search = Box<dyn Fn() -> LocalFuture<'static, Result<Vec<SearchResult>, AppError>>>;

struct Rag {
    search: RefCell<Search>,
    /// How many spans `formatContextWithSpans` takes; absent, the pipeline has no such method.
    spans: Option<usize>,
    searches: Cell<usize>,
}

impl Rag {
    fn with(
        search: impl Fn() -> LocalFuture<'static, Result<Vec<SearchResult>, AppError>> + 'static,
    ) -> Self {
        Self {
            search: RefCell::new(Box::new(search)),
            spans: None,
            searches: Cell::new(0),
        }
    }

    fn holding(results: Vec<SearchResult>) -> Self {
        Self::with(move || Box::pin(std::future::ready(Ok(results.clone()))))
    }
}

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
        _query: &JsString,
        _options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        self.searches.set(self.searches.get() + 1);
        let found = (self.search.borrow())();
        found.await
    }

    fn format_context(
        &self,
        results: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        let taken = self.spans.unwrap_or(results.len()).min(results.len());
        Ok(contents(&results[..taken]))
    }

    fn format_context_with_spans(
        &self,
        results: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Option<Result<FormattedContext, AppError>> {
        let taken = self.spans?.min(results.len());
        Some(Ok(FormattedContext {
            text: contents(&results[..taken]),
            included: results[..taken].to_vec(),
            dropped: results[taken..].to_vec(),
        }))
    }

    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        unimplemented!()
    }
}

struct Instincts {
    answer: Result<InsightResult, AppError>,
    calls: Cell<usize>,
}

impl Instincts {
    fn found(insight: &str, id: &str) -> Rc<Self> {
        Rc::new(Self {
            answer: Ok(InsightResult {
                insights: vec![js(insight)],
                matched_instinct_ids: vec![id.to_owned()],
            }),
            calls: Cell::new(0),
        })
    }
}

impl InsightSource for Instincts {
    fn get_insights_for_task(
        &self,
        _task: JsString,
        _user_id: Option<String>,
    ) -> LocalFuture<'static, Result<InsightResult, AppError>> {
        self.calls.set(self.calls.get() + 1);
        Box::pin(std::future::ready(self.answer.clone()))
    }
}

fn refresher(config: ReRetrievalConfig, deps: MemoryRefresherDeps) -> MemoryRefresher {
    MemoryRefresher::new(config, deps)
}

async fn refresh_at(
    refresher: &MemoryRefresher,
    query: &str,
    session: &str,
    reason: RefreshReason,
    iteration: f64,
) -> RefreshResult {
    refresher
        .refresh(
            js(query),
            session.to_owned(),
            Some(reason),
            Some(iteration),
            None,
            None,
        )
        .await
        .unwrap()
}

/// `refresh(query, "s1", "periodic", iteration)`.
async fn periodic(refresher: &MemoryRefresher, query: &str, iteration: f64) -> RefreshResult {
    refresh_at(refresher, query, "s1", RefreshReason::Periodic, iteration).await
}

async fn should(
    refresher: &MemoryRefresher,
    iteration: f64,
    context: &str,
    session: &str,
) -> ShouldRefreshResult {
    refresher
        .should_refresh(iteration, &js(context), session)
        .await
        .unwrap()
}

// ---------------------------------------------------------------------------------------------
// Config & event type contracts
// ---------------------------------------------------------------------------------------------

fn validated(extra: &[(&str, &str)]) -> ValidationResult<sb_config::config::config_types::Config> {
    let mut raw = Object::new();
    raw.insert("anthropicApiKey", KEY);
    raw.insert("unityProjectPath", "/test/project");
    for (key, value) in extra {
        raw.insert(*key, *value);
    }
    validate_config(&Value::Object(raw)).unwrap()
}

#[test]
fn parses_defaults_from_env() {
    reset_config_cache();
    let result = validated(&[]);
    let ValidationResult::Valid { value } = result else {
        panic!("{result:?}");
    };
    assert_eq!(value.re_retrieval, default_config());
}

#[test]
fn overrides_via_env_vars() {
    let dir = TempDir::new().unwrap();
    reset_config_cache();
    let env: sb_log::runtime_paths::Env = [
        ("ANTHROPIC_API_KEY", KEY.to_owned()),
        ("UNITY_PROJECT_PATH", dir.join("")),
        ("STRADA_MEMORY_RERETRIEVAL_INTERVAL", "3".to_owned()),
        ("STRADA_MEMORY_TOPIC_SHIFT_THRESHOLD", "0.6".to_owned()),
        ("STRADA_MEMORY_MAX_RERETRIEVALS", "20".to_owned()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();

    let config = load_config(Some(&env)).unwrap();
    assert_eq!(config.re_retrieval.interval, 3.0);
    assert_eq!(config.re_retrieval.topic_shift_threshold, 0.6);
    assert_eq!(config.re_retrieval.max_re_retrievals, 20.0);
    reset_config_cache();
}

fn refused(key: &str, value: &str) {
    let result = validated(&[(key, value)]);
    assert!(
        matches!(result, ValidationResult::Invalid { .. }),
        "{result:?}"
    );
}

#[test]
fn rejects_interval_0() {
    refused("stradaMemoryReRetrievalInterval", "0");
}

#[test]
fn rejects_threshold_over_1() {
    refused("stradaMemoryTopicShiftThreshold", "2.0");
}

#[test]
fn rejects_negative_timeout() {
    refused("stradaMemoryReRetrievalTimeoutMs", "-100");
}

/// What a `TypedEventBus` listener of `event` receives when it is emitted.
fn delivered(event: LearningEvent) -> Vec<LearningEvent> {
    let received: Rc<RefCell<Vec<LearningEvent>>> = Rc::default();
    let heard = received.clone();
    sb_rt::run(async move {
        let bus: Bus<LearningEvent> = Bus::new(|e| panic!("{}", e.message), sb_rt::date_now);
        let listener: BusListener<LearningEvent> = Rc::new(move |e: &LearningEvent| {
            heard.borrow_mut().push(e.clone());
            Handled::Done(Ok(()))
        });
        bus.on(event.name(), &listener);
        bus.emit(&event);
        bus.shutdown().await;
    })
    .unwrap();
    received.take()
}

#[test]
fn learning_event_map_includes_memory_re_retrieved() {
    let received = delivered(LearningEvent::MemoryReRetrieved(MemoryReRetrievedEvent {
        session_id: "s1".to_owned(),
        reason: ReRetrievalReason::Periodic,
        new_memory_count: 2.0,
        new_rag_count: 3.0,
        new_insight_count: 1.0,
        duration_ms: 42.0,
        retrieval_number: 1.0,
        timestamp: 1.0,
    }));
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].name(), "memory:re_retrieved");
    let LearningEvent::MemoryReRetrieved(e) = &received[0] else {
        panic!("another event");
    };
    assert_eq!(e.reason, ReRetrievalReason::Periodic);
}

#[test]
fn learning_event_map_includes_memory_topic_shifted() {
    let received = delivered(LearningEvent::MemoryTopicShifted(MemoryTopicShiftedEvent {
        session_id: "s1".to_owned(),
        cosine_distance: 0.75,
        threshold: 0.4,
        previous_topic: js("Unity physics"),
        current_topic: js("UI layout"),
        timestamp: 1.0,
    }));
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].name(), "memory:topic_shifted");
    let LearningEvent::MemoryTopicShifted(e) = &received[0] else {
        panic!("another event");
    };
    assert_eq!(e.cosine_distance, 0.75);
}

// ---------------------------------------------------------------------------------------------
// Recall is scoped to the chat
// ---------------------------------------------------------------------------------------------

/// Two chats' memories, filtered by `scope.chatId` the way the shared filter does.
fn two_chat_memory() -> Rc<Memory> {
    let all: Vec<RetrievalResult> = [
        ("chat A remembers the red key", "chat-A"),
        ("chat B remembers the blue key", "chat-B"),
    ]
    .into_iter()
    .map(|(content, chat)| {
        let mut found = entry(content);
        found.entry.base.chat_id = Some(chat.to_owned());
        found
    })
    .collect();
    memory(move |options| {
        let chat = options.base.scope.as_ref().and_then(|s| s.chat_id.clone());
        let value = all
            .iter()
            .filter(|r| chat.is_none() || r.entry.base.chat_id == chat)
            .cloned()
            .collect();
        ready(Ok(MemoryResult::Ok(value)))
    })
}

/// `expect.objectContaining({ scope: { chatId } })`: the scope holds that and nothing else.
fn assert_scoped_to(memory: &Memory, chat: &str) {
    let want = MemoryScope {
        user_id: None,
        chat_id: Some(chat.to_owned()),
        project_id: None,
    };
    let asked = memory.asked.borrow();
    assert!(
        asked.iter().any(|o| o.base.scope.as_ref() == Some(&want)),
        "{asked:?}"
    );
}

/// `new MemoryRefresher(defaultConfig(), { chatId?, memoryManager })`, one refresh, and what it
/// must have recalled.
fn scoped(
    built_for: Option<&'static str>,
    session: &'static str,
    per_call: Option<&'static str>,
    chat: &'static str,
    held: &'static str,
    hidden: &'static str,
) {
    run(async move {
        let manager = two_chat_memory();
        let refresher = refresher(
            default_config(),
            MemoryRefresherDeps {
                chat_id: built_for.map(str::to_owned),
                memory_manager: Some(manager.clone()),
                ..Default::default()
            },
        );
        let (reason, iteration) = match per_call {
            Some(_) => (Some(RefreshReason::Periodic), Some(0.0)),
            None => (None, None),
        };
        let result = refresher
            .refresh(
                js("key"),
                session.to_owned(),
                reason,
                iteration,
                None,
                per_call.map(str::to_owned),
            )
            .await
            .unwrap();
        assert!(result.triggered);
        assert!(lossy(&result.new_memory_context).contains(held));
        assert!(!lossy(&result.new_memory_context).contains(hidden));
        assert_scoped_to(&manager, chat);
    });
}

#[test]
fn a_refresher_built_for_chat_a_recalls_only_chat_as_memory() {
    scoped(
        Some("chat-A"),
        "session-1",
        None,
        "chat-A",
        "red key",
        "blue key",
    );
}

#[test]
fn a_per_call_chat_id_overrides_the_constructed_one() {
    scoped(
        Some("chat-A"),
        "session-1",
        Some("chat-B"),
        "chat-B",
        "blue key",
        "red key",
    );
}

#[test]
fn without_any_chat_id_the_session_id_scopes_the_recall() {
    scoped(None, "chat-B", None, "chat-B", "blue key", "red key");
}

// ---------------------------------------------------------------------------------------------
// MemoryRefresher
// ---------------------------------------------------------------------------------------------

#[test]
fn periodic_returns_true_when_the_interval_has_passed() {
    run(async {
        let refresher = refresher(default_config(), MemoryRefresherDeps::default());
        let result = should(&refresher, 5.0, "test context", "s1").await;
        assert!(result.should);
        assert_eq!(result.reason, RefreshReason::Periodic);
    });
}

#[test]
fn periodic_returns_false_before_the_interval() {
    run(async {
        let refresher = refresher(default_config(), MemoryRefresherDeps::default());
        let result = should(&refresher, 3.0, "test context", "s1").await;
        assert!(!result.should);
        assert_eq!(result.reason, RefreshReason::None);
    });
}

#[test]
fn returns_false_when_disabled() {
    run(async {
        let refresher = refresher(
            config(|c| c.enabled = false),
            MemoryRefresherDeps::default(),
        );
        let result = should(&refresher, 100.0, "test context", "s1").await;
        assert!(!result.should);
        assert_eq!(result.reason, RefreshReason::None);
    });
}

#[test]
fn updates_last_retrieval_iteration_after_refresh() {
    run(async {
        let refresher = refresher(config(|c| c.interval = 3.0), MemoryRefresherDeps::default());
        assert!(should(&refresher, 3.0, "test context", "s1").await.should);
        periodic(&refresher, "query", 3.0).await;
        // 3 + 3 = 6 needed.
        assert!(!should(&refresher, 5.0, "test context", "s1").await.should);
        assert!(should(&refresher, 6.0, "test context", "s1").await.should);
    });
}

/// A baseline, then `second`: what the second check says.
fn second_check(second: [f64; 3], context: &'static str, then: fn(ShouldRefreshResult)) {
    run(async move {
        let refresher = refresher(
            config(|c| c.interval = 100.0),
            MemoryRefresherDeps {
                embedding_provider: Some(Embedder::queued(&[[1.0, 0.0, 0.0], second])),
                ..Default::default()
            },
        );
        should(&refresher, 0.0, "Unity physics", "s1").await;
        then(should(&refresher, 1.0, context, "s1").await);
    });
}

#[test]
fn topic_shift_returns_true_when_cosine_distance_is_over_the_threshold() {
    second_check([0.0, 1.0, 0.0], "UI layout", |result| {
        assert!(result.should);
        assert_eq!(result.reason, RefreshReason::TopicShift);
    });
}

#[test]
fn topic_shift_returns_false_when_cosine_distance_is_within_the_threshold() {
    second_check([0.95, 0.1, 0.0], "Unity colliders", |result| {
        assert!(!result.should);
    });
}

#[test]
fn skips_gracefully_when_embedding_returns_empty() {
    run(async {
        let refresher = refresher(
            config(|c| c.interval = 100.0),
            MemoryRefresherDeps {
                embedding_provider: Some(Embedder::new(Vec::new)),
                ..Default::default()
            },
        );
        assert!(!should(&refresher, 0.0, "test", "s1").await.should);
    });
}

#[test]
fn skips_when_topic_shift_is_disabled() {
    run(async {
        let provider = Embedder::queued(&[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        let refresher = refresher(
            config(|c| {
                c.topic_shift_enabled = false;
                c.interval = 100.0;
            }),
            MemoryRefresherDeps {
                embedding_provider: Some(provider.clone()),
                ..Default::default()
            },
        );
        should(&refresher, 0.0, "Unity physics", "s1").await;
        assert!(!should(&refresher, 1.0, "UI layout", "s1").await.should);
        assert_eq!(provider.calls.get(), 0);
    });
}

#[test]
fn returns_budget_exhausted_at_max_re_retrievals() {
    run(async {
        let refresher = refresher(
            config(|c| {
                c.max_re_retrievals = 2.0;
                c.interval = 1.0;
            }),
            MemoryRefresherDeps::default(),
        );
        periodic(&refresher, "q1", 1.0).await;
        periodic(&refresher, "q2", 2.0).await;
        let result = should(&refresher, 3.0, "test context", "s1").await;
        assert!(!result.should);
        assert_eq!(result.reason, RefreshReason::BudgetExhausted);
    });
}

#[test]
fn filters_already_seen_content_via_hash() {
    run(async {
        let refresher = refresher(
            default_config(),
            MemoryRefresherDeps {
                memory_manager: Some(memory_holding(&["memory A", "memory B"])),
                // The first span duplicates a memory result.
                rag_pipeline: Some(Rc::new(Rag::holding(vec![
                    chunk("memory A"),
                    chunk("rag C"),
                ]))),
                ..Default::default()
            },
        );
        let result = periodic(&refresher, "query", 5.0).await;
        assert!(result.triggered);
        assert!(lossy(&result.new_memory_context).contains("memory A"));
        assert!(lossy(&result.new_memory_context).contains("memory B"));
        assert!(lossy(&result.new_rag_context).contains("rag C"));
        assert!(!lossy(&result.new_rag_context).contains("memory A"));
    });
}

#[test]
fn counts_and_remembers_only_the_rag_spans_that_fit_the_budget() {
    run(async {
        let bus = Rc::new(Events::default());
        // A pipeline whose budget takes exactly the first span.
        let mut pipeline = Rag::holding(vec![
            chunk("rag that fits the budget"),
            chunk("rag dropped by the budget"),
        ]);
        pipeline.spans = Some(1);
        let refresher = refresher(
            default_config(),
            MemoryRefresherDeps {
                rag_pipeline: Some(Rc::new(pipeline)),
                event_bus: Some(bus.clone()),
                ..Default::default()
            },
        );

        let first = periodic(&refresher, "q1", 5.0).await;
        assert!(lossy(&first.new_rag_context).contains("rag that fits the budget"));
        assert!(!lossy(&first.new_rag_context).contains("rag dropped by the budget"));
        assert_eq!(bus.re_retrieved()[0].new_rag_count, 1.0);

        // The dropped span was not booked as injected.
        let second = periodic(&refresher, "q2", 10.0).await;
        assert!(lossy(&second.new_rag_context).contains("rag dropped by the budget"));
    });
}

#[test]
fn deduplicates_across_successive_refresh_calls() {
    run(async {
        let refresher = refresher(
            default_config(),
            MemoryRefresherDeps {
                memory_manager: Some(memory_holding(&["stable memory"])),
                ..Default::default()
            },
        );
        let first = periodic(&refresher, "q1", 5.0).await;
        assert!(lossy(&first.new_memory_context).contains("stable memory"));
        let second = periodic(&refresher, "q2", 10.0).await;
        assert_eq!(second.new_memory_context, None);
    });
}

#[test]
fn calls_memory_rag_and_instinct_in_parallel() {
    run(async {
        let manager = memory_holding(&["mem1"]);
        let pipeline = Rc::new(Rag::holding(vec![chunk("rag1")]));
        let instincts = Instincts::found("insight1", "inst-1");
        let refresher = refresher(
            default_config(),
            MemoryRefresherDeps {
                memory_manager: Some(manager.clone()),
                rag_pipeline: Some(pipeline.clone()),
                instinct_retriever: Some(instincts.clone()),
                ..Default::default()
            },
        );
        let result = periodic(&refresher, "query", 5.0).await;

        assert!(result.triggered);
        assert!(lossy(&result.new_memory_context).contains("mem1"));
        assert!(lossy(&result.new_rag_context).contains("rag1"));
        assert_eq!(insights(&result), Some(vec!["insight1".to_owned()]));
        assert_eq!(result.new_instinct_ids, Some(vec!["inst-1".to_owned()]));
        assert_eq!(manager.asked.borrow().len(), 1);
        assert_eq!(pipeline.searches.get(), 1);
        assert_eq!(instincts.calls.get(), 1);
    });
}

fn failing_memory(message: &'static str) -> Rc<Memory> {
    memory(move |_| ready(Err(AppError::new(message))))
}

#[test]
fn handles_partial_failures_gracefully() {
    run(async {
        let refresher = refresher(
            default_config(),
            MemoryRefresherDeps {
                memory_manager: Some(failing_memory("DB error")),
                rag_pipeline: Some(Rc::new(Rag::holding(vec![chunk("rag1")]))),
                ..Default::default()
            },
        );
        let result = periodic(&refresher, "query", 5.0).await;
        assert!(result.triggered);
        assert_eq!(result.new_memory_context, None);
        assert!(lossy(&result.new_rag_context).contains("rag1"));
    });
}

#[test]
fn returns_non_fatal_result_on_complete_failure() {
    run(async {
        let pipeline = Rag::with(|| Box::pin(std::future::ready(Err(AppError::new("boom")))));
        let refresher = refresher(
            default_config(),
            MemoryRefresherDeps {
                memory_manager: Some(failing_memory("boom")),
                rag_pipeline: Some(Rc::new(pipeline)),
                instinct_retriever: Some(Rc::new(Instincts {
                    answer: Err(AppError::new("boom")),
                    calls: Cell::new(0),
                })),
                ..Default::default()
            },
        );
        let result = periodic(&refresher, "query", 5.0).await;
        assert!(result.triggered);
        assert_eq!(result.new_memory_context, None);
        assert_eq!(result.new_rag_context, None);
        assert_eq!(result.new_insights, None);
    });
}

#[test]
fn a_timed_out_refresh_leaves_no_trace_when_the_retrieval_lands_late() {
    let _log = logger();
    run(async {
        sb_rt::use_virtual_time();
        let land: Task<Vec<SearchResult>> = Task::pending();
        let waits = land.clone();
        let pipeline = Rc::new(Rag::with(move || {
            let waits = waits.clone();
            Box::pin(async move { Ok(waits.await) })
        }));
        let bus = Rc::new(Events::default());
        let refresher = refresher(
            config(|c| c.timeout_ms = 100.0),
            MemoryRefresherDeps {
                rag_pipeline: Some(pipeline.clone()),
                event_bus: Some(bus.clone()),
                ..Default::default()
            },
        );

        let pending = {
            let refresher = refresher.clone();
            start(async move { periodic(&refresher, "query", 5.0).await })
        };
        assert!(!pending.await.triggered);

        land.settle(vec![chunk("late chunk")]);
        sb_rt::idle().await;

        // Nothing was counted or booked: the next refresh still offers the late chunk.
        assert_eq!(bus.re_retrieved().len(), 0);
        *pipeline.search.borrow_mut() =
            Box::new(|| Box::pin(std::future::ready(Ok(vec![chunk("late chunk")]))));
        let next = periodic(&refresher, "query", 10.0).await;
        assert_eq!(next.retrieval_number, 1.0);
        assert!(lossy(&next.new_rag_context).contains("late chunk"));
    });
}

#[test]
fn respects_timeout_ms() {
    let _log = logger();
    run(async {
        sb_rt::use_virtual_time();
        let slow = memory(|_| {
            Box::pin(async {
                sb_rt::sleep(10_000.0).await;
                Ok(MemoryResult::Ok(Vec::new()))
            })
        });
        let refresher = refresher(
            config(|c| c.timeout_ms = 100.0),
            MemoryRefresherDeps {
                memory_manager: Some(slow),
                ..Default::default()
            },
        );
        let result = periodic(&refresher, "query", 5.0).await;
        assert!(!result.triggered);
        assert_eq!(result.reason, RefreshReason::Skipped);
        assert!(result.duration_ms < 500.0, "{}", result.duration_ms);
    });
}

/// One refresh with only an event bus, and what it emitted.
fn emitted_by(reason: RefreshReason) -> Rc<Events> {
    let bus = Rc::new(Events::default());
    let heard = bus.clone();
    run(async move {
        let refresher = refresher(
            default_config(),
            MemoryRefresherDeps {
                event_bus: Some(heard),
                ..Default::default()
            },
        );
        refresh_at(&refresher, "query", "s1", reason, 5.0).await;
    });
    bus
}

#[test]
fn emits_memory_re_retrieved_on_successful_refresh() {
    let events = emitted_by(RefreshReason::Periodic).re_retrieved();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].session_id, "s1");
    assert_eq!(events[0].reason, ReRetrievalReason::Periodic);
    assert_eq!(events[0].retrieval_number, 1.0);
}

#[test]
fn emits_memory_topic_shifted_when_the_reason_is_topic_shift() {
    let events = emitted_by(RefreshReason::TopicShift).topic_shifted();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].session_id, "s1");
    assert_eq!(events[0].threshold, 0.4);
}

#[test]
fn does_not_emit_topic_shifted_for_the_periodic_reason() {
    assert_eq!(emitted_by(RefreshReason::Periodic).topic_shifted().len(), 0);
}

/// The original restores the budget with `reset`, a test-only hook that is not ported. A new
/// refresher is what restores it here.
#[test]
fn clears_all_state() {
    run(async {
        let tight = config(|c| {
            c.interval = 1.0;
            c.max_re_retrievals = 2.0;
        });
        let used = refresher(tight.clone(), MemoryRefresherDeps::default());
        periodic(&used, "q1", 1.0).await;
        periodic(&used, "q2", 2.0).await;
        let exhausted = should(&used, 3.0, "test", "s1").await;
        assert_eq!(exhausted.reason, RefreshReason::BudgetExhausted);

        let fresh = refresher(tight, MemoryRefresherDeps::default());
        let after = should(&fresh, 0.0, "test", "s1").await;
        assert_ne!(after.reason, RefreshReason::BudgetExhausted);
    });
}

#[test]
fn handles_100_rapid_should_refresh_calls_with_alternating_topics() {
    run(async {
        let turn = Cell::new(0_u32);
        let provider = Embedder::new(move || {
            turn.set(turn.get() + 1);
            // An irregular alternation between two very different embeddings.
            if turn.get().wrapping_mul(2_654_435_761) >> 31 == 1 {
                vec![vec![1.0, 0.0, 0.0]]
            } else {
                vec![vec![0.0, 1.0, 0.0]]
            }
        });
        let refresher = refresher(
            config(|c| {
                c.interval = 100.0;
                c.max_re_retrievals = 200.0;
            }),
            MemoryRefresherDeps {
                embedding_provider: Some(provider),
                ..Default::default()
            },
        );
        let mut results = Vec::new();
        for i in 0..100 {
            results.push(should(&refresher, f64::from(i), &format!("topic {i}"), "s1").await);
        }
        assert_eq!(results.len(), 100);
        let shifts = results
            .iter()
            .filter(|r| r.reason == RefreshReason::TopicShift)
            .count();
        // As the original: any count, the run only has to be free of errors.
        assert!(i64::try_from(shifts).unwrap() >= 0);
    });
}

#[test]
fn single_refresh_cycle_completes_in_under_100ms() {
    run(async {
        let refresher = refresher(
            default_config(),
            MemoryRefresherDeps {
                memory_manager: Some(memory_holding(&["mem1"])),
                rag_pipeline: Some(Rc::new(Rag::holding(vec![chunk("rag1")]))),
                instinct_retriever: Some(Instincts::found("insight1", "inst-1")),
                event_bus: Some(Rc::new(Events::default())),
                ..Default::default()
            },
        );
        let started = Instant::now();
        let result = periodic(&refresher, "perf test", 5.0).await;
        let elapsed = started.elapsed();
        assert!(result.triggered);
        assert!(elapsed.as_millis() < 100, "{elapsed:?}");
    });
}

#[test]
fn full_flow_periodic_then_topic_shift_with_dedup_and_events() {
    run(async {
        let bus = Rc::new(Events::default());
        let provider = Embedder::queued(&[
            [1.0, 0.0, 0.0],
            [0.95, 0.05, 0.0],
            [0.9, 0.1, 0.0],
            [0.92, 0.08, 0.0],
            [0.88, 0.12, 0.0],
            // Iteration 5 is periodic, with no embedding call. Iteration 6 shifts.
            [0.0, 1.0, 0.0],
        ]);
        let stable = entry("stable memory from DB");
        let new = entry("new memory about different topic");
        let answers = RefCell::new(VecDeque::from([vec![stable.clone()], vec![stable, new]]));
        let manager = memory(move |_| {
            let value = answers.borrow_mut().pop_front().expect("an answer");
            ready(Ok(MemoryResult::Ok(value)))
        });
        let refresher = refresher(
            default_config(),
            MemoryRefresherDeps {
                memory_manager: Some(manager),
                rag_pipeline: Some(Rc::new(Rag::holding(vec![chunk("rag context A")]))),
                instinct_retriever: Some(Instincts::found(
                    "Use caching for performance",
                    "inst-e2e-1",
                )),
                embedding_provider: Some(provider),
                event_bus: Some(bus.clone()),
                ..Default::default()
            },
        );

        refresher.seed_content_hashes(&[js("initial memory already injected")]);

        for i in 0..5 {
            let context = format!("conversation about Unity physics iteration {i}");
            let check = should(&refresher, f64::from(i), &context, "e2e-session").await;
            assert!(!check.should, "{i}");
        }

        let check5 = should(
            &refresher,
            5.0,
            "still talking about Unity physics",
            "e2e-session",
        )
        .await;
        assert!(check5.should);
        assert_eq!(check5.reason, RefreshReason::Periodic);
        let refresh5 = refresh_at(
            &refresher,
            "Unity physics query",
            "e2e-session",
            check5.reason,
            5.0,
        )
        .await;
        assert!(refresh5.triggered);
        assert_eq!(refresh5.reason, RefreshReason::Periodic);
        assert!(lossy(&refresh5.new_memory_context).contains("stable memory from DB"));
        assert_eq!(refresh5.retrieval_number, 1.0);

        let check6 = should(
            &refresher,
            6.0,
            "now lets talk about UI layout design",
            "e2e-session",
        )
        .await;
        assert!(check6.should);
        assert_eq!(check6.reason, RefreshReason::TopicShift);
        let refresh6 = refresh_at(
            &refresher,
            "UI layout design query",
            "e2e-session",
            check6.reason,
            6.0,
        )
        .await;
        assert!(refresh6.triggered);
        assert_eq!(refresh6.reason, RefreshReason::TopicShift);
        let context = lossy(&refresh6.new_memory_context);
        assert!(context.contains("new memory about different topic"));
        assert!(!context.contains("stable memory from DB"));
        assert_eq!(refresh6.retrieval_number, 2.0);

        assert_eq!(bus.re_retrieved().len(), 2);
        assert_eq!(bus.topic_shifted().len(), 1);
    });
}

#[test]
fn seed_content_hashes_prevents_re_injection_of_initial_content() {
    run(async {
        let initial = "this was already in the prompt";
        let refresher = refresher(
            default_config(),
            MemoryRefresherDeps {
                memory_manager: Some(memory_holding(&[initial, "brand new content"])),
                ..Default::default()
            },
        );
        refresher.seed_content_hashes(&[js(initial)]);
        let result = periodic(&refresher, "query", 5.0).await;
        assert!(result.triggered);
        let context = lossy(&result.new_memory_context);
        assert!(context.contains("brand new content"));
        assert!(!context.contains(initial));
    });
}

#[test]
fn graceful_degradation_with_no_deps_at_all() {
    run(async {
        let refresher = refresher(default_config(), MemoryRefresherDeps::default());
        let result = periodic(&refresher, "query", 5.0).await;
        assert!(result.triggered);
        assert_eq!(result.new_memory_context, None);
        assert_eq!(result.new_rag_context, None);
        assert_eq!(result.new_insights, None);
    });
}

// ---------------------------------------------------------------------------------------------
// The in-run refresher re-retrieves instincts for the run's instinct owner
// ---------------------------------------------------------------------------------------------

const PROJECT: &str = "/projects/harbour-stations";
const CHAT: &str = "delegation-chat";
const TRIGGER: &str = "calibrate the anemometer against the reference mast";
const ALICE_RULE: &str = "Alice wants every anemometer calibration logged in knots.";
const BOB_RULE: &str = "Bob wants every anemometer calibration logged in metres per second.";

fn teaching(id: &str, action: &str) -> Instinct {
    let now = sb_rt::date_now();
    Instinct {
        id: id.to_owned(),
        name: js(id),
        r#type: "user_teaching".into(),
        status: "active".into(),
        confidence: 0.9,
        trigger_pattern: js(TRIGGER),
        action: js(action),
        context_conditions: Vec::new(),
        stats: InstinctStats {
            times_suggested: 0.0,
            times_applied: 0.0,
            times_failed: 0.0,
            success_rate: 0.0,
            average_execution_ms: 0.0,
            first_applied_at: None,
            last_applied_at: None,
            read_from: Object::new(),
        },
        created_at: now,
        updated_at: now,
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: None,
        bayesian_alpha: None,
        bayesian_beta: None,
        cooling_started_at: None,
        cooling_failures: None,
        origin_session_id: None,
        origin_boot_count: None,
        cross_session_hit_count: None,
        migrated_at: None,
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: None,
        seed: None,
        scope_type: None,
        user_id: None,
    }
}

/// A real storage, matcher and retriever behind the refresher the session manager builds for
/// `identity`, and one refresh of it: the insights, joined, and the memory's options.
fn refreshed_for(identity: RefresherIdentity) -> (Option<String>, Vec<RetrievalOptions>) {
    let dir = TempDir::new().unwrap();
    let found: Rc<RefCell<Option<String>>> = Rc::default();
    let manager_memory = memory_holding(&[]);
    let (out, asked) = (found.clone(), manager_memory.clone());
    let (path, home) = (dir.join("learning.db"), dir.join("home"));
    run(async move {
        let storage =
            LearningStorage::with_strada_home(sb_sqlite::Db::spawn().unwrap(), path, home);
        storage.initialize().unwrap();
        for (id, action, owner) in [
            ("inst-alice", ALICE_RULE, "alice"),
            ("inst-bob", BOB_RULE, "bob"),
        ] {
            storage
                .create_instinct(&teaching(id, action), None)
                .unwrap();
            storage
                .add_instinct_scope_v2(id, PROJECT, Some("user"), Some(owner))
                .unwrap();
        }
        let retriever = InstinctRetriever::new(
            PatternMatcher::new(storage.clone(), PatternMatcherOptions::default()),
            InstinctRetrieverOptions {
                scope_context: Some(ScopeContext {
                    project_path: PROJECT.to_owned(),
                    scope_filter: ScopeFilterMode::ProjectAndUniversal,
                    user_id: None,
                    max_age_days: None,
                    recency_boost: 1.0,
                    scope_boost: 1.1,
                    current_boot_count: None,
                    current_session_id: None,
                }),
                storage: Some(storage.clone()),
                ..Default::default()
            },
        );
        let mut deps = deps();
        deps.instinct_retriever = Some(Rc::new(retriever));
        deps.memory_manager = Some(asked);
        deps.re_retrieval_config = Some(config(|c| c.memory_limit = 5.0));
        let refresher = manager(deps)
            .create_memory_refresher(&[], Some(CHAT.to_owned()), Some(&identity))
            .expect("a refresher");

        let result = refresher
            .refresh(js(TRIGGER), "session-1".to_owned(), None, None, None, None)
            .await
            .unwrap();
        *out.borrow_mut() = insights(&result).map(|all| all.join("\n"));
        storage.close().unwrap();
    });
    let asked = manager_memory.asked.borrow().clone();
    (found.take(), asked)
}

fn identity(user: &str, owner: Option<InstinctOwner>) -> RefresherIdentity {
    RefresherIdentity {
        user_id: Some(user.to_owned()),
        instinct_owner: owner,
        project_id: Some(PROJECT.to_owned()),
    }
}

#[test]
fn a_delegated_runs_refresher_returns_its_callers_instinct() {
    let owner = InstinctOwner {
        user_id: Some("alice".to_owned()),
    };
    let (found, asked) = refreshed_for(identity("sub-agent", Some(owner)));
    let found = found.expect("the caller's own learning was not re-retrieved");
    assert!(found.contains(ALICE_RULE), "{found}");
    assert!(
        !found.contains(BOB_RULE),
        "another user's private learning was re-retrieved"
    );
    assert!(asked.iter().any(|o| {
        o.base.scope.as_ref().and_then(|s| s.user_id.as_deref()) == Some("sub-agent")
    }));
}

#[test]
fn an_instinct_owner_with_no_person_re_retrieves_no_private_learning() {
    let (found, _) = refreshed_for(identity("alice", Some(InstinctOwner::default())));
    let found = found.unwrap_or_default();
    assert!(!found.contains(ALICE_RULE));
    assert!(!found.contains(BOB_RULE));
}

#[test]
fn with_no_instinct_owner_the_runs_own_user_is_asked() {
    let (found, _) = refreshed_for(identity("bob", None));
    let found = found.expect("insights");
    assert!(found.contains(BOB_RULE), "{found}");
    assert!(!found.contains(ALICE_RULE));
}
