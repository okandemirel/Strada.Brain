//! `memory/unified/auto-tiering.test.ts`, on a real database and index where the original fakes
//! them. Where the original spies on `promoteEntry` and `demoteEntry`, the line each call logs
//! for its entry is read; ids are unique across the tests.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::memory::memory_interface::{
    DecayLambdas, MemoryDecayConfig, MemoryEntryBase, MemoryEntryBody, MemoryImportance,
};
use sb_contracts::memory::unified::unified_memory_interface::{
    MemoryTier, UnifiedMemoryEntry, UnifiedState, default_memory_config,
};
use sb_js::json::{Object, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_memory::memory::unified::agentdb_memory::{AgentDbMemory, take_enforced_tiers};
use sb_memory::memory::unified::agentdb_sqlite::{EntryRef, entry_ref};
use sb_memory::memory::unified::agentdb_time::set_now_fn;
use sb_sqlite::Db;

const MS_PER_DAY: f64 = 86_400_000.0;
const BASE_TIME: f64 = 1_700_000_000_000.0;
const WORKING: MemoryTier = MemoryTier::Working;
const EPHEMERAL: MemoryTier = MemoryTier::Ephemeral;
const PERSISTENT: MemoryTier = MemoryTier::Persistent;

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

/// One logger for the binary, whose ring holds the lines.
fn logs() {
    static DIR: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = sb_replay::TempDir::new().unwrap();
        create_logger("debug", &dir.join("auto-tiering.log")).unwrap();
        dir
    });
}

/// The `newTier` of each call that logged `message` for the entry.
fn calls(message: &str, id: &str) -> Vec<String> {
    let text = |meta: &Object, key: &str| {
        meta.get(key)
            .and_then(Value::as_str)
            .map(|s| s.to_string_lossy())
    };
    get_log_ring_buffer()
        .iter()
        .filter(|l| l.message.to_string_lossy() == message)
        .filter_map(|l| l.meta.as_ref())
        .filter(|m| text(m, "id").as_deref() == Some(id))
        .filter_map(|m| text(m, "newTier"))
        .collect()
}

fn promoted(id: &str) -> Vec<String> {
    calls("[AgentDBMemory] Promoted entry", id)
}

fn demoted(id: &str) -> Vec<String> {
    calls("[AgentDBMemory] Demoted entry", id)
}

fn to(tier: &MemoryTier) -> Vec<String> {
    vec![tier.as_str().to_owned()]
}

fn score_of(e: &EntryRef) -> f64 {
    e.borrow().state.importance_score
}

struct Memory {
    memory: AgentDbMemory,
    db: Db,
    _dir: sb_replay::TempDir,
}

impl Memory {
    async fn open() -> Memory {
        logs();
        let dir = sb_replay::TempDir::new().unwrap();
        let mut config = default_memory_config();
        config.db_path = dir.join("store").to_string();
        config.dimensions = 128.0;
        let db = Db::spawn().unwrap();
        let memory = AgentDbMemory::new(config, db.clone());
        memory.initialize().await.unwrap();
        Memory {
            memory,
            db,
            _dir: dir,
        }
    }

    /// Puts the entry in the memory's own map.
    fn set(&self, e: UnifiedMemoryEntry) {
        let id = e.base.id.clone();
        let entries = self.memory.get_consolidation_internals().entries;
        entries.borrow_mut().set(&id, entry_ref(e));
    }

    fn score(&self, id: &str) -> f64 {
        let entries = self.memory.get_consolidation_internals().entries;
        let held = entries.borrow().get(id).unwrap();
        score_of(&held)
    }

    async fn sweep(&self) {
        self.memory.run_auto_tiering_sweep(5.0, 7.0).await.unwrap();
    }

    fn configure_decay(&self, enabled: bool, exempt: &[&str]) {
        self.memory.set_decay_config(MemoryDecayConfig {
            enabled,
            lambdas: DecayLambdas {
                working: 0.10,
                ephemeral: 0.05,
                persistent: 0.01,
            },
            exempt_domains: exempt.iter().map(|d| (*d).to_owned()).collect(),
            timeout_ms: 30_000.0,
        });
    }
}

/// `createTestEntry`.
fn entry(id: &str, tier: MemoryTier, access: f64, last_accessed: f64) -> UnifiedMemoryEntry {
    let now = sb_rt::date_now();
    UnifiedMemoryEntry {
        base: MemoryEntryBase {
            id: id.to_owned(),
            content: "test content".into(),
            created_at: now,
            last_accessed_at: Some(last_accessed),
            access_count: access,
            tags: Vec::new(),
            importance: MemoryImportance::from("medium"),
            archived: false,
            embedding: Some(vec![f64::from(0.1_f32); 128]),
            metadata: Object::new(),
            chat_id: Some("chat-1".to_owned()),
            user_id: None,
            project_id: None,
            shared: None,
            unified: None,
            read_from: Object::new(),
        },
        state: UnifiedState {
            embedding_provenance: None,
            domain: None,
            tier,
            expires_at: None,
            importance_score: 0.5,
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: None,
            version: Some(1.0),
        },
        body: MemoryEntryBody::Other(Some("conversation".to_owned())),
    }
}

fn scored(mut e: UnifiedMemoryEntry, score: f64) -> UnifiedMemoryEntry {
    e.state.importance_score = score;
    e
}

fn in_domain(mut e: UnifiedMemoryEntry, domain: &str) -> UnifiedMemoryEntry {
    e.state.domain = Some(domain.to_owned());
    e
}

/// A test on a memory of its own, shut down at the end.
fn with_memory<F: Future<Output = ()> + 'static>(test: impl FnOnce(Rc<Memory>) -> F + 'static) {
    run(async move {
        let m = Rc::new(Memory::open().await);
        test(m.clone()).await;
        m.memory.shutdown().await.unwrap();
    });
}

/// The `memory decay` block: the clock stands at `BASE_TIME` and decay is configured.
fn with_decay<F: Future<Output = ()> + 'static>(test: impl FnOnce(Rc<Memory>) -> F + 'static) {
    set_now_fn(|| BASE_TIME);
    with_memory(move |m| {
        m.configure_decay(true, &["instinct", "analysis-cache"]);
        test(m)
    });
}

fn days_before_base(days: f64) -> f64 {
    BASE_TIME - days * MS_PER_DAY
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 5e-5, "{actual} vs {expected}");
}

// --- Promotion logic -----------------------------------------------------------------------------

#[test]
fn should_promote_persistent_to_ephemeral_when_access_count_reaches_threshold_and_recent() {
    with_memory(|m| async move {
        m.set(entry("promo-1", PERSISTENT, 5.0, sb_rt::date_now()));
        m.sweep().await;
        assert_eq!(promoted("promo-1"), to(&EPHEMERAL));
    });
}

#[test]
fn should_promote_ephemeral_to_working_when_access_count_reaches_threshold_and_recent() {
    with_memory(|m| async move {
        m.set(entry("promo-2", EPHEMERAL, 10.0, sb_rt::date_now()));
        m.sweep().await;
        assert_eq!(promoted("promo-2"), to(&WORKING));
    });
}

#[test]
fn should_not_promote_when_access_count_is_below_threshold() {
    with_memory(|m| async move {
        m.set(entry("no-promo-1", PERSISTENT, 4.0, sb_rt::date_now()));
        m.sweep().await;
        assert!(promoted("no-promo-1").is_empty());
    });
}

#[test]
fn should_not_over_promote_working_tier_stays_working_even_with_high_access_count() {
    with_memory(|m| async move {
        m.set(entry("ceiling-1", WORKING, 100.0, sb_rt::date_now()));
        m.sweep().await;
        assert!(promoted("ceiling-1").is_empty());
        assert!(demoted("ceiling-1").is_empty());
    });
}

// --- Demotion logic ------------------------------------------------------------------------------

#[test]
fn should_demote_working_to_ephemeral_when_last_accessed_before_the_timeout() {
    with_memory(|m| async move {
        let at = sb_rt::date_now() - 8.0 * MS_PER_DAY;
        m.set(entry("demo-1", WORKING, 2.0, at));
        m.sweep().await;
        assert_eq!(demoted("demo-1"), to(&EPHEMERAL));
    });
}

#[test]
fn should_demote_ephemeral_to_persistent_when_last_accessed_before_the_timeout() {
    with_memory(|m| async move {
        let at = sb_rt::date_now() - 10.0 * MS_PER_DAY;
        m.set(entry("demo-2", EPHEMERAL, 1.0, at));
        m.sweep().await;
        assert_eq!(demoted("demo-2"), to(&PERSISTENT));
    });
}

#[test]
fn should_not_over_demote_persistent_tier_stays_persistent_even_when_stale() {
    with_memory(|m| async move {
        let at = sb_rt::date_now() - 30.0 * MS_PER_DAY;
        m.set(entry("floor-1", PERSISTENT, 0.0, at));
        m.sweep().await;
        assert!(promoted("floor-1").is_empty());
        assert!(demoted("floor-1").is_empty());
    });
}

// --- enforceTierLimits after sweep ---------------------------------------------------------------

#[test]
fn should_call_enforce_tier_limits_for_all_3_tiers_after_promotions_demotions() {
    with_memory(|m| async move {
        m.set(entry("enforce-1", PERSISTENT, 10.0, sb_rt::date_now()));
        take_enforced_tiers();
        m.sweep().await;
        let enforced = take_enforced_tiers();
        assert_eq!(enforced.len(), 3);
        for tier in [WORKING, EPHEMERAL, PERSISTENT] {
            assert!(enforced.contains(&tier));
        }
    });
}

// --- Timer lifecycle -----------------------------------------------------------------------------

#[test]
fn should_start_and_stop_auto_tiering_timer() {
    with_memory(|m| async move {
        m.memory.start_auto_tiering(60_000.0, 5.0, 7.0);
        assert!(m.memory.tiering_timer_is_set());
        m.memory.stop_auto_tiering();
        assert!(!m.memory.tiering_timer_is_set());
    });
}

/// The first timer stays: the second start, half an interval later, neither adds a timer nor
/// replaces the first. Each sweep holds the three tiers to their limits once.
#[test]
fn should_not_create_duplicate_timers_on_repeated_start_auto_tiering_calls() {
    with_memory(|m| async move {
        sb_rt::use_virtual_time();
        m.memory.start_auto_tiering(60_000.0, 5.0, 7.0);
        sb_rt::sleep(30_000.0).await;
        m.memory.start_auto_tiering(60_000.0, 5.0, 7.0);
        take_enforced_tiers();
        // The first timer fires at 60 s; a timer armed by the second call would at 90 s.
        sb_rt::sleep(30_001.0).await;
        assert_eq!(take_enforced_tiers().len(), 3);
        sb_rt::sleep(30_000.0).await;
        assert!(take_enforced_tiers().is_empty());
        m.memory.stop_auto_tiering();
        sb_rt::sleep(120_000.0).await;
        assert!(take_enforced_tiers().is_empty());
    });
}

// --- Shutdown stops timer ------------------------------------------------------------------------

#[test]
fn should_call_stop_auto_tiering_in_shutdown_before_save_entries() {
    with_memory(|m| async move {
        m.memory.start_auto_tiering(60_000.0, 5.0, 7.0);
        m.memory.shutdown().await.unwrap();
        assert!(!m.memory.tiering_timer_is_set());
    });
}

// --- Debug logging -------------------------------------------------------------------------------

#[test]
fn should_log_debug_messages_for_tier_transitions() {
    with_memory(|m| async move {
        m.set(entry("log-1", PERSISTENT, 10.0, sb_rt::date_now()));
        m.sweep().await;
        assert!(get_log_ring_buffer().iter().any(|l| {
            let message = l.message.to_string_lossy();
            l.level == sb_log::Level::Debug
                && message.contains("log-1")
                && message.contains("promoted")
        }));
    });
}

// --- Combined sweep ------------------------------------------------------------------------------

#[test]
fn should_correctly_handle_mixed_promotion_demotion_in_one_sweep() {
    with_memory(|m| async move {
        let now = sb_rt::date_now();
        m.set(entry("mixed-hot", PERSISTENT, 20.0, now));
        m.set(entry("mixed-cold", WORKING, 1.0, now - 10.0 * MS_PER_DAY));
        m.set(entry(
            "mixed-stable",
            EPHEMERAL,
            2.0,
            now - 3.0 * MS_PER_DAY,
        ));
        m.sweep().await;
        assert_eq!(promoted("mixed-hot"), to(&EPHEMERAL));
        assert_eq!(demoted("mixed-cold"), to(&EPHEMERAL));
        assert!(promoted("mixed-stable").is_empty());
        assert!(demoted("mixed-stable").is_empty());
    });
}

// --- memory decay --------------------------------------------------------------------------------

#[test]
fn decay_formula_after_10_days_at_lambda_0_10_score_is_0_37_of_original() {
    with_decay(|m| async move {
        let e = entry("decay-formula-1", WORKING, 0.0, days_before_base(10.0));
        m.set(scored(e, 1.0));
        m.sweep().await;
        close(m.score("decay-formula-1"), (-10.0 * 0.10_f64).exp());
    });
}

#[test]
fn entries_with_domain_instinct_are_exempt_from_decay() {
    with_decay(|m| async move {
        let e = entry("instinct-1", PERSISTENT, 0.0, days_before_base(30.0));
        m.set(in_domain(scored(e, 0.8), "instinct"));
        m.sweep().await;
        assert_eq!(m.score("instinct-1"), 0.8);
    });
}

#[test]
fn entries_with_domain_analysis_cache_are_exempt_from_decay() {
    with_decay(|m| async move {
        let e = entry("analysis-cache-1", PERSISTENT, 0.0, days_before_base(20.0));
        m.set(in_domain(scored(e, 0.9), "analysis-cache"));
        m.sweep().await;
        assert_eq!(m.score("analysis-cache-1"), 0.9);
    });
}

#[test]
fn accessing_a_memory_resets_decay() {
    with_decay(|m| async move {
        let e = entry("recent-access-1", EPHEMERAL, 5.0, BASE_TIME);
        m.set(scored(e, 0.8));
        m.sweep().await;
        assert_eq!(m.score("recent-access-1"), 0.8);
    });
}

#[test]
fn importance_score_never_drops_below_0_01_floor() {
    with_decay(|m| async move {
        let e = entry("floor-test-1", WORKING, 0.0, days_before_base(365.0));
        m.set(scored(e, 0.5));
        m.sweep().await;
        assert_eq!(m.score("floor-test-1"), 0.01);
    });
}

#[test]
fn memory_decay_enabled_false_leaves_all_scores_unchanged() {
    with_decay(|m| async move {
        m.configure_decay(false, &["instinct", "analysis-cache"]);
        let e = entry("disabled-1", WORKING, 0.0, days_before_base(10.0));
        m.set(scored(e, 0.7));
        m.sweep().await;
        assert_eq!(m.score("disabled-1"), 0.7);
    });
}

#[test]
fn per_tier_lambda_rates_working_decays_faster_than_ephemeral_than_persistent() {
    with_decay(|m| async move {
        for (id, tier) in [
            ("tier-rate-working", WORKING),
            ("tier-rate-ephemeral", EPHEMERAL),
            ("tier-rate-persistent", PERSISTENT),
        ] {
            m.set(scored(entry(id, tier, 0.0, days_before_base(5.0)), 1.0));
        }
        m.sweep().await;
        let w = m.score("tier-rate-working");
        let e = m.score("tier-rate-ephemeral");
        let p = m.score("tier-rate-persistent");
        assert!(w < e);
        assert!(e < p);
        close(w, (-5.0 * 0.10_f64).exp());
        close(e, (-5.0 * 0.05_f64).exp());
        close(p, (-5.0 * 0.01_f64).exp());
    });
}

#[test]
fn custom_exempt_domain_added_to_config_is_respected() {
    with_decay(|m| async move {
        m.configure_decay(true, &["instinct", "analysis-cache", "custom-domain"]);
        let at = days_before_base(15.0);
        let custom = scored(entry("custom-exempt-1", EPHEMERAL, 0.0, at), 0.6);
        m.set(in_domain(custom, "custom-domain"));
        m.set(scored(entry("normal-1", EPHEMERAL, 0.0, at), 0.6));
        m.sweep().await;
        assert_eq!(m.score("custom-exempt-1"), 0.6);
        assert!(m.score("normal-1") != 0.6);
        close(m.score("normal-1"), 0.6 * (-15.0 * 0.05_f64).exp());
    });
}

#[test]
fn decay_is_applied_before_tiering_decayed_score_influences_demotion_decision() {
    with_decay(|m| async move {
        let id = "decay-before-tiering-1";
        let e = entry(id, EPHEMERAL, 1.0, days_before_base(8.0));
        m.set(scored(e, 0.8));
        m.sweep().await;
        assert_eq!(demoted(id), to(&PERSISTENT));
        close(m.score(id), 0.8 * (-8.0 * 0.05_f64).exp());
    });
}

#[test]
fn decayed_entries_are_persisted_to_db_via_transaction() {
    with_decay(|m| async move {
        let e = entry("persist-decay-1", WORKING, 0.0, days_before_base(5.0));
        m.set(scored(e, 0.9));
        m.sweep().await;

        let handle = m.memory.get_consolidation_internals().sqlite_db.unwrap();
        let row =
            m.db.with(&handle, |c| {
                sb_sqlite::get(
                    c,
                    "SELECT importance_score FROM memory_decay WHERE id = 'persist-decay-1'",
                    &[],
                )
            })
            .unwrap()
            .unwrap();
        let expected = 0.9 * (-5.0 * 0.10_f64).exp();
        let Some(Value::Number(written)) = row.get("importance_score") else {
            unreachable!("no score was written");
        };
        close(*written, expected);
        close(m.score("persist-decay-1"), expected);
    });
}
