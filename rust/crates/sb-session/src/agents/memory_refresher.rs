//! `agents/memory-refresher.ts`: re-retrieval of memory, code context and instincts while a run
//! goes on.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_contracts::core::event_bus::{
    LearningEvent, MemoryReRetrievedEvent, MemoryTopicShiftedEvent, ReRetrievalReason,
};
use sb_contracts::memory::entry::MemoryScope;
use sb_contracts::memory::manager::{IMemoryManager, MemoryResult};
use sb_contracts::memory::query::{
    BaseRetrievalOptions, RetrievalMode, RetrievalOptions, RetrievalResult, TextMode,
};
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline};
use sb_contracts::rag::types::{SearchOptions, SearchResult};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_kernel::agent_core::engine::instinct_scope::{InstinctOwner, instinct_user_id_of};
use sb_learning::agents::instinct_retriever::{InsightResult, InstinctRetriever};
use sb_retrieval::rag::chunker::compute_content_hash;
use sb_retrieval::rag::vector_math::dense_cosine_similarity;
use sb_rt::{Emit, Task, all, date_now, race, set_timeout, start};

use crate::SessionError;
use crate::agents::log;

/// Where the re-retrieved instincts come from.
pub trait InsightSource {
    /// `getInsightsForTask(task, undefined, userId)`: the call runs to its first await.
    fn get_insights_for_task(
        &self,
        task: JsString,
        user_id: Option<String>,
    ) -> LocalFuture<'static, Result<InsightResult, AppError>>;
}

impl InsightSource for InstinctRetriever {
    fn get_insights_for_task(
        &self,
        task: JsString,
        user_id: Option<String>,
    ) -> LocalFuture<'static, Result<InsightResult, AppError>> {
        let insights = self.get_insights_for_task(task, None, user_id);
        Box::pin(async move { insights.await.map_err(|e| AppError::new(e.to_string())) })
    }
}

/// What a refresher works with; everything is optional.
#[derive(Clone, Default)]
pub struct MemoryRefresherDeps {
    /// The chat this refresher serves. Fallback only: `refresh` takes the chat per call.
    pub chat_id: Option<String>,
    /// The person and the project this run belongs to.
    pub user_id: Option<String>,
    /// Whose instincts re-retrieval returns when not `user_id`'s.
    pub instinct_owner: Option<InstinctOwner>,
    pub project_id: Option<String>,
    pub memory_manager: Option<Rc<dyn IMemoryManager>>,
    pub rag_pipeline: Option<Rc<dyn IRAGPipeline>>,
    pub instinct_retriever: Option<Rc<dyn InsightSource>>,
    pub embedding_provider: Option<Rc<dyn IEmbeddingProvider>>,
    pub event_bus: Option<Rc<dyn Emit<LearningEvent>>>,
}

/// Who the run a refresher serves belongs to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefresherIdentity {
    pub user_id: Option<String>,
    pub instinct_owner: Option<InstinctOwner>,
    pub project_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshReason {
    Periodic,
    TopicShift,
    BudgetExhausted,
    None,
    Skipped,
}

impl RefreshReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Periodic => "periodic",
            Self::TopicShift => "topic_shift",
            Self::BudgetExhausted => "budget_exhausted",
            Self::None => "none",
            Self::Skipped => "skipped",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShouldRefreshResult {
    pub should: bool,
    pub reason: RefreshReason,
    /// Cosine distance when the reason is a topic shift.
    pub cosine_distance: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RefreshResult {
    pub triggered: bool,
    pub reason: RefreshReason,
    pub new_memory_context: Option<JsString>,
    pub new_rag_context: Option<JsString>,
    pub new_insights: Option<Vec<JsString>>,
    pub new_instinct_ids: Option<Vec<String>>,
    pub duration_ms: f64,
    pub retrieval_number: f64,
}

impl RefreshResult {
    fn skipped(duration_ms: f64, retrieval_number: f64) -> Self {
        Self {
            triggered: false,
            reason: RefreshReason::Skipped,
            new_memory_context: None,
            new_rag_context: None,
            new_insights: None,
            new_instinct_ids: None,
            duration_ms,
            retrieval_number,
        }
    }
}

/// The most content hashes tracked; past it deduplication is best-effort.
const MAX_CONTENT_HASHES: usize = 10_000;
/// The most texts `seed_content_hashes` takes.
const MAX_SEED_INPUTS: usize = 500;

#[derive(Default)]
struct State {
    retrieval_count: f64,
    last_retrieval_iteration: f64,
    last_topic_embedding: Option<Vec<f64>>,
    injected: HashSet<String>,
    budget_exhausted_logged: bool,
}

impl State {
    fn track(&mut self, hash: String) {
        if self.injected.len() < MAX_CONTENT_HASHES {
            self.injected.insert(hash);
        }
    }

    /// Whether the content is new; it is tracked then.
    fn take_new(&mut self, content: &JsString) -> bool {
        let hash = compute_content_hash(content);
        if self.injected.contains(&hash) {
            return false;
        }
        self.track(hash);
        true
    }
}

struct Inner {
    config: ReRetrievalConfig,
    deps: MemoryRefresherDeps,
    state: RefCell<State>,
}

/// Clones are handles to one refresher.
#[derive(Clone)]
pub struct MemoryRefresher(Rc<Inner>);

#[derive(Clone)]
enum Retrieved {
    Memory(Option<Result<MemoryResult<Vec<RetrievalResult>>, AppError>>),
    Rag(Option<Result<Vec<SearchResult>, AppError>>),
    Insights(Option<Result<InsightResult, AppError>>),
}

fn joined(parts: &[&JsString]) -> JsString {
    let mut out = JsString::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            out.push_str("\n---\n");
        }
        out.push(part);
    }
    out
}

impl MemoryRefresher {
    pub fn new(config: ReRetrievalConfig, deps: MemoryRefresherDeps) -> Self {
        Self(Rc::new(Inner {
            config,
            deps,
            state: RefCell::default(),
        }))
    }

    /// Whether a re-retrieval should be triggered.
    pub async fn should_refresh(
        &self,
        iteration: f64,
        recent_context: &JsString,
        session_id: &str,
    ) -> Result<ShouldRefreshResult, SessionError> {
        let answer = |should, reason, cosine_distance| {
            Ok(ShouldRefreshResult {
                should,
                reason,
                cosine_distance,
            })
        };
        let config = &self.0.config;
        if !config.enabled {
            return answer(false, RefreshReason::None, None);
        }

        if self.0.state.borrow().retrieval_count >= config.max_re_retrievals {
            let logged =
                std::mem::replace(&mut self.0.state.borrow_mut().budget_exhausted_logged, true);
            if !logged {
                // Keep newlines and escapes out of the log.
                let safe = session_id.replace(['\n', '\r', '\u{1b}'], "");
                // There may be no logger.
                let _ = log::debug(
                    &format!(
                        "Re-retrieval budget exhausted ({} max) for session {safe}",
                        sb_js::number::number_to_string(config.max_re_retrievals)
                    ),
                    [],
                );
            }
            return answer(false, RefreshReason::BudgetExhausted, None);
        }

        // Periodic first: if due, spare the embedding call.
        if iteration >= self.0.state.borrow().last_retrieval_iteration + config.interval {
            return answer(true, RefreshReason::Periodic, None);
        }

        // Topic shift, only as an early trigger between periodic intervals.
        if config.topic_shift_enabled
            && let Some(provider) = self.0.deps.embedding_provider.clone()
        {
            let (provider, texts) = (provider.clone(), vec![recent_context.clone()]);
            match start(async move { provider.embed(texts).await }).await {
                Ok(batch) => {
                    let current = batch.embeddings.into_iter().next().unwrap_or_default();
                    if !current.is_empty() {
                        let mut state = self.0.state.borrow_mut();
                        if let Some(last) = &state.last_topic_embedding {
                            // Another length (a changed provider) counts as a shift.
                            if current.len() != last.len() {
                                state.last_topic_embedding = Some(current);
                                return answer(true, RefreshReason::TopicShift, Some(1.0));
                            }
                            let distance = 1.0 - dense_cosine_similarity(&current, last);
                            if distance > config.topic_shift_threshold {
                                state.last_topic_embedding = Some(current);
                                return answer(true, RefreshReason::TopicShift, Some(distance));
                            }
                        }
                        state.last_topic_embedding = Some(current);
                    }
                }
                Err(_) => log::debug("Topic shift embedding failed, skipping", [])?,
            }
        }

        answer(false, RefreshReason::None, None)
    }

    /// Retrieve from memory, code and instincts in parallel, drop what was already injected, and
    /// return what is new.
    pub async fn refresh(
        &self,
        query: JsString,
        session_id: String,
        reason: Option<RefreshReason>,
        iteration: Option<f64>,
        cosine_distance: Option<f64>,
        chat_id: Option<String>,
    ) -> Result<RefreshResult, SessionError> {
        let started = date_now();
        let retrieval_number = self.0.state.borrow().retrieval_count + 1.0;

        // The timeout does not stop the retrieval: when it wins, the late one must not count,
        // move the cadence or book content as injected.
        let abandoned = Rc::new(Cell::new(false));
        let timeout: Task<Result<RefreshResult, SessionError>> = Task::pending();
        let timeout_ms = self.0.config.timeout_ms;
        let timer = {
            let abandoned = abandoned.clone();
            let timeout = timeout.clone();
            set_timeout(timeout_ms, move || {
                abandoned.set(true);
                timeout.settle(Err(AppError::new(format!(
                    "Re-retrieval timed out after {}ms",
                    sb_js::number::number_to_string(timeout_ms)
                ))
                .into()));
            })
        };
        let chat_id = self.resolve_chat_id(chat_id.as_deref(), &session_id);
        let retrieval = start(self.clone().do_refresh(
            query,
            session_id,
            reason.unwrap_or(RefreshReason::Periodic),
            iteration.unwrap_or(0.0),
            cosine_distance,
            chat_id,
            abandoned,
        ));
        let won = race(vec![retrieval, timeout]).await.value;
        let result = match won {
            Ok(result) => Ok(result),
            Err(error) => {
                // Not fatal.
                let message = match &error {
                    SessionError::Collaborator(error) => error.message.clone(),
                    other => other.to_string(),
                };
                log::warn(&format!("Re-retrieval failed: {message}"), [])
                    .map(|()| RefreshResult::skipped(date_now() - started, retrieval_number))
            }
        };
        timer.clear();
        result
    }

    /// Seed the hashes of context already injected, so it is not injected again.
    pub fn seed_content_hashes(&self, texts: &[JsString]) {
        let mut state = self.0.state.borrow_mut();
        for text in texts.iter().take(MAX_SEED_INPUTS) {
            if !text.is_empty() {
                state.track(compute_content_hash(text));
            }
        }
    }

    /// The chat whose memory a refresh recalls: the call's, else the refresher's, else the
    /// session id.
    fn resolve_chat_id(&self, chat_id: Option<&str>, session_id: &str) -> Option<String> {
        let resolved = chat_id
            .or(self.0.deps.chat_id.as_deref())
            .unwrap_or(session_id);
        (!resolved.is_empty()).then(|| resolved.to_owned())
    }

    /// What this recall may see: the keys the run does not know are left out.
    fn recall_scope(&self, chat_id: Option<String>) -> Option<MemoryScope> {
        let known = |v: &Option<String>| v.clone().filter(|v| !v.is_empty());
        let scope = MemoryScope {
            user_id: known(&self.0.deps.user_id),
            chat_id: chat_id.filter(|c| !c.is_empty()),
            project_id: known(&self.0.deps.project_id),
        };
        (scope != MemoryScope::default()).then_some(scope)
    }

    #[allow(clippy::too_many_arguments)]
    async fn do_refresh(
        self,
        query: JsString,
        session_id: String,
        reason: RefreshReason,
        iteration: f64,
        cosine_distance: Option<f64>,
        chat_id: Option<String>,
        abandoned: Rc<Cell<bool>>,
    ) -> Result<RefreshResult, SessionError> {
        let started = date_now();
        let retrieval_number = self.0.state.borrow().retrieval_count + 1.0;
        let config = self.0.config.clone();
        let deps = self.0.deps.clone();

        // The three run at once; each is called here, in this order.
        let memory = {
            let manager = deps.memory_manager.clone();
            let options = RetrievalOptions {
                base: BaseRetrievalOptions {
                    limit: Some(config.memory_limit),
                    min_score: Some(0.15),
                    scope: self.recall_scope(chat_id),
                    ..Default::default()
                },
                mode: RetrievalMode::Text(TextMode {
                    query: query.clone(),
                    use_tf_idf: None,
                }),
            };
            start(async move {
                Retrieved::Memory(match manager {
                    Some(manager) => Some(manager.retrieve(options).await),
                    None => None,
                })
            })
        };
        let rag = {
            let pipeline = deps.rag_pipeline.clone();
            let query = query.clone();
            let options = SearchOptions {
                top_k: Some(config.rag_top_k),
                min_score: Some(0.2),
                ..Default::default()
            };
            start(async move {
                Retrieved::Rag(match pipeline {
                    Some(pipeline) => Some(pipeline.search(&query, Some(options)).await),
                    None => None,
                })
            })
        };
        let insights = {
            // The run's user, so their own teaching is retrievable and nobody else's is.
            let user_id =
                instinct_user_id_of(deps.user_id.as_deref(), deps.instinct_owner.as_ref())
                    .map(str::to_owned);
            let found = deps
                .instinct_retriever
                .as_ref()
                .map(|r| start(r.get_insights_for_task(query.clone(), user_id)));
            start(async move {
                Retrieved::Insights(match found {
                    Some(found) => Some(found.await),
                    None => None,
                })
            })
        };
        let retrieved = all(vec![memory, rag, insights]).await;

        // Everything below changes the refresher; a caller that gave up gets nothing.
        if abandoned.get() {
            return Ok(RefreshResult::skipped(
                date_now() - started,
                retrieval_number,
            ));
        }

        let mut out = RefreshResult {
            triggered: true,
            reason,
            ..RefreshResult::skipped(0.0, retrieval_number)
        };
        let (mut memory_count, mut rag_count, mut insight_count) = (0, 0, 0);
        for found in retrieved {
            match found {
                Retrieved::Memory(Some(Ok(Ok(entries)))) => {
                    let mut state = self.0.state.borrow_mut();
                    let new: Vec<&JsString> = entries
                        .iter()
                        .map(|r| &r.entry.base.content)
                        .filter(|content| state.take_new(content))
                        .collect();
                    if !new.is_empty() {
                        out.new_memory_context = Some(joined(&new));
                        memory_count = new.len();
                    }
                }
                Retrieved::Rag(Some(Ok(results))) => {
                    // Candidates only: nothing is booked until the formatter says it showed it.
                    let new: Vec<SearchResult> = {
                        let state = self.0.state.borrow();
                        results
                            .into_iter()
                            .filter(|r| {
                                !state
                                    .injected
                                    .contains(&compute_content_hash(&r.chunk.base.content))
                            })
                            .collect()
                    };
                    let Some(pipeline) = deps.rag_pipeline.as_ref().filter(|_| !new.is_empty())
                    else {
                        continue;
                    };
                    let (text, included) = match pipeline.format_context_with_spans(&new, None) {
                        Some(formatted) => {
                            let formatted = formatted?;
                            (formatted.text, formatted.included)
                        }
                        None => (pipeline.format_context(&new, None)?, new),
                    };
                    // Remember the spans as they were shown, so an unseen tail stays retrievable.
                    let mut state = self.0.state.borrow_mut();
                    for shown in &included {
                        state.track(compute_content_hash(&shown.chunk.base.content));
                    }
                    if !included.is_empty() {
                        out.new_rag_context = Some(text);
                        rag_count = included.len();
                    }
                }
                Retrieved::Insights(Some(Ok(result))) => {
                    let mut state = self.0.state.borrow_mut();
                    let mut ids = result.matched_instinct_ids.into_iter();
                    let (new, new_ids): (Vec<_>, Vec<_>) = result
                        .insights
                        .into_iter()
                        .map(|insight| (insight, ids.next()))
                        .filter(|(insight, _)| state.take_new(insight))
                        .unzip();
                    if !new.is_empty() {
                        insight_count = new.len();
                        out.new_insights = Some(new);
                        out.new_instinct_ids = Some(new_ids.into_iter().flatten().collect());
                    }
                }
                _ => {}
            }
        }

        {
            let mut state = self.0.state.borrow_mut();
            state.retrieval_count += 1.0;
            state.last_retrieval_iteration = iteration;
        }
        out.duration_ms = date_now() - started;

        if let Some(bus) = &deps.event_bus {
            let shifted = reason == RefreshReason::TopicShift;
            bus.emit(&LearningEvent::MemoryReRetrieved(MemoryReRetrievedEvent {
                session_id: session_id.clone(),
                reason: if shifted {
                    ReRetrievalReason::TopicShift
                } else {
                    ReRetrievalReason::Periodic
                },
                new_memory_count: memory_count as f64,
                new_rag_count: rag_count as f64,
                new_insight_count: insight_count as f64,
                duration_ms: out.duration_ms,
                retrieval_number,
                timestamp: date_now(),
            }));
            if shifted {
                bus.emit(&LearningEvent::MemoryTopicShifted(
                    MemoryTopicShiftedEvent {
                        session_id,
                        cosine_distance: cosine_distance.unwrap_or(config.topic_shift_threshold),
                        threshold: config.topic_shift_threshold,
                        previous_topic: query.clone(),
                        current_topic: query,
                        timestamp: date_now(),
                    },
                ));
            }
        }

        Ok(out)
    }
}
