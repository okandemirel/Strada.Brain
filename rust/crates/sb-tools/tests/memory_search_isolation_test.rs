//! `src/agents/tools/memory-search.isolation.test.ts`
//!
//! `AgentDBMemory` and `AgentDBAdapter` are not ported. The memory here stores what the adapter
//! stores and answers through the ported retrieval filter, the one every retrieval path of the
//! original applies, over what the tool asked. It ranks in the ported vector store: for the
//! text-index rows over the ported histogram vectors (what AgentDB indexes without a provider),
//! for the vector-index rows over the test's own hash embedding.

#![allow(clippy::unwrap_used, clippy::unimplemented)]

mod common;
mod misc_support;

use std::cell::RefCell;
use std::rc::Rc;

use common::text;
use misc_support::{call, chunk, context, project, vector_entry};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::entry::*;
use sb_contracts::memory::manager::*;
use sb_contracts::memory::query::*;
use sb_contracts::memory::unified::unified_memory_interface::{
    UnifiedMemoryConfig, default_memory_config,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_memory::memory::retrieval_filters::{
    FilterableEntry, RetrievalFilters, matches_retrieval_filters, to_retrieval_filters,
};
use sb_memory::memory::unified::agentdb_vector::histogram_embedding;
use sb_retrieval::rag::vector_store::FileVectorStore;
use sb_tools::agents::tools::memory_search::MemorySearchTool;

const DIMS: usize = 8;

/// The original's `hashEmbedding`: a deterministic bag-of-words vector.
fn hash_embedding(said: &str) -> Vec<f64> {
    let mut v = vec![0.0; DIMS];
    let lower = said.to_lowercase();
    for word in lower
        .split(|c: char| !c.is_ascii_lowercase())
        .filter(|w| !w.is_empty())
    {
        let h = word
            .bytes()
            .fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(u32::from(c)));
        v[h as usize % DIMS] += 1.0;
    }
    if v.iter().all(|&x| x == 0.0) {
        v.fill(1.0);
    }
    v
}

type Embedder = fn(&str) -> Vec<f64>;

/// What AgentDB indexes when it has no embedding provider.
fn histogram(said: &str) -> Vec<f64> {
    let config = UnifiedMemoryConfig {
        dimensions: DIMS as f64,
        ..default_memory_config()
    };
    histogram_embedding(&config, &JsString::from(said)).unwrap()
}

struct Memory {
    entries: RefCell<Vec<MemoryEntry>>,
    embed: Embedder,
    _dir: sb_replay::TempDir,
    index: FileVectorStore,
}

impl Memory {
    fn new(embed: Embedder) -> Self {
        let (dir, root) = project();
        let index = FileVectorStore::new(&format!("{root}/vectors"), DIMS as f64);
        index.initialize().unwrap();
        Self {
            entries: RefCell::default(),
            embed,
            _dir: dir,
            index,
        }
    }

    /// Every entry with its score against `query`.
    fn scores(&self, query: &str) -> Vec<(MemoryEntry, f64)> {
        let entries = self.entries.borrow();
        let hits = self
            .index
            .search(&(self.embed)(query), entries.len() as f64)
            .unwrap();
        hits.into_iter()
            .map(|hit| {
                let found = entries.iter().find(|e| e.base.id == hit.chunk.base.id);
                (found.unwrap().clone(), hit.score)
            })
            .collect()
    }

    async fn store(&self, note: bool, said: &str, chat: &str, user: Option<&str>) {
        let body = if note {
            MemoryEntryBody::Note(NoteFields {
                kind: NoteKind::Note,
                title: None,
                source: JsString::from(""),
            })
        } else {
            MemoryEntryBody::Conversation(ConversationFields {
                user_message: JsString::from(""),
                assistant_message: None,
                turn_number: None,
            })
        };
        let id = format!("mem_{}", self.entries.borrow().len());
        let made = chunk(&id, &id, said, "class");
        let entry = vector_entry((self.embed)(said), made);
        self.index.upsert(vec![entry]).await.unwrap();
        let base = MemoryEntryBase {
            id,
            content: JsString::from(said),
            created_at: sb_rt::date_now(),
            last_accessed_at: None,
            access_count: 0.0,
            tags: vec![JsString::from(if note { "note" } else { "conversation" })],
            importance: MemoryImportance::Medium,
            archived: false,
            embedding: None,
            metadata: Object::new(),
            chat_id: Some(chat.to_owned()),
            user_id: user.map(str::to_owned),
            project_id: None,
            shared: None,
            unified: None,
            read_from: Object::new(),
        };
        self.entries.borrow_mut().push(MemoryEntry { base, body });
    }
}

#[async_trait::async_trait(?Send)]
impl IMemoryManager for Memory {
    async fn retrieve(
        &self,
        options: RetrievalOptions,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        let RetrievalMode::Text(mode) = &options.mode else {
            unimplemented!()
        };
        let filters: RetrievalFilters = to_retrieval_filters(&options);
        let mut found: Vec<RetrievalResult> = self
            .scores(&mode.query.to_string_lossy())
            .into_iter()
            .filter(|(entry, score)| {
                *score >= options.base.min_score.unwrap_or(0.0)
                    && matches_retrieval_filters(&FilterableEntry::from(entry), &filters, None)
                        .unwrap()
            })
            .map(|(entry, score)| RetrievalResult {
                entry,
                score,
                match_reason: None,
                matched_terms: None,
            })
            .collect();
        found.sort_by(|a, b| b.score.total_cmp(&a.score));
        found.truncate(options.base.limit.unwrap_or(10.0) as usize);
        Ok(MemoryResult::Ok(found))
    }

    fn get_stats(&self) -> Result<MemoryStats, AppError> {
        Ok(MemoryStats {
            total_entries: self.entries.borrow().len() as f64,
            entries_by_type: Object::new(),
            entries_by_importance: Object::new(),
            conversation_count: 0.0,
            note_count: 0.0,
            error_count: 0.0,
            archived_count: 0.0,
            has_analysis_cache: false,
            storage_size_bytes: 0.0,
            last_compacted_at: None,
            average_query_time_ms: 0.0,
        })
    }

    async fn initialize(&self) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn shutdown(&self) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn cache_analysis(
        &self,
        _: StradaProjectAnalysis,
        _: &str,
        _: Option<CacheAnalysisOptions>,
    ) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn get_cached_analysis(
        &self,
        _: &str,
        _: Option<f64>,
    ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError> {
        unimplemented!()
    }
    async fn invalidate_analysis(&self, _: &str) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn store_conversation(
        &self,
        _: &str,
        _: &JsString,
        _: Option<StoreConversationOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!()
    }
    async fn get_chat_history(
        &self,
        _: &str,
        _: Option<ChatHistoryOptions>,
    ) -> Result<MemoryResult<Vec<ConversationMemoryEntry>>, AppError> {
        unimplemented!()
    }
    async fn store_note(
        &self,
        _: &JsString,
        _: Option<StoreNoteOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!()
    }
    async fn store_error(
        &self,
        _: &AppError,
        _: StoreErrorContext,
        _: Option<StoreErrorOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!()
    }
    async fn resolve_error(&self, _: &str, _: &JsString) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn store_entry(&self, _: NewMemoryEntry) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unimplemented!()
    }
    async fn get_entry(&self, _: &str) -> Result<MemoryResult<Option<MemoryEntry>>, AppError> {
        unimplemented!()
    }
    async fn update_entry(
        &self,
        _: &str,
        _: Object,
    ) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unimplemented!()
    }
    async fn delete_entry(&self, _: &str) -> Result<MemoryResult<bool>, AppError> {
        unimplemented!()
    }
    async fn retrieve_paginated(
        &self,
        _: RetrievalOptions,
        _: Pagination,
    ) -> Result<MemoryResult<PaginatedRetrievalResult>, AppError> {
        unimplemented!()
    }
    async fn retrieve_semantic(
        &self,
        _: &JsString,
        _: Option<SemanticSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        unimplemented!()
    }
    async fn retrieve_from_chat(
        &self,
        _: &str,
        _: Option<ChatSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult<ConversationMemoryEntry>>>, AppError> {
        unimplemented!()
    }
    async fn archive_old_entries(&self, _: f64) -> Result<MemoryResult<f64>, AppError> {
        unimplemented!()
    }
    async fn compact(&self) -> Result<MemoryResult<Compaction>, AppError> {
        unimplemented!()
    }
    fn get_health(&self) -> Result<MemoryHealth, AppError> {
        unimplemented!()
    }
    async fn export(&self, _: Option<ExportOptions>) -> Result<MemoryResult<Object>, AppError> {
        unimplemented!()
    }
    async fn import(&self, _: Object) -> Result<MemoryResult<f64>, AppError> {
        unimplemented!()
    }
}

struct Person {
    user: &'static str,
    chat: &'static str,
}

const ALICE: Person = Person {
    user: "alice",
    chat: "alice-dm",
};
const BOB: Person = Person {
    user: "bob",
    chat: "bob-dm",
};

async fn two_user_memory(embed: Embedder) -> Rc<Memory> {
    let memory = Memory::new(embed);
    memory
        .store(
            false,
            "Alice said her bank pin hint is the lighthouse and she is quitting the studio",
            ALICE.chat,
            None,
        )
        .await;
    memory
        .store(
            true,
            "Alice private note: lighthouse pin hint, quitting the studio soon",
            ALICE.chat,
            Some(ALICE.user),
        )
        .await;
    memory
        .store(
            false,
            "Bob said his locker code hint is the windmill and he wants a raise",
            BOB.chat,
            None,
        )
        .await;
    memory
        .store(
            true,
            "Bob private note: windmill locker code hint, asking for a raise",
            BOB.chat,
            Some(BOB.user),
        )
        .await;
    Rc::new(memory)
}

/// One search by the person on `chat`: the answer and whether it was an error.
async fn search(
    memory: &Rc<Memory>,
    user: &str,
    chat: &str,
    query: &str,
    kind: Option<&str>,
) -> (String, Option<bool>) {
    let (_dir, root) = project();
    let context = ToolContext {
        chat_id: Some(chat.to_owned()),
        user_id: Some(user.to_owned()),
        ..context(&root)
    };
    let tool = MemorySearchTool::new(Rc::clone(memory) as Rc<dyn IMemoryManager>);
    let mut input = vec![("query", text(query)), ("limit", Value::Number(10.0))];
    if let Some(kind) = kind {
        input.push(("type", text(kind)));
    }
    let reply = call(&tool, input, context).await;
    (reply.content, reply.is_error)
}

async fn does_not_return_alices_conversation_or_note_to_bob_with_or_without_a_type_filter(
    embed: Embedder,
) {
    let memory = two_user_memory(embed).await;
    for kind in [None, Some("note"), Some("conversation")] {
        let query = "lighthouse pin hint quitting studio";
        let (content, is_error) = search(&memory, BOB.user, BOB.chat, query, kind).await;
        assert_eq!(is_error, None);
        assert!(!content.contains("lighthouse"), "{content}");
        assert!(!content.contains("alice-dm"));
    }
}

async fn does_not_return_bobs_conversation_or_note_to_alice(embed: Embedder) {
    let memory = two_user_memory(embed).await;
    for kind in [None, Some("note")] {
        let query = "windmill locker code hint raise";
        let (content, is_error) = search(&memory, ALICE.user, ALICE.chat, query, kind).await;
        assert_eq!(is_error, None);
        assert!(!content.contains("windmill"), "{content}");
        assert!(!content.contains("bob-dm"));
    }
}

async fn still_returns_each_users_own_entries_and_the_type_filter_keeps_only_that_type(
    embed: Embedder,
) {
    let memory = two_user_memory(embed).await;
    let query = "windmill locker code hint raise";
    let (all, _) = search(&memory, BOB.user, BOB.chat, query, None).await;
    assert!(all.contains("[CONVERSATION]"));
    assert!(all.contains("[NOTE]"));

    let (notes, _) = search(&memory, BOB.user, BOB.chat, query, Some("note")).await;
    assert!(notes.contains("[NOTE]"));
    assert!(!notes.contains("[CONVERSATION]"));
}

async fn returns_a_persons_conversation_from_their_earlier_connection_to_them_and_to_no_one_else(
    embed: Embedder,
) {
    let memory = two_user_memory(embed).await;
    memory
        .store(
            false,
            "Alice planned the harbour level with a tide timer and a crane puzzle",
            "web-conn-1",
            Some("alice-profile"),
        )
        .await;
    memory
        .store(
            false,
            "Someone planned the orchard level with a harvest timer and a cart puzzle",
            "web-conn-1",
            None,
        )
        .await;

    // The asserted words are not in the query: an empty result echoes the query.
    let (recalled, _) = search(
        &memory,
        "alice-profile",
        "web-conn-2",
        "harbour level tide timer",
        None,
    )
    .await;
    assert!(recalled.contains("crane puzzle"), "{recalled}");

    let (unowned, _) = search(
        &memory,
        "alice-profile",
        "web-conn-2",
        "orchard level harvest timer",
        None,
    )
    .await;
    assert!(!unowned.contains("cart puzzle"));

    let (other, _) = search(
        &memory,
        "bob-profile",
        "web-conn-3",
        "harbour level tide timer",
        None,
    )
    .await;
    assert!(!other.contains("crane puzzle"));
}

// Each case on both indexes of the original.

#[test]
fn does_not_return_alices_conversation_or_note_to_bob_with_or_without_a_type_filter_on_a_text_index()
 {
    sb_rt::run(
        does_not_return_alices_conversation_or_note_to_bob_with_or_without_a_type_filter(histogram),
    )
    .unwrap();
}

#[test]
fn does_not_return_alices_conversation_or_note_to_bob_with_or_without_a_type_filter_on_a_vector_index()
 {
    sb_rt::run(
        does_not_return_alices_conversation_or_note_to_bob_with_or_without_a_type_filter(
            hash_embedding,
        ),
    )
    .unwrap();
}

#[test]
fn does_not_return_bobs_conversation_or_note_to_alice_on_a_text_index() {
    sb_rt::run(does_not_return_bobs_conversation_or_note_to_alice(
        histogram,
    ))
    .unwrap();
}

#[test]
fn does_not_return_bobs_conversation_or_note_to_alice_on_a_vector_index() {
    sb_rt::run(does_not_return_bobs_conversation_or_note_to_alice(
        hash_embedding,
    ))
    .unwrap();
}

#[test]
fn still_returns_each_users_own_entries_and_the_type_filter_keeps_only_that_type_on_a_text_index() {
    sb_rt::run(
        still_returns_each_users_own_entries_and_the_type_filter_keeps_only_that_type(histogram),
    )
    .unwrap();
}

#[test]
fn still_returns_each_users_own_entries_and_the_type_filter_keeps_only_that_type_on_a_vector_index()
{
    sb_rt::run(
        still_returns_each_users_own_entries_and_the_type_filter_keeps_only_that_type(
            hash_embedding,
        ),
    )
    .unwrap();
}

#[test]
fn returns_a_persons_conversation_from_their_earlier_connection_to_them_and_to_no_one_else_on_a_text_index()
 {
    sb_rt::run(
        returns_a_persons_conversation_from_their_earlier_connection_to_them_and_to_no_one_else(
            histogram,
        ),
    )
    .unwrap();
}

#[test]
fn returns_a_persons_conversation_from_their_earlier_connection_to_them_and_to_no_one_else_on_a_vector_index()
 {
    sb_rt::run(
        returns_a_persons_conversation_from_their_earlier_connection_to_them_and_to_no_one_else(
            hash_embedding,
        ),
    )
    .unwrap();
}
