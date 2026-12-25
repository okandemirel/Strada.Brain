//! The cases of `src/memory/unified/agentdb-adapter.test.ts` and `agentdb-adapter.persist.test.ts`
//! that reach a member something calls. The memory behind the adapter is a mock, as there.

#![allow(clippy::unwrap_used, clippy::string_slice)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::memory_interface::*;
use sb_contracts::memory::unified::unified_memory_interface::*;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_memory::memory::unified::agentdb_adapter::{AdaptedMemory, AgentDbAdapter};
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_memory::memory::unified::agentdb_retrieval::Hit;
use sb_memory::memory::unified::agentdb_sqlite::{EntryRef, entry_ref};
use sb_memory::memory::unified::task_execution_store::TaskExecutionStore;
use sb_memory::memory::unified::user_profile_store::UserProfileStore;
use sb_sqlite::Db;

mod agentdb_memory_common;
use agentdb_memory_common::{TempDir, run, standard};

/// What the mock is asked, and what it answers.
#[derive(Default)]
struct Script {
    calls: Vec<String>,
    hits: Vec<Hit>,
    tier_entries: Vec<EntryRef>,
    fail: Option<&'static str>,
    analysis: Option<Rc<StradaProjectAnalysis>>,
    stored: Vec<NewUnifiedEntry>,
    stats: Option<UnifiedMemoryStats>,
    health: Option<HnswHealth>,
}

#[derive(Clone, Default)]
struct Mock(Rc<RefCell<Script>>);

impl Mock {
    fn answer<T: 'static>(
        &self,
        call: String,
        value: T,
    ) -> LocalFuture<'static, Result<T, AppError>> {
        let mut script = self.0.borrow_mut();
        script.calls.push(call);
        let outcome = match script.fail {
            Some(message) => Err(AppError::new(message)),
            None => Ok(value),
        };
        Box::pin(std::future::ready(outcome))
    }

    fn calls(&self) -> Vec<String> {
        self.0.borrow().calls.clone()
    }
}

impl AdaptedMemory for Mock {
    fn initialize(&self) -> LocalFuture<'static, Result<(), AppError>> {
        self.answer("initialize".into(), ())
    }

    fn shutdown(&self) -> LocalFuture<'static, Result<(), AppError>> {
        self.answer("shutdown".into(), ())
    }

    fn retrieve(
        &self,
        query: &JsString,
        options: &RetrievalOptions,
    ) -> LocalFuture<'static, Result<Vec<Hit>, AppError>> {
        let call = format!(
            "retrieve {query:?} {} limit={:?}",
            options.mode.as_str(),
            options.base.limit
        );
        let hits = self.0.borrow().hits.clone();
        self.answer(call, hits)
    }

    fn retrieve_semantic(
        &self,
        query: &JsString,
        options: UnifiedMemoryQuery,
    ) -> LocalFuture<'static, Result<Vec<Hit>, AppError>> {
        let call = format!(
            "semantic {} limit={:?} types={:?}",
            query.to_string_lossy(),
            options.base.limit,
            options.base.types
        );
        let hits = self.0.borrow().hits.clone();
        self.answer(call, hits)
    }

    fn retrieve_hybrid(
        &self,
        query: &JsString,
        options: HybridOptions,
    ) -> LocalFuture<'static, Result<Vec<Hit>, AppError>> {
        let call = format!(
            "hybrid {} limit={:?} weight={:?}",
            query.to_string_lossy(),
            options.limit,
            options.semantic_weight
        );
        let hits = self.0.borrow().hits.clone();
        self.answer(call, hits)
    }

    fn cache_analysis(
        &self,
        _: StradaProjectAnalysis,
        project_path: String,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.answer(format!("cache {project_path}"), ())
    }

    fn get_cached_analysis(
        &self,
        project_path: &str,
        max_age_ms: Option<f64>,
    ) -> LocalFuture<'static, Result<Option<Rc<StradaProjectAnalysis>>, AppError>> {
        let found = self.0.borrow().analysis.clone();
        self.answer(format!("cached {project_path} {max_age_ms:?}"), found)
    }

    fn store_entry(
        &self,
        entry: NewUnifiedEntry,
    ) -> LocalFuture<'static, Result<EntryRef, AppError>> {
        self.0.borrow_mut().stored.push(entry);
        self.answer(
            "store".into(),
            stored("mem_123", "conversation", "kept", 0.0),
        )
    }

    fn get_by_tier(
        &self,
        tier: MemoryTier,
    ) -> LocalFuture<'static, Result<Vec<EntryRef>, AppError>> {
        let found = if tier == MemoryTier::Working {
            self.0.borrow().tier_entries.clone()
        } else {
            Vec::new()
        };
        self.answer(format!("tier {}", tier.as_str()), found)
    }

    fn get_stats(&self) -> Result<UnifiedMemoryStats, AppError> {
        Ok(self.0.borrow().stats.clone().unwrap())
    }

    fn get_index_health(&self) -> Result<HnswHealth, AppError> {
        Ok(self.0.borrow().health.clone().unwrap())
    }

    fn get_user_profile_store(&self) -> Option<Rc<UserProfileStore>> {
        None
    }

    fn get_task_execution_store(&self) -> Option<Rc<TaskExecutionStore>> {
        None
    }
}

/// An entry as the memory gives it out.
fn stored(id: &str, kind: &str, content: &str, created_at: f64) -> EntryRef {
    let base = MemoryEntryBase {
        id: id.to_owned(),
        content: content.into(),
        created_at,
        last_accessed_at: Some(created_at),
        access_count: 0.0,
        tags: Vec::new(),
        importance: MemoryImportance::Medium,
        archived: false,
        embedding: None,
        metadata: Object::new(),
        chat_id: Some("chat_1".to_owned()),
        user_id: None,
        project_id: None,
        shared: None,
        unified: None,
        read_from: Object::new(),
    };
    entry_ref(UnifiedMemoryEntry {
        base,
        state: UnifiedState {
            embedding_provenance: None,
            domain: None,
            tier: MemoryTier::Working,
            expires_at: None,
            importance_score: 0.5,
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: None,
            version: None,
        },
        body: MemoryEntryBody::Other(Some(kind.to_owned())),
    })
}

fn hit(id: &str, kind: &str, content: &str, score: f64) -> Hit {
    Hit {
        entry: stored(id, kind, content, 1.0),
        score,
        match_reason: None,
        matched_terms: None,
    }
}

fn with_hits(hits: Vec<Hit>) -> (Mock, AgentDbAdapter<Mock>) {
    let mock = Mock::default();
    mock.0.borrow_mut().hits = hits;
    (mock.clone(), AgentDbAdapter::new(mock))
}

fn failing(message: &'static str) -> (Mock, AgentDbAdapter<Mock>) {
    let (mock, adapter) = with_hits(Vec::new());
    mock.0.borrow_mut().fail = Some(message);
    (mock, adapter)
}

fn options(mode: RetrievalMode, limit: Option<f64>) -> RetrievalOptions {
    RetrievalOptions {
        base: BaseRetrievalOptions {
            limit,
            ..BaseRetrievalOptions::default()
        },
        mode,
    }
}

fn text(query: &str, limit: Option<f64>) -> RetrievalOptions {
    let mode = RetrievalMode::Text(TextMode {
        query: query.into(),
        use_tf_idf: None,
    });
    options(mode, limit)
}

fn semantic(query: &str, limit: Option<f64>) -> RetrievalOptions {
    let mode = RetrievalMode::Semantic(SemanticMode {
        query: query.into(),
        embedding: None,
    });
    options(mode, limit)
}

fn hybrid(query: &str, limit: Option<f64>, weight: Option<f64>) -> RetrievalOptions {
    let mode = RetrievalMode::Hybrid(HybridMode {
        query: query.into(),
        semantic_weight: weight,
    });
    options(mode, limit)
}

fn chat(chat_id: &str) -> RetrievalOptions {
    let mode = RetrievalMode::Chat(ChatMode {
        chat_id: chat_id.to_owned(),
        query: None,
    });
    options(mode, None)
}

fn entry_ids(results: &[RetrievalResult]) -> Vec<String> {
    results.iter().map(|r| r.entry.base.id.clone()).collect()
}

fn conversation_ids(results: &[RetrievalResult<ConversationMemoryEntry>]) -> Vec<String> {
    results.iter().map(|r| r.entry.base.id.clone()).collect()
}

fn search(chat_query: &str, limit: Option<f64>) -> Option<ChatSearchOptions> {
    Some(ChatSearchOptions {
        base: BaseRetrievalOptions {
            limit,
            ..BaseRetrievalOptions::default()
        },
        query: Some(chat_query.into()),
    })
}

#[test]
fn initialize_delegates_and_returns_the_result() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        assert_eq!(adapter.initialize().await.unwrap(), Ok(()));
        assert_eq!(mock.calls(), ["initialize"]);
    });
}

#[test]
fn shutdown_delegates_and_returns_the_result() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        assert_eq!(adapter.shutdown().await.unwrap(), Ok(()));
        assert_eq!(mock.calls(), ["shutdown"]);
    });
}

#[test]
fn routes_a_text_query_to_retrieve_semantic() {
    run(async {
        let (mock, adapter) = with_hits(vec![hit("mem_1", "conversation", "hello", 0.95)]);
        let mut wanted = text("hello", Some(5.0));
        wanted.base.min_score = Some(0.1);
        let found = adapter.retrieve(wanted).await.unwrap().unwrap();
        assert_eq!(found.len(), 1);
        let MemoryEntryBody::Conversation(fields) = &found[0].entry.body else {
            panic!("not a conversation");
        };
        assert_eq!(fields.user_message, JsString::from("hello"));
        assert_eq!(mock.calls(), ["semantic hello limit=Some(10.0) types=None"]);
    });
}

fn assert_note(found: &[RetrievalResult], id: &str, content: &str) {
    assert_eq!(found[0].entry.base.id, id);
    assert_eq!(found[0].entry.base.content, JsString::from(content));
    let MemoryEntryBody::Note(note) = &found[0].entry.body else {
        panic!("not a note");
    };
    assert_eq!(note.source, JsString::from("user"));
}

#[test]
fn routes_a_semantic_query_to_retrieve_semantic() {
    run(async {
        let (mock, adapter) = with_hits(vec![hit("mem_2", "note", "relevant", 0.88)]);
        let wanted = semantic("relevant topic", Some(10.0));
        let found = adapter.retrieve(wanted).await.unwrap().unwrap();
        assert_note(&found, "mem_2", "relevant");
        assert_eq!(
            mock.calls(),
            ["semantic relevant topic limit=Some(20.0) types=None"]
        );
    });
}

#[test]
fn routes_a_hybrid_query_to_retrieve_hybrid() {
    run(async {
        let (mock, adapter) = with_hits(vec![hit("mem_hybrid", "note", "hybrid result", 0.82)]);
        let wanted = hybrid("hybrid query", Some(4.0), Some(0.6));
        let found = adapter.retrieve(wanted).await.unwrap().unwrap();
        assert_note(&found, "mem_hybrid", "hybrid result");
        assert_eq!(
            mock.calls(),
            ["hybrid hybrid query limit=Some(8.0) weight=Some(0.6)"]
        );
    });
}

#[test]
fn forwards_a_type_filter_and_drops_other_types_on_the_hybrid_path() {
    run(async {
        let (mock, adapter) = with_hits(vec![
            hit("mem_c", "conversation", "talk", 0.9),
            hit("mem_n", "note", "jot", 0.8),
        ]);
        let notes = |mut wanted: RetrievalOptions| {
            wanted.base.types = Some(vec![MemoryEntryType::Note]);
            wanted
        };
        let found = adapter.retrieve(notes(text("q", Some(5.0)))).await;
        assert_eq!(entry_ids(&found.unwrap().unwrap()), ["mem_n"]);
        assert!(mock.calls()[0].ends_with("types=Some([Note])"));
        let found = adapter.retrieve(notes(hybrid("q", Some(5.0), None))).await;
        assert_eq!(entry_ids(&found.unwrap().unwrap()), ["mem_n"]);
    });
}

#[test]
fn falls_back_to_retrieve_when_the_query_is_empty() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        assert_eq!(adapter.retrieve(text("", None)).await.unwrap(), Ok(vec![]));
        assert_eq!(mock.calls().len(), 1);
        assert!(mock.calls()[0].starts_with("retrieve "));
        assert!(mock.calls()[0].ends_with("text limit=None"));
    });
}

#[test]
fn returns_recent_chat_entries_for_chat_mode_without_a_query() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        assert_eq!(adapter.retrieve(chat("chat_1")).await.unwrap(), Ok(vec![]));
        assert_eq!(
            mock.calls(),
            ["tier working", "tier ephemeral", "tier persistent"]
        );
    });
}

#[test]
fn keeps_the_tfidf_path_for_type_mode() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        let mode = RetrievalMode::Type(TypeMode {
            query: Some("test".into()),
        });
        let found = adapter.retrieve(options(mode, None)).await.unwrap();
        assert_eq!(found, Ok(vec![]));
        assert_eq!(mock.calls().len(), 1);
        assert!(mock.calls()[0].starts_with("retrieve "));
        assert!(mock.calls()[0].contains("type limit=None"));
    });
}

#[test]
fn returns_err_when_retrieve_semantic_throws() {
    run(async {
        let (_, adapter) = failing("semantic failed");
        let found = adapter.retrieve(text("hello", None)).await.unwrap();
        assert_eq!(found.unwrap_err().message, "semantic failed");
    });
}

#[test]
fn returns_err_when_the_chat_history_lookup_fails() {
    run(async {
        let (_, adapter) = failing("retrieval failed");
        let found = adapter.retrieve(chat("chat_1")).await.unwrap();
        assert_eq!(found.unwrap_err().message, "retrieval failed");
    });
}

#[test]
fn semantic_results_come_back_wrapped_in_ok() {
    run(async {
        let (mock, adapter) = with_hits(vec![hit("mem_3", "note", "semantic result", 0.92)]);
        let wanted = semantic("semantic query", Some(3.0));
        let found = adapter.retrieve(wanted).await.unwrap().unwrap();
        assert_note(&found, "mem_3", "semantic result");
        assert_eq!(
            mock.calls(),
            ["semantic semantic query limit=Some(6.0) types=None"]
        );
    });
}

#[test]
fn a_semantic_search_that_throws_is_err() {
    run(async {
        let (_, adapter) = failing("search broke");
        let found = adapter.retrieve(semantic("query", None)).await.unwrap();
        assert_eq!(found.unwrap_err().message, "search broke");
    });
}

fn analysis() -> StradaProjectAnalysis {
    sb_memory::memory::file_memory_manager::analysis_from_json(&Value::Object(Object::new()))
}

#[test]
fn returns_the_analysis_the_memory_has() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        let mut kept = analysis();
        kept.analyzed_at = 5.0;
        mock.0.borrow_mut().analysis = Some(Rc::new(kept.clone()));
        let found = adapter.get_cached_analysis("/test/path", None).await;
        assert_eq!(found.unwrap(), Ok(Some(kept)));
        assert_eq!(mock.calls(), ["cached /test/path None"]);
    });
}

#[test]
fn returns_none_when_the_memory_has_no_analysis() {
    run(async {
        let (_, adapter) = with_hits(Vec::new());
        let found = adapter.get_cached_analysis("/test/path", None).await;
        assert_eq!(found.unwrap(), Ok(None));
    });
}

#[test]
fn passes_the_max_age_on() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        let found = adapter
            .get_cached_analysis("/test/path", Some(60_000.0))
            .await;
        assert_eq!(found.unwrap(), Ok(None));
        assert_eq!(mock.calls(), ["cached /test/path Some(60000.0)"]);
    });
}

#[test]
fn stores_conversation_metadata_through_store_entry() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        let options = StoreConversationOptions {
            tags: Some(vec!["a".into(), "b".into()]),
            importance: Some(MemoryImportance::High),
            turn_number: Some(7.0),
            user_message: Some("user says hi".into()),
            assistant_message: Some("assistant says hi".into()),
            user_id: None,
        };
        let id = adapter
            .store_conversation("chat_1", &"test summary".into(), Some(options))
            .await
            .unwrap();
        assert_eq!(id, Ok("mem_123".to_owned()));
        let script = mock.0.borrow();
        let new = &script.stored[0];
        assert_eq!(
            new.entry.body,
            MemoryEntryBody::Other(Some("conversation".into()))
        );
        assert_eq!(new.entry.content, JsString::from("test summary"));
        assert_eq!(new.entry.chat_id.as_deref(), Some("chat_1"));
        assert_eq!(new.state.tier, MemoryTier::Working);
        assert_eq!(new.entry.importance, MemoryImportance::High);
        let tags: Vec<String> = new
            .entry
            .tags
            .iter()
            .map(JsString::to_string_lossy)
            .collect();
        assert_eq!(tags, ["a", "b", "conversation"]);
        assert_eq!(
            sb_js::json::stringify(&Value::Object(new.entry.metadata.clone())).unwrap(),
            r#"{"userMessage":"user says hi","assistantMessage":"assistant says hi","turnNumber":7}"#
        );
    });
}

#[test]
fn handles_missing_options() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        let id = adapter
            .store_conversation("chat_2", &"summary".into(), None)
            .await
            .unwrap();
        assert_eq!(id, Ok("mem_123".to_owned()));
        let new = &mock.0.borrow().stored[0];
        assert_eq!(new.entry.chat_id.as_deref(), Some("chat_2"));
        assert_eq!(new.entry.importance, MemoryImportance::Medium);
    });
}

#[test]
fn returns_err_when_store_entry_throws() {
    run(async {
        let (_, adapter) = failing("store failed");
        let id = adapter
            .store_conversation("chat_1", &"summary".into(), None)
            .await
            .unwrap();
        assert_eq!(id.unwrap_err().message, "store failed");
    });
}

#[test]
fn delegates_cache_analysis() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        let kept = adapter.cache_analysis(analysis(), "/test/path", None).await;
        assert_eq!(kept.unwrap(), Ok(()));
        assert_eq!(mock.calls(), ["cache /test/path"]);
    });
}

#[test]
fn ignores_the_ttl_option() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        let ttl = Some(CacheAnalysisOptions {
            ttl: Some(60_000.0),
        });
        let kept = adapter.cache_analysis(analysis(), "/test/path", ttl).await;
        assert_eq!(kept.unwrap(), Ok(()));
        assert_eq!(mock.calls(), ["cache /test/path"]);
    });
}

/// The statistics of an empty memory, for a mock to change.
fn statistics() -> UnifiedMemoryStats {
    let temp = TempDir::new();
    let memory = AgentDbMemory::new(standard(&temp.path()), Db::spawn().unwrap());
    let mut stats = memory.get_stats().unwrap();
    stats.base.total_entries = 50.0;
    stats.base.conversation_count = 20.0;
    stats.hnsw_stats.max_elements = 11_100.0;
    stats
}

fn healthy(mock: &Mock, is_healthy: bool, issues: &[&str]) {
    mock.0.borrow_mut().health = Some(HnswHealth {
        is_healthy,
        issues: issues.iter().map(|i| (*i).into()).collect(),
        fill_ratio: 0.05,
        average_connections: 12.0,
        fragmentation_ratio: 0.01,
    });
}

#[test]
fn get_stats_returns_the_memorys_statistics() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        mock.0.borrow_mut().stats = Some(statistics());
        let stats = adapter.get_stats().unwrap();
        assert_eq!(stats.total_entries, 50.0);
        assert_eq!(stats.conversation_count, 20.0);
    });
}

#[test]
fn synthesizes_health_from_statistics_and_index_health() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        mock.0.borrow_mut().stats = Some(statistics());
        healthy(&mock, true, &[]);
        let health = adapter.get_health().unwrap();
        assert!(health.healthy);
        assert!(health.issues.is_empty());
        assert_eq!(health.index_health, IndexHealth::Healthy);
        assert!(health.storage_usage_percent > 0.0);
    });
}

#[test]
fn reports_unhealthy_when_the_index_has_issues() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        mock.0.borrow_mut().stats = Some(statistics());
        healthy(&mock, false, &["Index fragmented", "Too many deletions"]);
        let health = adapter.get_health().unwrap();
        assert!(!health.healthy);
        assert!(!health.issues.is_empty());
        assert_ne!(health.index_health, IndexHealth::Healthy);
    });
}

#[test]
fn reports_a_capacity_warning_near_the_limit() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        let mut stats = statistics();
        stats.base.total_entries = 10_000.0;
        mock.0.borrow_mut().stats = Some(stats);
        healthy(&mock, true, &[]);
        let health = adapter.get_health().unwrap();
        assert!(
            health
                .issues
                .contains(&JsString::from("Memory near capacity"))
        );
    });
}

// The four `getChatHistory()` cases, through the chat lookup that still walks the tiers.

fn history(entries: Vec<EntryRef>) -> (Mock, AgentDbAdapter<Mock>) {
    let (mock, adapter) = with_hits(Vec::new());
    mock.0.borrow_mut().tier_entries = entries;
    (mock, adapter)
}

#[test]
fn collects_conversation_entries_across_the_tiers() {
    run(async {
        let first = stored(
            "mem_100",
            "conversation",
            "User asked about deployment",
            1.0,
        );
        first
            .borrow_mut()
            .base
            .metadata
            .insert("userMessage", "How do I deploy?");
        let second = stored("mem_101", "conversation", "Follow-up question", 2.0);
        let (mock, adapter) = history(vec![first, second]);
        let found = adapter.retrieve_from_chat("chat_1", None).await;
        let found = found.unwrap().unwrap();
        assert_eq!(conversation_ids(&found), ["mem_101", "mem_100"]);
        let fields = &found[0].entry.body;
        assert_eq!(fields.user_message, JsString::from("Follow-up question"));
        let fields = &found[1].entry.body;
        assert_eq!(fields.user_message, JsString::from("How do I deploy?"));
        assert_eq!(mock.calls().len(), 3);
    });
}

#[test]
fn filters_out_entries_that_are_no_conversations() {
    run(async {
        let (_, adapter) = history(vec![
            stored("mem_200", "conversation", "A conversation entry", 1.0),
            stored("mem_201", "note", "A note entry", 2.0),
        ]);
        let found = adapter.retrieve_from_chat("chat_1", None).await;
        assert_eq!(conversation_ids(&found.unwrap().unwrap()), ["mem_200"]);
    });
}

#[test]
fn an_empty_chat_has_no_entries() {
    run(async {
        let (_, adapter) = history(Vec::new());
        let found = adapter.retrieve_from_chat("chat_empty", None).await;
        assert_eq!(found.unwrap(), Ok(vec![]));
    });
}

#[test]
fn returns_err_when_the_tier_retrieval_throws() {
    run(async {
        let (_, adapter) = failing("db error");
        let found = adapter.retrieve_from_chat("chat_1", None).await;
        assert_eq!(found.unwrap().unwrap_err().message, "db error");
    });
}

#[test]
fn retrieve_from_chat_asks_in_chat_mode_and_keeps_conversations() {
    run(async {
        let (mock, adapter) = with_hits(vec![
            hit("mem_300", "conversation", "matching conversation", 0.85),
            hit("mem_301", "note", "matching note", 0.75),
        ]);
        let found = adapter
            .retrieve_from_chat("chat_1", search("test query", Some(5.0)))
            .await;
        assert_eq!(conversation_ids(&found.unwrap().unwrap()), ["mem_300"]);
        assert_eq!(mock.calls().len(), 1);
        assert_eq!(
            mock.calls()[0],
            format!(
                "retrieve {:?} chat limit=Some(10.0)",
                JsString::from("test query")
            )
        );
    });
}

#[test]
fn returns_the_most_recent_chat_entries_without_a_query() {
    run(async {
        let (mock, adapter) = history(vec![stored(
            "mem_recent",
            "conversation",
            "latest message",
            3.0,
        )]);
        let found = adapter.retrieve_from_chat("chat_1", None).await;
        let found = found.unwrap().unwrap();
        assert_eq!(conversation_ids(&found), ["mem_recent"]);
        assert_eq!(found[0].score, 1.0);
        assert!(mock.calls().iter().all(|c| c.starts_with("tier ")));
    });
}

#[test]
fn returns_err_when_retrieve_throws() {
    run(async {
        let (_, adapter) = failing("retrieve failed");
        let found = adapter
            .retrieve_from_chat("chat_1", search("test", None))
            .await;
        assert_eq!(found.unwrap().unwrap_err().message, "retrieve failed");
    });
}

// The two ownership cases, through the store call something still makes.

#[test]
fn passes_the_owner_through_to_store_entry() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        let options = StoreConversationOptions {
            user_id: Some("alice".into()),
            ..StoreConversationOptions::default()
        };
        adapter
            .store_conversation("chat-A", &"owned".into(), Some(options))
            .await
            .unwrap()
            .unwrap();
        let new = &mock.0.borrow().stored[0];
        assert_eq!(new.entry.chat_id.as_deref(), Some("chat-A"));
        assert_eq!(new.entry.user_id.as_deref(), Some("alice"));
    });
}

#[test]
fn writes_no_owner_when_none_is_given() {
    run(async {
        let (mock, adapter) = with_hits(Vec::new());
        let options = StoreConversationOptions {
            user_id: Some(String::new()),
            ..StoreConversationOptions::default()
        };
        adapter
            .store_conversation("chat-A", &"plain".into(), Some(options))
            .await
            .unwrap()
            .unwrap();
        let new = &mock.0.borrow().stored[0];
        assert_eq!(new.entry.user_id, None);
        assert_eq!(new.entry.project_id, None);
        assert_eq!(new.entry.shared, None);
    });
}

/// `retrievePaginated slices processed retrieval results`: the results it slices.
#[test]
fn retrieval_keeps_the_processed_results_in_order() {
    run(async {
        let (_, adapter) = with_hits(vec![
            hit("mem_1", "note", "one", 0.9),
            hit("mem_2", "note", "two", 0.8),
            hit("mem_3", "note", "three", 0.7),
        ]);
        let found = adapter.retrieve(text("note", Some(10.0))).await;
        assert_eq!(
            entry_ids(&found.unwrap().unwrap()),
            ["mem_1", "mem_2", "mem_3"]
        );
    });
}

/// `agentdb-adapter.persist.test.ts`, MEM-21.
#[test]
fn the_store_wrappers_embed_redacted_text() {
    run(async {
        // Built from two pieces: no file holds a text that looks like a key.
        let token = ["ghp_", "abcdefghijklmnopqrstuvwxyz123456"].concat();
        let temp = TempDir::new();
        let embedded: Rc<RefCell<Vec<String>>> = Rc::default();
        let seen = embedded.clone();
        let mut config = standard(&temp.path());
        config.dimensions = 8.0;
        config.enable_auto_tiering = false;
        config.embedding_provider = agentdb_memory_common::provider(move |text| {
            seen.borrow_mut().push(text.to_string_lossy());
            Ok(vec![0.1, -0.2, 0.3, -0.4, 0.5, -0.6, 0.7, -0.8])
        });
        let adapter = AgentDbAdapter::new(AgentDbMemory::new(config, Db::spawn().unwrap()));
        adapter.initialize().await.unwrap().unwrap();
        let shared = format!("user shared {token}");
        adapter
            .store_conversation("chat-1", &shared.as_str().into(), None)
            .await
            .unwrap()
            .unwrap();
        let mut leaking = analysis();
        leaking.analyzed_at = sb_rt::date_now();
        leaking
            .modules
            .push(sb_contracts::intelligence::strada_analyzer::ModuleInfo {
                name: token.clone(),
                class_name: String::new(),
                file_path: String::new(),
                namespace: String::new(),
                systems: Vec::new(),
                services: Vec::new(),
                dependencies: Vec::new(),
                line_number: 1.0,
            });
        adapter
            .cache_analysis(leaking, "/project", None)
            .await
            .unwrap()
            .unwrap();
        adapter.shutdown().await.unwrap().unwrap();
        assert!(embedded.borrow().len() >= 2);
        assert!(embedded.borrow().iter().all(|t| !t.contains(&token)));
    });
}
