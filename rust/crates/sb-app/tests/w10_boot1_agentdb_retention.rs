//! `src/memory/unified/agentdb-retention.test.ts`: the real AgentDB memory and adapter (and the
//! real `initialize_memory`) on a temporary directory, read back after a restart.

#![allow(clippy::unwrap_used)]

mod w10_boot1b_support;

use std::rc::Rc;

use sb_app::core::bootstrap_memory::{default_memory_deps, initialize_memory};
use sb_config::config::config_types::types::memory::MemoryBackend;
use sb_contracts::memory::manager::{IMemoryManager, MemoryResult};
use sb_contracts::memory::memory_interface::{MemoryEntryBody, MemoryImportance, NewMemoryEntry};
use sb_contracts::memory::unified::unified_memory_interface::{
    MaxEntriesPerTier, MemoryTier, NewUnifiedEntry, QuantizationType, UnifiedState,
    default_memory_config,
};
use sb_js::JsString;
use sb_js::json::Object;
use sb_memory::memory::unified::agentdb_adapter::AgentDbAdapter;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_memory::memory::unified::agentdb_time::{reset_now_fn, set_now_fn};
use sb_sqlite::Db;
use w10_boot1b_support::{TempDir, config, logger, run, until};

const CHAT: &str = "chat-1";

fn memory_at(db: &Db, path: &str, working: f64, persistent: f64) -> AgentDbMemory {
    // The bootstrap config shape, with small caps.
    let mut c = default_memory_config();
    c.db_path = path.to_owned();
    c.dimensions = 8.0;
    c.max_entries_per_tier = MaxEntriesPerTier {
        working,
        ephemeral: 1000.0,
        persistent,
    };
    c.hnsw_params.ef_construction = 50.0;
    c.hnsw_params.m = 8.0;
    c.hnsw_params.ef_search = 32.0;
    c.quantization_type = QuantizationType::None;
    c.cache_size = 10.0;
    c.enable_auto_tiering = false;
    c.ephemeral_ttl_ms = 86_400_000.0;
    AgentDbMemory::new(c, db.clone())
}

/// `(content, tier)` of every conversation entry.
fn conversations(memory: &AgentDbMemory) -> Vec<(String, MemoryTier)> {
    let entries = memory.get_consolidation_internals().entries;
    let values = entries.borrow().values();
    let mut found = Vec::new();
    for entry in values {
        let entry = entry.borrow();
        if entry.base.tags.iter().any(|t| t == "conversation") {
            found.push((
                entry.base.content.to_string_lossy(),
                entry.state.tier.clone(),
            ));
        }
    }
    found
}

fn in_tier(all: &[(String, MemoryTier)], tier: MemoryTier) -> Vec<String> {
    let mut found: Vec<String> = all
        .iter()
        .filter(|(_, at)| *at == tier)
        .map(|(content, _)| content.clone())
        .collect();
    found.sort();
    found
}

async fn store_turns(adapter: &AgentDbAdapter, count: usize) {
    for i in 0..count {
        let summary = JsString::from(format!("turn {i} summary").as_str());
        let stored = adapter
            .store_conversation(CHAT, &summary, None)
            .await
            .unwrap();
        assert!(matches!(stored, MemoryResult::Ok(_)));
    }
}

#[test]
fn working_tier_overflow_memory_rag_3_keeps_every_conversation_past_the_working_cap_the_overflow_moves_to_persistent_across_a_restart()
 {
    run(async {
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let memory = memory_at(&db, &dir.path(), 10.0, 10_000.0);
        memory.initialize().await.unwrap();
        let adapter = AgentDbAdapter::new(memory.clone());
        store_turns(&adapter, 15).await;

        let stored = conversations(&memory);
        let mut all: Vec<String> = stored.iter().map(|(c, _)| c.clone()).collect();
        all.sort();
        let mut wanted: Vec<String> = (0..15).map(|i| format!("turn {i} summary")).collect();
        wanted.sort();
        assert_eq!(all, wanted);
        assert_eq!(in_tier(&stored, MemoryTier::Working).len(), 10);
        // The oldest go first: all rows tie on importance and access.
        assert_eq!(
            in_tier(&stored, MemoryTier::Persistent),
            (0..5)
                .map(|i| format!("turn {i} summary"))
                .collect::<Vec<_>>()
        );

        memory.shutdown().await.unwrap();
        let reopened = memory_at(&db, &dir.path(), 10.0, 10_000.0);
        reopened.initialize().await.unwrap();
        assert_eq!(conversations(&reopened).len(), 15);
        reopened.shutdown().await.unwrap();
    });
}

/// What `storeNote` builds for a Persistent note: the score is `calculateImportanceScore`'s
/// (0.8 for the tier, a thousandth per character, 0.1 for a keyword).
fn note(content: &str) -> NewUnifiedEntry {
    NewUnifiedEntry {
        entry: NewMemoryEntry {
            content: JsString::from(content),
            last_accessed_at: None,
            tags: vec!["note".into()],
            importance: MemoryImportance::Medium,
            archived: false,
            embedding: None,
            metadata: Object::new(),
            chat_id: None,
            user_id: None,
            project_id: None,
            shared: None,
            body: MemoryEntryBody::Other(Some("note".to_owned())),
            read_from: Object::new(),
        },
        state: UnifiedState {
            embedding_provenance: None,
            domain: None,
            tier: MemoryTier::Persistent,
            expires_at: None,
            importance_score: (0.8 + content.encode_utf16().count() as f64 / 1000.0 + 0.1).min(1.0),
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: None,
            version: None,
        },
        created_at: None,
    }
}

#[test]
fn working_tier_overflow_memory_rag_3_deletes_only_past_the_persistent_cap_lowest_scoring_first() {
    run(async {
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let memory = memory_at(&db, &dir.path(), 10.0, 10.0);
        memory.initialize().await.unwrap();
        let adapter = AgentDbAdapter::new(memory.clone());
        let noted = memory
            .store_entry(note("critical: the release key lives in the vault"))
            .await
            .unwrap();
        let note_id = noted.borrow().base.id.clone();

        store_turns(&adapter, 25).await;

        let entries = memory.get_consolidation_internals().entries;
        let count = |tier| {
            let values = entries.borrow().values();
            values
                .iter()
                .filter(|e| e.borrow().state.tier == tier)
                .count()
        };
        assert_eq!(count(MemoryTier::Working), 10);
        assert_eq!(count(MemoryTier::Persistent), 10);
        // A note outranks the conversation summaries that overflowed into its tier.
        assert!(entries.borrow().has(&note_id.to_string()));
        memory.shutdown().await.unwrap();
    });
}

#[test]
fn decay_with_auto_tiering_off_memory_rag_3_decays_a_stale_entry_although_the_auto_tiering_sweep_never_runs()
 {
    run(async {
        let dir = TempDir::new().unwrap();
        // The defaults that matter here: auto-tiering off, decay on.
        let mut c = config(&[]);
        c.memory.enabled = true;
        c.memory.db_path = dir.path();
        c.memory.backend = MemoryBackend::Agentdb;
        c.memory.unified.dimensions = 8.0;
        c.memory.unified.auto_tiering = false;
        c.memory.unified.auto_tiering_interval_ms = 20.0;
        c.memory.decay.enabled = true;
        c.memory.decay.lambdas.working = 0.1;
        c.memory.decay.lambdas.ephemeral = 0.05;
        c.memory.decay.lambdas.persistent = 0.01;
        c.memory.decay.exempt_domains = vec!["instinct".to_owned(), "analysis-cache".to_owned()];
        c.memory.decay.timeout_ms = 30_000.0;

        let db = Db::spawn().unwrap();
        let booted =
            initialize_memory(Rc::new(c), logger(), None, Rc::new(default_memory_deps(db)))
                .await
                .unwrap();
        let adapter = booted.agentdb.expect("the AgentDB adapter");
        let memory = adapter.get_agentdb_memory();

        let ten_days_ago = sb_rt::date_now() - 10.0 * 86_400_000.0;
        set_now_fn(move || ten_days_ago);
        let stored = adapter
            .store_conversation(CHAT, &JsString::from("an old conversation"), None)
            .await
            .unwrap();
        reset_now_fn();
        let MemoryResult::Ok(id) = stored else {
            panic!("not stored: {stored:?}");
        };
        let entry = memory
            .get_consolidation_internals()
            .entries
            .borrow()
            .get(&id)
            .unwrap();
        // The score of a medium conversation.
        let before = 0.5;
        assert!(entry.borrow().state.importance_score <= before);

        until("the decay", || {
            entry.borrow().state.importance_score < before
        })
        .await;

        // exp(-0.1 * 10 days) of the stored score, not compounded per pass.
        let after = entry.borrow().state.importance_score;
        assert!((after - before * (-1.0_f64).exp()).abs() < 0.005, "{after}");
        // Decay is not tiering: a 10-day-stale Working entry stays in Working.
        assert_eq!(entry.borrow().state.tier, MemoryTier::Working);
        assert!(memory.get_decay_stats().enabled);
        memory.shutdown().await.unwrap();
    });
}
