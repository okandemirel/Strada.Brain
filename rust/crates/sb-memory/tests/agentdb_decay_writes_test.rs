//! `memory/unified/agentdb-decay-writes.test.ts`: what a decay pass writes to memory.db. The
//! real memory on a temp dir; the bytes SQLite appends to the WAL during one pass are counted,
//! with automatic checkpoints off.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::memory::memory_interface::{
    DecayLambdas, MemoryDecayConfig, MemoryEntryBody, MemoryImportance, NewMemoryEntry, NoteFields,
    NoteKind,
};
use sb_contracts::memory::unified::unified_memory_interface::{
    MaxEntriesPerTier, MemoryTier, NewUnifiedEntry, QuantizationType, UnifiedState,
    default_memory_config,
};
use sb_js::json::Object;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_memory::memory::unified::agentdb_retrieval::AgentDbRetrievalContext;
use sb_memory::memory::unified::agentdb_sqlite::EntryRef;
use sb_memory::memory::unified::agentdb_tiering::decay_sweep;
use sb_memory::memory::unified::agentdb_time::set_now_fn;
use sb_sqlite::Db;

const DAY: f64 = 86_400_000.0;
const DIMS: usize = 1536;
const ROWS: usize = 200;

fn run<T: 'static>(future: impl Future<Output = T> + 'static) -> T {
    let out = Rc::new(RefCell::new(None));
    let kept = out.clone();
    sb_rt::run(async move {
        let value = future.await;
        *kept.borrow_mut() = Some(value);
    })
    .unwrap();
    out.borrow_mut().take().unwrap()
}

struct Memory {
    memory: AgentDbMemory,
    db: Db,
    dir: String,
}

async fn memory_at(dir: &str) -> Memory {
    let mut config = default_memory_config();
    config.db_path = dir.to_owned();
    config.dimensions = DIMS as f64;
    config.max_entries_per_tier = MaxEntriesPerTier {
        working: 1000.0,
        ephemeral: 1000.0,
        persistent: 10_000.0,
    };
    config.hnsw_params.ef_construction = 50.0;
    config.hnsw_params.m = 8.0;
    config.hnsw_params.ef_search = 32.0;
    config.quantization_type = QuantizationType::None;
    config.cache_size = 10.0;
    config.enable_auto_tiering = false;
    config.ephemeral_ttl_ms = 86_400_000.0;
    let db = Db::spawn().unwrap();
    let memory = AgentDbMemory::new(config, db.clone());
    memory.initialize().await.unwrap();
    // The production defaults (config-schema.ts).
    memory.set_decay_config(MemoryDecayConfig {
        enabled: true,
        lambdas: DecayLambdas {
            working: 0.1,
            ephemeral: 0.05,
            persistent: 0.01,
        },
        exempt_domains: Vec::new(),
        timeout_ms: 30_000.0,
    });
    Memory {
        memory,
        db,
        dir: dir.to_owned(),
    }
}

impl Memory {
    /// A persistent note, stored as `storeNote` stores one.
    async fn store_note(&self, content: String) -> EntryRef {
        self.memory
            .store_entry(NewUnifiedEntry {
                entry: NewMemoryEntry {
                    content: content.into(),
                    last_accessed_at: None,
                    tags: vec!["note".into()],
                    importance: MemoryImportance::from("medium"),
                    archived: false,
                    embedding: None,
                    metadata: Object::new(),
                    chat_id: None,
                    user_id: None,
                    project_id: None,
                    shared: None,
                    body: MemoryEntryBody::Note(NoteFields {
                        kind: NoteKind::from("note"),
                        title: None,
                        source: "test".into(),
                    }),
                    read_from: Object::new(),
                },
                state: UnifiedState {
                    embedding_provenance: None,
                    domain: None,
                    tier: MemoryTier::Persistent,
                    expires_at: None,
                    importance_score: 0.8,
                    decayed_at: None,
                    persistent_origin: None,
                    hnsw_index: None,
                    version: None,
                },
                created_at: None,
            })
            .await
            .unwrap()
    }

    fn entries(&self) -> Vec<EntryRef> {
        self.memory
            .get_consolidation_internals()
            .entries
            .borrow()
            .values()
    }

    fn entry(&self, id: &str) -> EntryRef {
        let entries = self.memory.get_consolidation_internals().entries;
        entries.borrow().get(id).unwrap()
    }

    fn sql(&self, sql: String) {
        let handle = self.memory.get_consolidation_internals().sqlite_db.unwrap();
        self.db
            .with(&handle, move |c| sb_sqlite::exec(c, &sql))
            .unwrap();
    }

    /// Bytes SQLite appends to memory.db-wal while `pass` runs.
    fn wal_bytes(&self, pass: impl FnOnce()) -> u64 {
        self.sql("PRAGMA wal_autocheckpoint = 0".to_owned());
        self.sql("PRAGMA wal_checkpoint(TRUNCATE)".to_owned());
        pass();
        std::fs::metadata(format!("{}/memory.db-wal", self.dir))
            .unwrap()
            .len()
    }

    /// The store as a crash right now would leave it, reopened.
    async fn reopen_snapshot(&self) -> Memory {
        let copy = format!("{}/after-crash", self.dir);
        std::fs::create_dir(&copy).unwrap();
        let target = format!("{copy}/memory.db").replace('\'', "''");
        self.sql(format!("VACUUM INTO '{target}'"));
        memory_at(&copy).await
    }

    fn sweep(&self) {
        decay_sweep(&self.memory);
    }
}

fn score(e: &EntryRef) -> f64 {
    e.borrow().state.importance_score
}

/// `toBeCloseTo(expected, 6)`.
fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 5e-7, "{actual} vs {expected}");
}

/// `_setNowFn(() => at)`.
fn clock(at: f64) {
    set_now_fn(move || at);
}

async fn stored_notes(dir: &str, t0: f64) -> Memory {
    clock(t0);
    let m = memory_at(dir).await;
    for i in 0..ROWS {
        m.store_note(format!("persistent note {i} about the build pipeline"))
            .await;
    }
    assert_eq!(m.entries().len(), ROWS);
    assert_eq!(
        m.entries()[0]
            .borrow()
            .base
            .embedding
            .as_ref()
            .unwrap()
            .len(),
        DIMS
    );
    m
}

/// A test with a directory of its own.
fn in_dir<F: Future<Output = ()> + 'static>(test: impl FnOnce(String) -> F + 'static) {
    let dir = sb_replay::TempDir::new().unwrap();
    let path = dir.join("store").to_string();
    run(async move { test(path).await });
}

#[test]
fn a_pass_that_moves_every_score_writes_the_scores_not_the_rows() {
    in_dir(|dir| async move {
        let t0 = sb_rt::date_now();
        let m = stored_notes(&dir, t0).await;
        let before: Vec<f64> = m.entries().iter().map(score).collect();

        // 30 days unaccessed: every Persistent score drops by about a quarter.
        clock(t0 + 30.0 * DAY);
        let written = m.wal_bytes(|| m.sweep());
        for (e, before) in m.entries().iter().zip(before) {
            close(score(e), before * (-0.3_f64).exp());
        }
        // Each row carries a 6144-byte embedding; rewriting a row rewrites its pages.
        let per_row = written as f64 / ROWS as f64;
        assert!(
            per_row < 600.0,
            "decay pass wrote {written} B for {ROWS} rows"
        );
        m.memory.shutdown().await.unwrap();
    });
}

#[test]
fn a_5_minute_pass_writes_nothing_while_no_score_has_moved_by_the_epsilon() {
    in_dir(|dir| async move {
        let t0 = sb_rt::date_now();
        let m = stored_notes(&dir, t0).await;
        clock(t0 + 30.0 * DAY);
        m.sweep();

        // The next pass moves each score by about 2e-6.
        let later = t0 + 30.0 * DAY + 5.0 * 60_000.0;
        clock(later);
        let scores: Vec<f64> = m.entries().iter().map(score).collect();
        let written = m.wal_bytes(|| m.sweep());
        assert_eq!(
            written, 0,
            "5-minute pass wrote {written} B for {ROWS} rows"
        );
        for (e, before) in m.entries().iter().zip(scores) {
            assert!(score(e) < before);
            assert_eq!(e.borrow().state.decayed_at, Some(later));
        }
        m.memory.shutdown().await.unwrap();
    });
}

#[test]
fn a_crash_after_a_pass_reloads_the_decayed_score() {
    in_dir(|dir| async move {
        let t0 = sb_rt::date_now();
        clock(t0);
        let m = memory_at(&dir).await;
        let entry = m
            .store_note("a persistent note about release signing".to_owned())
            .await;
        let id = entry.borrow().base.id.clone();
        let stored = score(&entry);

        clock(t0 + 30.0 * DAY);
        m.sweep();
        close(score(&entry), stored * (-0.3_f64).exp());

        let reopened = m.reopen_snapshot().await;
        let loaded = reopened.entry(&id);
        close(score(&loaded), score(&entry));
        assert_eq!(loaded.borrow().state.decayed_at, Some(t0 + 30.0 * DAY));

        // Reloaded, the next pass decays only the time since, not the 30 days again.
        clock(t0 + 31.0 * DAY);
        reopened.sweep();
        close(score(&loaded), stored * (-0.31_f64).exp());
        reopened.memory.shutdown().await.unwrap();
        m.memory.shutdown().await.unwrap();
    });
}

/// The original writes the row through `updateImportance`, which only sets the score and
/// persists the entry; the store's own persist is called here.
#[test]
fn a_whole_row_write_after_a_pass_outranks_the_score_the_pass_persisted() {
    in_dir(|dir| async move {
        let t0 = sb_rt::date_now();
        clock(t0);
        let m = memory_at(&dir).await;
        let entry = m
            .store_note("a persistent note about the CI cache".to_owned())
            .await;
        let id = entry.borrow().base.id.clone();

        clock(t0 + 30.0 * DAY);
        m.sweep();
        entry.borrow_mut().state.importance_score = 0.9;
        AgentDbRetrievalContext::persist_entry(&m.memory, &entry).unwrap();

        let reopened = m.reopen_snapshot().await;
        assert_eq!(score(&reopened.entry(&id)), 0.9);
        reopened.memory.shutdown().await.unwrap();
        m.memory.shutdown().await.unwrap();
    });
}
