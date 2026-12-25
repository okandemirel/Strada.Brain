//! `memory/unified/unified-memory.test.ts`. Where the original stores with `storeNote` or
//! `storeConversation`, `store_entry` is given what those built.

#![allow(clippy::unwrap_used)]

mod agentdb_memory_common;

use agentdb_memory_common::*;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::memory_interface::{
    MemoryEntryType, RetrievalMode, RetrievalOptions, TextMode,
};
use sb_contracts::memory::unified::unified_memory_interface::UnifiedMemoryQuery;

fn with_memory<F: Future<Output = ()> + 'static>(body: impl FnOnce(Mem) -> F + 'static) {
    run(async {
        let dir = TempDir::new();
        let mem = Mem::open(standard(&dir.path())).await;
        let kept = mem.clone();
        body(mem).await;
        kept.close().await;
    });
}

#[test]
fn stores_and_retrieves_a_conversation() {
    with_memory(|mem| async move {
        mem.conversation(
            "chat-1",
            "Test conversation summary",
            &["test"],
            EPHEMERAL,
            0.525,
        )
        .await;
        // `getChatHistory` read the conversations of the chat.
        let history: Vec<_> = mem
            .all()
            .into_iter()
            .filter(|e| {
                let e = e.borrow();
                e.base.chat_id.as_deref() == Some("chat-1")
                    && e.body
                        .entry_type()
                        .is_some_and(|t| t.as_str() == "conversation")
            })
            .collect();
        assert_eq!(history.len(), 1);
        let first = history[0].borrow();
        assert_eq!(
            first.base.content.to_string_lossy(),
            "Test conversation summary"
        );
        assert_eq!(first.state.tier.as_str(), "ephemeral");
    });
}

#[test]
fn stores_and_retrieves_a_note() {
    with_memory(|mem| async move {
        mem.note("Important note content", &["important"], PERSISTENT, 0.922)
            .await;
        // The original passes `{ type: "note" }`, which narrows as this list of one does.
        let mut options = RetrievalOptions {
            base: Default::default(),
            mode: RetrievalMode::Text(TextMode {
                query: "note".into(),
                use_tf_idf: None,
            }),
        };
        options.base.types = Some(vec![MemoryEntryType::from("note")]);
        let results = mem.retrieve(&"note".into(), &options).await.unwrap();
        assert!(!results.is_empty());
        assert_eq!(contents(&results)[0], "Important note content");
    });
}

#[test]
fn supports_all_memory_tiers() {
    with_memory(|mem| async move {
        mem.conversation("chat-1", "Working memory", &[], WORKING, 0.314)
            .await;
        mem.conversation("chat-1", "Ephemeral memory", &[], EPHEMERAL, 0.516)
            .await;
        mem.note("Persistent memory", &[], PERSISTENT, 0.817).await;

        assert_eq!(mem.get_by_tier(WORKING, None).await.len(), 1);
        assert_eq!(mem.get_by_tier(EPHEMERAL, None).await.len(), 1);
        assert_eq!(mem.get_by_tier(PERSISTENT, None).await.len(), 1);
    });
}

#[test]
fn performs_semantic_search() {
    with_memory(|mem| async move {
        for (content, tag, score) in [
            (
                "The quick brown fox jumps over the lazy dog",
                "animals",
                0.843,
            ),
            (
                "Machine learning is a subset of artificial intelligence",
                "ai",
                0.855,
            ),
            ("The weather is sunny today", "weather", 0.826),
        ] {
            mem.note(content, &[tag], PERSISTENT, score).await;
        }
        let results = mem.semantic("artificial intelligence", limit(2.0)).await;
        assert!(!results.is_empty());
        assert!(results[0].score > 0.0);
    });
}

#[test]
fn filters_by_tier_in_semantic_search() {
    with_memory(|mem| async move {
        mem.note("Working note", &[], WORKING, 0.312).await;
        mem.note("Persistent note", &[], PERSISTENT, 0.815).await;

        let query = UnifiedMemoryQuery {
            tier: Some(WORKING),
            ..UnifiedMemoryQuery::default()
        };
        let results = mem.semantic("note", query).await;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].entry.borrow().state.tier, WORKING);
    });
}

#[test]
fn promotes_entries_between_tiers() {
    with_memory(|mem| async move {
        let entry = mem.note("Test note", &[], EPHEMERAL, 0.509).await;
        assert_eq!(entry.borrow().state.tier, EPHEMERAL);
        let id = id_of(&entry);
        mem.promote_entry(&id, PERSISTENT).await.unwrap();
        let persistent = mem.get_by_tier(PERSISTENT, None).await;
        assert!(persistent.iter().any(|e| id_of(e) == id));
    });
}

#[test]
fn demotes_entries_between_tiers() {
    with_memory(|mem| async move {
        let id = id_of(&mem.note("Test note", &[], PERSISTENT, 0.809).await);
        mem.demote_entry(&id, EPHEMERAL).await.unwrap();
        let ephemeral = mem.get_by_tier(EPHEMERAL, None).await;
        assert!(ephemeral.iter().any(|e| id_of(e) == id));
    });
}

#[test]
fn enforces_tier_limits() {
    with_memory(|mem| async move {
        for i in 0..15 {
            let score = if i < 10 { 0.306 } else { 0.307 };
            mem.note(&format!("Note {i}"), &[], WORKING, score).await;
        }
        assert!(mem.get_by_tier(WORKING, None).await.len() <= 10);
    });
}

#[test]
fn cleans_up_expired_ephemeral_entries() {
    with_memory(|mem| async move {
        mem.conversation("chat-1", "Will expire", &[], EPHEMERAL, 0.511)
            .await;
        sb_rt::sleep(1100.0).await;
        let cleaned = mem.cleanup_expired().await.unwrap();
        assert!(cleaned > 0.0);
        assert!(mem.get_by_tier(EPHEMERAL, None).await.is_empty());
    });
}

#[test]
fn gets_statistics() {
    with_memory(|mem| async move {
        // Every member the original asks to be defined is a member of the type.
        let stats = mem.get_stats().unwrap();
        assert_eq!(stats.base.total_entries, 0.0);
        assert_eq!(stats.entries_by_tier.len(), 3);
        assert_eq!(stats.hnsw_stats.dimensions, 128.0);
        assert_eq!(stats.quantization_stats.r#type.as_str(), "none");
        assert_eq!(stats.performance.total_searches, 0.0);
    });
}

#[test]
fn checks_index_health() {
    with_memory(|mem| async move {
        let health = mem.get_index_health().unwrap();
        assert!(health.is_healthy);
        assert!(health.issues.is_empty());
    });
}

fn analysis(analyzed_at: f64) -> StradaProjectAnalysis {
    StradaProjectAnalysis {
        modules: Vec::new(),
        systems: Vec::new(),
        components: Vec::new(),
        services: Vec::new(),
        mediators: Vec::new(),
        controllers: Vec::new(),
        events: Vec::new(),
        dependencies: Vec::new(),
        asmdefs: Vec::new(),
        prefabs: Vec::new(),
        scenes: Vec::new(),
        cs_file_count: 10.0,
        analyzed_file_count: 10.0,
        skipped_files: Vec::new(),
        analyzed_at,
    }
}

#[test]
fn caches_and_retrieves_project_analysis() {
    with_memory(|mem| async move {
        let analyzed_at = sb_rt::date_now();
        mem.cache_analysis(analysis(analyzed_at), "/test/project")
            .await
            .unwrap();
        let cached = mem.get_cached_analysis("/test/project", None).await;
        assert_eq!(cached.unwrap().analyzed_at, analyzed_at);
    });
}

#[test]
fn returns_nothing_for_an_expired_cache() {
    with_memory(|mem| async move {
        let old = sb_rt::date_now() - 48.0 * 60.0 * 60.0 * 1000.0;
        mem.cache_analysis(analysis(old), "/test/project")
            .await
            .unwrap();
        let cached = mem
            .get_cached_analysis("/test/project", Some(24.0 * 60.0 * 60.0 * 1000.0))
            .await;
        assert!(cached.is_none());
    });
}
