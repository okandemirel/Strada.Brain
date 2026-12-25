//! `memory/unified/agentdb-tiering.test.ts`. The original fakes `agentdb-sqlite.js`; here the
//! rows are on a real database, so a persist or a removal is read back from its tables.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::memory::memory_interface::{
    DecayLambdas, MemoryDecayConfig, MemoryEntryBase, MemoryEntryBody, MemoryImportance,
};
use sb_contracts::memory::unified::unified_memory_interface::{
    MaxEntriesPerTier, MemoryTier, UnifiedMemoryConfig, UnifiedMemoryEntry, UnifiedState,
    default_memory_config,
};
use sb_contracts::rag::types::VectorEntry;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_memory::memory::text_index::TextIndex;
use sb_memory::memory::unified::agentdb_sqlite::*;
use sb_memory::memory::unified::agentdb_tiering::{
    AgentDbTieringContext, DECAY_PERSIST_EPSILON, auto_tiering_sweep, enforce_tier_limits,
};
use sb_memory::memory::unified::agentdb_time::set_now_fn;
use sb_memory::memory::unified::agentdb_vector::{MemoryVectorStore, SearchHit, StoreFuture};
use sb_memory::memory::unified::memory_store::AgentStore;
use sb_retrieval::rag::hnsw::hnsw_vector_store::HnswStats;
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_sqlite::{Db, Handle};

const MS_PER_DAY: f64 = 86_400_000.0;
const WORKING: MemoryTier = MemoryTier::Working;
const EPHEMERAL: MemoryTier = MemoryTier::Ephemeral;
const PERSISTENT: MemoryTier = MemoryTier::Persistent;

/// The tier the eviction mechanics run on: Working's overflow moves instead.
const EVICTING: MemoryTier = MemoryTier::Persistent;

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

fn ready<T: 'static>(value: T) -> LocalFuture<'static, T> {
    Box::pin(std::future::ready(value))
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

fn make_entry(id: &str, content: &str) -> UnifiedMemoryEntry {
    let now = sb_rt::date_now();
    UnifiedMemoryEntry {
        base: MemoryEntryBase {
            id: id.to_owned(),
            content: content.into(),
            created_at: now,
            last_accessed_at: Some(now),
            access_count: 0.0,
            tags: Vec::new(),
            importance: MemoryImportance::from("medium"),
            archived: false,
            embedding: Some(Vec::new()),
            metadata: Object::new(),
            chat_id: Some("default".to_owned()),
            user_id: None,
            project_id: None,
            shared: None,
            unified: None,
            read_from: Object::new(),
        },
        state: UnifiedState {
            embedding_provenance: None,
            domain: None,
            tier: EPHEMERAL,
            expires_at: None,
            importance_score: 0.5,
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: None,
            version: Some(1.0),
        },
        body: MemoryEntryBody::Other(Some("note".to_owned())),
    }
}

/// An entry of `tier` with a score, an access count and an age in days.
fn entry(id: &str, tier: MemoryTier, score: f64, access: f64) -> UnifiedMemoryEntry {
    let mut e = make_entry(id, &format!("entry {id}"));
    e.state.tier = tier;
    e.state.importance_score = score;
    e.base.access_count = access;
    e
}

fn accessed(mut e: UnifiedMemoryEntry, at: f64) -> UnifiedMemoryEntry {
    e.base.last_accessed_at = Some(at);
    e
}

/// The vector store: only removals are recorded.
#[derive(Default)]
struct Hnsw {
    removed: RefCell<Vec<Vec<String>>>,
}

struct HnswHandle(Rc<Hnsw>);

impl MemoryVectorStore for HnswHandle {
    fn has(&self, _id: &str) -> bool {
        false
    }
    fn upsert(&self, _entries: Vec<VectorEntry>) -> StoreFuture<()> {
        ready(Ok(()))
    }
    fn remove(&self, ids: Vec<String>) -> StoreFuture<()> {
        self.0.removed.borrow_mut().push(ids);
        ready(Ok(()))
    }
    fn search(&self, _query: &[f64], _top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        ready(Ok(Vec::new()))
    }
    fn can_reset_dimensions(&self) -> bool {
        false
    }
    fn reset_dimensions(&self, _dimensions: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn set_write_serializer(&self, _mutex: Rc<HnswWriteMutex>) {}
}

impl AgentStore for HnswHandle {
    fn replace_all(&self, _entries: Vec<VectorEntry>) -> StoreFuture<()> {
        ready(Ok(()))
    }
    fn shutdown(&self) -> StoreFuture<()> {
        ready(Ok(()))
    }
    fn count(&self) -> Option<Result<f64, AppError>> {
        None
    }
    fn dimensions(&self) -> Option<f64> {
        None
    }
    fn hnsw_stats(&self) -> Result<Option<HnswStats>, AppError> {
        Ok(None)
    }
}

/// What `demoteEntry` does.
#[derive(Clone, Copy, Default)]
enum Demote {
    /// Succeeds and leaves the entry as it is.
    #[default]
    Nothing,
    /// Moves the entry to the tier.
    Move,
    /// Fails.
    Fail,
}

type Calls = RefCell<Vec<(String, MemoryTier)>>;

fn score_of(e: &EntryRef) -> f64 {
    e.borrow().state.importance_score
}

struct Ctx {
    sqlite: AgentDbSqliteContext,
    handle: Handle,
    config: UnifiedMemoryConfig,
    hnsw: Option<Rc<Hnsw>>,
    mutex: Rc<HnswWriteMutex>,
    decay: Option<MemoryDecayConfig>,
    index: Rc<RefCell<TextIndex>>,
    promoted: Calls,
    demoted: Calls,
    demote: Demote,
    /// `enforceTierLimitsOverride`: the calls it got, when the test gives one.
    enforced: Option<RefCell<Vec<MemoryTier>>>,
}

impl Ctx {
    fn new() -> Ctx {
        let sqlite = AgentDbSqliteContext::new(Db::spawn().unwrap(), "/nonexistent-sb-memory");
        fail_next_opens(1);
        init_sqlite(&sqlite).unwrap();
        let handle = sqlite.connection().unwrap();
        let mut config = default_memory_config();
        config.dimensions = 4.0;
        config.max_entries_per_tier = MaxEntriesPerTier {
            working: 5.0,
            ephemeral: 10.0,
            persistent: 20.0,
        };
        Ctx {
            sqlite,
            handle,
            config,
            hnsw: None,
            mutex: Rc::new(HnswWriteMutex::new()),
            decay: None,
            index: Rc::default(),
            promoted: Calls::default(),
            demoted: Calls::default(),
            demote: Demote::default(),
            enforced: None,
        }
    }

    /// The context whose evicting tier holds 5.
    fn evicting() -> Ctx {
        let mut ctx = Ctx::new();
        ctx.config.max_entries_per_tier.persistent = 5.0;
        ctx
    }

    fn decaying(working: f64, ephemeral: f64, persistent: f64) -> Ctx {
        let mut ctx = Ctx::new();
        ctx.decay = Some(MemoryDecayConfig {
            enabled: true,
            lambdas: DecayLambdas {
                working,
                ephemeral,
                persistent,
            },
            exempt_domains: Vec::new(),
            timeout_ms: 30_000.0,
        });
        ctx
    }

    /// Puts the entry in the map and its row in the table.
    fn set(&self, e: UnifiedMemoryEntry) {
        let id = e.base.id.clone();
        let held = entry_ref(e);
        persist_entry(&self.sqlite, &held).unwrap();
        self.sqlite.entries.borrow_mut().set(&id, held);
    }

    fn has(&self, id: &str) -> bool {
        self.sqlite.entries.borrow().has(id)
    }

    fn len(&self) -> usize {
        self.sqlite.entries.borrow().len()
    }

    fn score(&self, id: &str) -> f64 {
        let held = self.sqlite.entries.borrow().get(id).unwrap();
        score_of(&held)
    }

    fn in_tier(&self, tier: &MemoryTier) -> usize {
        self.sqlite
            .entries
            .borrow()
            .values()
            .iter()
            .filter(|e| e.borrow().state.tier == *tier)
            .count()
    }

    fn rows(&self, sql: &'static str) -> Vec<Object> {
        self.sqlite
            .db
            .with(&self.handle, move |c| sb_sqlite::all(c, sql, &[]))
            .unwrap()
    }

    /// The rows the store's removal has taken from the table, of those put there.
    fn removed_rows(&self, put: usize) -> usize {
        put - self.rows("SELECT id FROM memories").len()
    }

    /// `memory_decay`: id, score and time of each written row.
    fn decay_rows(&self) -> Vec<(String, f64, f64)> {
        self.rows("SELECT id, importance_score, decayed_at FROM memory_decay")
            .iter()
            .map(|row| {
                (
                    row.get("id")
                        .and_then(Value::as_str)
                        .unwrap()
                        .to_string_lossy(),
                    row.get("importance_score").and_then(number).unwrap(),
                    row.get("decayed_at").and_then(number).unwrap(),
                )
            })
            .collect()
    }
}

impl AgentDbTieringContext for Ctx {
    fn sqlite(&self) -> &AgentDbSqliteContext {
        &self.sqlite
    }
    fn config(&self) -> &UnifiedMemoryConfig {
        &self.config
    }
    fn hnsw_store(&self) -> Option<Rc<dyn AgentStore>> {
        self.hnsw
            .clone()
            .map(|h| Rc::new(HnswHandle(h)) as Rc<dyn AgentStore>)
    }
    fn write_mutex(&self) -> Rc<HnswWriteMutex> {
        self.mutex.clone()
    }
    fn decay_config(&self) -> Option<MemoryDecayConfig> {
        self.decay.clone()
    }
    fn text_index(&self) -> Rc<RefCell<TextIndex>> {
        self.index.clone()
    }
    fn promote_entry(
        &self,
        id: &str,
        new_tier: MemoryTier,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.promoted.borrow_mut().push((id.to_owned(), new_tier));
        ready(Ok(()))
    }
    fn demote_entry(
        &self,
        id: &str,
        new_tier: MemoryTier,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.demoted
            .borrow_mut()
            .push((id.to_owned(), new_tier.clone()));
        ready(match self.demote {
            Demote::Nothing => Ok(()),
            Demote::Move => {
                let held = self.sqlite.entries.borrow().get(id).unwrap();
                held.borrow_mut().state.tier = new_tier;
                Ok(())
            }
            Demote::Fail => Err(AppError::new("write failed")),
        })
    }
    fn enforce_tier_limits_override(
        &self,
        tier: MemoryTier,
    ) -> Option<LocalFuture<'static, Result<(), AppError>>> {
        let calls = self.enforced.as_ref()?;
        calls.borrow_mut().push(tier);
        Some(ready(Ok(())))
    }
}

fn enforce(ctx: &Rc<Ctx>, tier: MemoryTier) {
    let ctx: Rc<dyn AgentDbTieringContext> = ctx.clone();
    run(enforce_tier_limits(ctx, tier)).unwrap();
}

fn sweep_with(ctx: &Rc<Ctx>, promotion_threshold: f64) {
    let ctx: Rc<dyn AgentDbTieringContext> = ctx.clone();
    run(auto_tiering_sweep(ctx, promotion_threshold, 7.0)).unwrap();
}

fn sweep(ctx: &Rc<Ctx>) {
    sweep_with(ctx, 10.0);
}

/// `vi.mocked(getNow).mockReturnValue(now)`.
fn freeze() -> f64 {
    let now = sb_rt::date_now();
    set_now_fn(move || now);
    now
}

/// Eight entries of a tier, scored and accessed by their place.
fn eight(ctx: &Ctx, prefix: &str, tier: &MemoryTier) {
    for i in 0..8 {
        let n = f64::from(i);
        ctx.set(entry(&format!("{prefix}{i}"), tier.clone(), n * 0.1, n));
    }
}

fn moves(ids: &[&str]) -> Vec<(String, MemoryTier)> {
    ids.iter()
        .map(|id| ((*id).to_owned(), PERSISTENT))
        .collect()
}

// --- enforceTierLimits ---------------------------------------------------------------------------

#[test]
fn should_not_remove_entries_when_under_the_limit() {
    let ctx = Ctx::evicting();
    ctx.set(entry("e1", EVICTING, 0.5, 0.0));
    ctx.set(entry("e2", EVICTING, 0.5, 0.0));
    let ctx = Rc::new(ctx);
    enforce(&ctx, EVICTING);
    assert_eq!(ctx.len(), 2);
}

#[test]
fn should_remove_lowest_scoring_entries_when_over_the_limit() {
    let ctx = Ctx::evicting();
    eight(&ctx, "w", &EVICTING);
    let ctx = Rc::new(ctx);
    enforce(&ctx, EVICTING);
    assert_eq!(ctx.in_tier(&EVICTING), 5);
}

#[test]
fn keeps_the_most_important_entries_even_when_some_scores_are_non_finite() {
    let ctx = Ctx::evicting();
    ctx.set(entry("vital", EVICTING, 0.99, 50.0));
    for i in 0..7 {
        let mut e = entry(&format!("junk{i}"), EVICTING, 0.01, 0.0);
        if i % 2 == 0 {
            e.base.read_from.insert("importanceScore", Value::Undefined);
        } else {
            e.state.importance_score = f64::NAN;
        }
        ctx.set(e);
    }
    let ctx = Rc::new(ctx);
    enforce(&ctx, EVICTING);
    assert!(ctx.has("vital"));
}

#[test]
fn should_keep_higher_scoring_entries_and_remove_lower_scoring_ones() {
    let ctx = Ctx::evicting();
    ctx.set(entry("low", EVICTING, 0.1, 0.0));
    ctx.set(entry("high", EVICTING, 0.9, 50.0));
    for i in 0..5 {
        ctx.set(entry(&format!("fill{i}"), EVICTING, 0.5, 10.0));
    }
    let ctx = Rc::new(ctx);
    enforce(&ctx, EVICTING);
    assert!(ctx.has("high"));
    assert!(!ctx.has("low"));
}

#[test]
fn should_call_hnsw_remove_when_hnsw_store_is_present() {
    let mut ctx = Ctx::evicting();
    let hnsw = Rc::new(Hnsw::default());
    ctx.hnsw = Some(hnsw.clone());
    eight(&ctx, "hw", &EVICTING);
    enforce(&Rc::new(ctx), EVICTING);
    assert!(!hnsw.removed.borrow().is_empty());
}

#[test]
fn should_call_remove_persisted_entry_for_evicted_entries() {
    let ctx = Ctx::evicting();
    eight(&ctx, "p", &EVICTING);
    let ctx = Rc::new(ctx);
    enforce(&ctx, EVICTING);
    assert_eq!(ctx.removed_rows(8), 3);
}

#[test]
fn should_only_affect_entries_in_the_specified_tier() {
    let ctx = Ctx::evicting();
    for i in 0..8 {
        ctx.set(entry(&format!("w{i}"), EVICTING, 0.1, 0.0));
    }
    ctx.set(make_entry("eph1", "ephemeral"));
    let ctx = Rc::new(ctx);
    enforce(&ctx, EVICTING);
    assert!(ctx.has("eph1"));
}

#[test]
fn moves_working_overflow_to_persistent_instead_of_deleting_it_lowest_scoring_first() {
    let mut ctx = Ctx::new();
    let hnsw = Rc::new(Hnsw::default());
    ctx.hnsw = Some(hnsw.clone());
    ctx.demote = Demote::Move;
    eight(&ctx, "w", &WORKING);
    let ctx = Rc::new(ctx);
    enforce(&ctx, WORKING);

    assert_eq!(ctx.len(), 8);
    assert_eq!(*ctx.demoted.borrow(), moves(&["w0", "w1", "w2"]));
    assert_eq!(ctx.removed_rows(8), 0);
    assert!(hnsw.removed.borrow().is_empty());
}

#[test]
fn moved_overflow_counts_against_the_persistent_cap_which_is_the_one_that_deletes() {
    let mut ctx = Ctx::new();
    ctx.demote = Demote::Move;
    for i in 0..20 {
        ctx.set(entry(&format!("p{i}"), PERSISTENT, 0.8, 0.0));
    }
    for i in 0..7 {
        ctx.set(entry(&format!("w{i}"), WORKING, 0.3, 0.0));
    }
    let ctx = Rc::new(ctx);
    enforce(&ctx, WORKING);

    assert_eq!(ctx.demoted.borrow().len(), 2);
    assert_eq!(ctx.in_tier(&WORKING), 5);
    assert_eq!(ctx.in_tier(&PERSISTENT), 20);
    assert_eq!(ctx.removed_rows(27), 2);
}

#[test]
fn keeps_working_overflow_it_could_not_move_rather_than_deleting_it() {
    let mut ctx = Ctx::new();
    ctx.demote = Demote::Fail;
    for i in 0..8 {
        ctx.set(entry(&format!("w{i}"), WORKING, 0.5, 0.0));
    }
    let ctx = Rc::new(ctx);
    enforce(&ctx, WORKING);

    assert_eq!(ctx.len(), 8);
    assert_eq!(ctx.removed_rows(8), 0);
}

// --- autoTieringSweep ----------------------------------------------------------------------------

#[test]
fn should_promote_entries_with_high_access_count_and_recent_access() {
    let now = freeze();
    let ctx = Ctx::new();
    ctx.set(accessed(entry("hot", EPHEMERAL, 0.5, 20.0), now));
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    assert!(ctx.promoted.borrow().contains(&("hot".to_owned(), WORKING)));
}

#[test]
fn should_promote_persistent_to_ephemeral_when_threshold_met() {
    let now = freeze();
    let ctx = Ctx::new();
    ctx.set(accessed(entry("rising", PERSISTENT, 0.5, 15.0), now));
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    assert!(
        ctx.promoted
            .borrow()
            .contains(&("rising".to_owned(), EPHEMERAL))
    );
}

#[test]
fn should_demote_stale_working_entries_to_ephemeral() {
    let now = freeze();
    let ctx = Ctx::new();
    let stale = entry("stale", WORKING, 0.5, 1.0);
    ctx.set(accessed(stale, now - 10.0 * MS_PER_DAY));
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    assert!(
        ctx.demoted
            .borrow()
            .contains(&("stale".to_owned(), EPHEMERAL))
    );
}

#[test]
fn should_demote_stale_ephemeral_entries_to_persistent() {
    let now = freeze();
    let ctx = Ctx::new();
    let old = entry("old", EPHEMERAL, 0.5, 0.0);
    ctx.set(accessed(old, now - 14.0 * MS_PER_DAY));
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    assert!(
        ctx.demoted
            .borrow()
            .contains(&("old".to_owned(), PERSISTENT))
    );
}

#[test]
fn should_not_change_tier_for_entries_that_do_not_meet_any_threshold() {
    let now = freeze();
    let ctx = Ctx::new();
    let normal = entry("normal", EPHEMERAL, 0.5, 3.0);
    ctx.set(accessed(normal, now - 3.0 * MS_PER_DAY));
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    assert!(ctx.promoted.borrow().is_empty());
    assert!(ctx.demoted.borrow().is_empty());
}

#[test]
fn should_enforce_tier_limits_after_sweep() {
    freeze();
    let mut ctx = Ctx::new();
    ctx.enforced = Some(RefCell::new(Vec::new()));
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    let calls = ctx.enforced.as_ref().unwrap().borrow();
    assert_eq!(calls.len(), 3);
    for tier in [WORKING, EPHEMERAL, PERSISTENT] {
        assert!(calls.contains(&tier));
    }
}

// --- decay pass ----------------------------------------------------------------------------------

#[test]
fn should_apply_exponential_decay_to_importance_scores() {
    let now = freeze();
    let ctx = Ctx::decaying(0.1, 0.05, 0.01);
    let e = entry("decay1", EPHEMERAL, 0.8, 0.0);
    ctx.set(accessed(e, now - 5.0 * MS_PER_DAY));
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    assert!(ctx.score("decay1") < 0.8);
    assert!(ctx.score("decay1") > 0.01);
}

#[test]
fn should_use_correct_lambda_for_each_tier() {
    let now = freeze();
    let ctx = Ctx::decaying(0.5, 0.1, 0.01);
    for (id, tier) in [("w1", WORKING), ("p1", PERSISTENT)] {
        ctx.set(accessed(entry(id, tier, 0.8, 0.0), now - 3.0 * MS_PER_DAY));
    }
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    assert!(ctx.score("w1") < ctx.score("p1"));
}

#[test]
fn should_skip_exempt_domains_in_decay() {
    let now = freeze();
    let mut ctx = Ctx::decaying(0.1, 0.1, 0.1);
    ctx.decay.as_mut().unwrap().exempt_domains = vec!["instinct".to_owned()];
    let mut e = accessed(
        entry("exempt1", EPHEMERAL, 0.8, 0.0),
        now - 30.0 * MS_PER_DAY,
    );
    e.state.domain = Some("instinct".to_owned());
    ctx.set(e);
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    assert_eq!(ctx.score("exempt1"), 0.8);
}

#[test]
fn should_not_decay_entries_accessed_just_now() {
    let now = freeze();
    let ctx = Ctx::decaying(0.1, 0.1, 0.1);
    ctx.set(accessed(entry("fresh", EPHEMERAL, 0.8, 0.0), now));
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    assert_eq!(ctx.score("fresh"), 0.8);
}

#[test]
fn should_floor_decayed_scores_at_0_01() {
    let now = freeze();
    let ctx = Ctx::decaying(0.1, 0.1, 0.1);
    let e = entry("ancient", EPHEMERAL, 0.1, 0.0);
    ctx.set(accessed(e, now - 365.0 * MS_PER_DAY));
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    assert!(ctx.score("ancient") >= 0.01);
}

/// `passes` sweeps five minutes apart over one persistent note; the scores written, one for
/// each write (a write stamps the pass's own time on the row).
fn five_minute_passes(passes: u32) -> (Rc<Ctx>, Vec<f64>) {
    let start = sb_rt::date_now();
    let ctx = Ctx::decaying(0.1, 0.05, 0.01);
    ctx.set(accessed(entry("p1", PERSISTENT, 0.8, 0.0), start));
    let ctx = Rc::new(ctx);
    let mut written = Vec::new();
    let mut last_write = None;
    for k in 1..=passes {
        let at = start + f64::from(k) * 5.0 * 60_000.0;
        set_now_fn(move || at);
        sweep_with(&ctx, 1_000.0);
        if let Some((_, score, decayed_at)) = ctx.decay_rows().pop()
            && last_write != Some(decayed_at)
        {
            last_write = Some(decayed_at);
            written.push(score);
        }
    }
    (ctx, written)
}

#[test]
fn repeated_sweeps_compose_to_the_closed_form_instead_of_compounding() {
    let (ctx, _) = five_minute_passes(288);
    assert!((ctx.score("p1") - 0.8 * (-0.01_f64).exp()).abs() < 5e-7);
}

#[test]
fn persists_a_score_only_once_it_has_moved_by_the_epsilon_and_decays_it_in_memory_every_pass() {
    let (ctx, written) = five_minute_passes(576);
    assert_eq!(written.len(), 1);
    assert!(0.8 - written[0] >= DECAY_PERSIST_EPSILON);
    assert!(0.8 - written[0] < DECAY_PERSIST_EPSILON + 1e-4);
    assert!((ctx.score("p1") - 0.8 * (-0.02_f64).exp()).abs() < 5e-7);
}

/// One logger for the binary, whose ring holds the lines.
fn logs() {
    static DIR: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = sb_replay::TempDir::new().unwrap();
        create_logger("debug", &dir.join("tiering.log")).unwrap();
        dir
    });
}

#[test]
fn should_batch_persist_all_decayed_entries() {
    logs();
    let now = freeze();
    let ctx = Ctx::decaying(0.1, 0.1, 0.1);
    for i in 0..5 {
        let e = entry(&format!("d{i}"), EPHEMERAL, 0.5, 0.0);
        ctx.set(accessed(e, now - 5.0 * MS_PER_DAY));
    }
    let ctx = Rc::new(ctx);
    sweep(&ctx);

    // One batch: one line for it, naming five entries, and their five rows. No other test of
    // this binary decays five entries.
    let batches = get_log_ring_buffer()
        .iter()
        .filter(|l| l.message.to_string_lossy() == "[AgentDBMemory] Decay sweep complete")
        .filter(|l| {
            l.meta
                .as_ref()
                .and_then(|m| m.get("decayedCount"))
                .and_then(number)
                == Some(5.0)
        })
        .count();
    assert_eq!(batches, 1);
    assert_eq!(ctx.decay_rows().len(), 5);
}

#[test]
fn should_not_persist_when_no_scores_changed() {
    let now = freeze();
    let ctx = Ctx::decaying(0.1, 0.1, 0.1);
    ctx.set(accessed(entry("recent", EPHEMERAL, 0.5, 0.0), now));
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    assert!(ctx.decay_rows().is_empty());
}

#[test]
fn should_skip_decay_when_decay_config_is_disabled() {
    let now = freeze();
    let mut ctx = Ctx::decaying(0.1, 0.1, 0.1);
    ctx.decay.as_mut().unwrap().enabled = false;
    let e = entry("nodecay", EPHEMERAL, 0.5, 0.0);
    ctx.set(accessed(e, now - 30.0 * MS_PER_DAY));
    let ctx = Rc::new(ctx);
    sweep(&ctx);
    assert_eq!(ctx.score("nodecay"), 0.5);
}
