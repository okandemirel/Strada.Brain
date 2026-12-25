//! `memory/unified/agentdb-tiering.ts`: tier limits, the decay pass and the auto-tiering sweep.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use sb_contracts::memory::memory_interface::MemoryDecayConfig;
use sb_contracts::memory::unified::unified_memory_interface::{
    MemoryTier, UnifiedMemoryConfig, UnifiedMemoryEntry,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::sort_by;
use sb_log::log;
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::start;

use super::agentdb_retrieval::{js_max, slice_to, terms_of};
use super::agentdb_sqlite::{
    AgentDbSqliteContext, EntryRef, importance_score, kept, numeric, persist_decayed_entries,
    remove_persisted_entry,
};
use super::agentdb_time::get_now;
use super::memory_store::AgentStore;
use crate::memory::text_index::TextIndex;

const MS_PER_DAY: f64 = 86_400_000.0;

/// What the tiering helpers need of a store (`AgentDBTieringContext`).
pub trait AgentDbTieringContext {
    fn sqlite(&self) -> &AgentDbSqliteContext;
    fn config(&self) -> &UnifiedMemoryConfig;
    fn hnsw_store(&self) -> Option<Rc<dyn AgentStore>>;
    fn write_mutex(&self) -> Rc<HnswWriteMutex>;
    fn decay_config(&self) -> Option<MemoryDecayConfig>;
    /// An eviction mirrors its removal here, else the document frequencies drift.
    fn text_index(&self) -> Rc<RefCell<TextIndex>>;
    /// `promoteEntry`: the call does the work and gives the promise.
    fn promote_entry(
        &self,
        id: &str,
        new_tier: MemoryTier,
    ) -> LocalFuture<'static, Result<(), AppError>>;
    fn demote_entry(
        &self,
        id: &str,
        new_tier: MemoryTier,
    ) -> LocalFuture<'static, Result<(), AppError>>;
    /// `enforceTierLimitsOverride`, so that a store's own method is what the sweep calls.
    fn enforce_tier_limits_override(
        &self,
        _tier: MemoryTier,
    ) -> Option<LocalFuture<'static, Result<(), AppError>>> {
        None
    }
}

/// Where a tier's overflow goes instead of being deleted. Working's skips Ephemeral, whose TTL
/// would expire the moved rows.
fn overflow_tier(tier: &MemoryTier) -> Option<MemoryTier> {
    (*tier == MemoryTier::Working).then_some(MemoryTier::Persistent)
}

/// `maxEntriesPerTier[tier]`.
fn max_entries(config: &UnifiedMemoryConfig, tier: &MemoryTier) -> Option<f64> {
    let tiers = &config.max_entries_per_tier;
    match tier.as_str() {
        "working" => Some(tiers.working),
        "ephemeral" => Some(tiers.ephemeral),
        "persistent" => Some(tiers.persistent),
        _ => None,
    }
}

/// `entry.tier`: the text it is compared by; a stored value that is no text is no tier.
fn tier_of(entry: &UnifiedMemoryEntry) -> Option<&str> {
    kept(entry, "tier")
        .is_none()
        .then(|| entry.state.tier.as_str())
}

/// `entry.accessCount`, as a number.
fn access_count(entry: &UnifiedMemoryEntry) -> f64 {
    kept(entry, "accessCount").map_or(entry.base.access_count, numeric)
}

fn last_accessed_at(entry: &UnifiedMemoryEntry) -> f64 {
    kept(entry, "lastAccessedAt")
        .map_or_else(|| entry.base.last_accessed_at.unwrap_or(f64::NAN), numeric)
}

/// The value an eviction sorts by. Neither field can make it NaN.
fn eviction_score(entry: &EntryRef) -> f64 {
    let entry = entry.borrow();
    // `Number.isFinite` is false for a value that is not of the number type.
    let importance = match kept(&entry, "importanceScore") {
        None if entry.state.importance_score.is_finite() => entry.state.importance_score,
        _ => 0.0,
    };
    let access = match kept(&entry, "accessCount") {
        None if entry.base.access_count.is_finite() => entry.base.access_count,
        _ => 0.0,
    };
    importance * 0.7 + (access / 100.0) * 0.3
}

/// Holds each tier to its limit: the lowest-scoring overflow moves to a colder tier, or goes.
pub async fn enforce_tier_limits(
    ctx: Rc<dyn AgentDbTieringContext>,
    tier: MemoryTier,
) -> Result<(), AppError> {
    let Some(max) = max_entries(ctx.config(), &tier) else {
        return Ok(());
    };
    let mut entries: Vec<EntryRef> = ctx
        .sqlite()
        .entries
        .borrow()
        .values()
        .into_iter()
        .filter(|e| tier_of(&e.borrow()) == Some(tier.as_str()))
        .collect();

    let length = entries.len() as f64;
    if length > max {
        sort_by(&mut entries, |a, b| eviction_score(a) - eviction_score(b));
        let to_remove = slice_to(entries, Some(length - max));

        if let Some(overflow) = overflow_tier(&tier) {
            for entry in &to_remove {
                let id = entry.borrow().base.id.clone();
                let moved = start(ctx.demote_entry(&id, overflow.clone())).await;
                if let Err(error) = moved {
                    // Left over the cap rather than deleted; the next write retries.
                    log!(
                        Warn,
                        "[AgentDBMemory] Tier overflow could not be moved",
                        "id" => entry.borrow().base.id.as_str(),
                        "from" => tier.as_str(),
                        "to" => overflow.as_str(),
                        "error" => error.message.as_str()
                    );
                }
            }
            log!(
                Debug,
                "[AgentDBMemory] Moved tier overflow",
                "from" => tier.as_str(),
                "to" => overflow.as_str(),
                "moved" => to_remove.len() as f64
            );
            let again: LocalFuture<'static, Result<(), AppError>> =
                Box::pin(enforce_tier_limits(ctx.clone(), overflow));
            return start(again).await;
        }

        if let Some(store) = ctx.hnsw_store() {
            let ids: Vec<String> = to_remove
                .iter()
                .map(|e| e.borrow().base.id.clone())
                .collect();
            let mutex = ctx.write_mutex();
            start(async move {
                mutex
                    .with_lock(move || async move {
                        for id in ids {
                            start(store.remove(vec![id])).await?;
                        }
                        Ok::<(), AppError>(())
                    })
                    .await
            })
            .await?;
        }
        for entry in &to_remove {
            // The terms are read before the entry leaves the map.
            let terms = terms_of(&entry.borrow())?;
            ctx.text_index().borrow_mut().remove_document(&terms);
            let id = entry.borrow().base.id.clone();
            ctx.sqlite().entries.borrow_mut().delete(&id);
            remove_persisted_entry(ctx.sqlite(), &id);
        }

        log!(
            Debug,
            "[AgentDBMemory] Enforced tier limits",
            "tier" => tier.as_str(),
            "removed" => to_remove.len() as f64
        );
    }
    Ok(())
}

/// How far a decayed score must move from the score last written before a pass writes it.
pub const DECAY_PERSIST_EPSILON: f64 = 0.01;

/// The score last written for an entry, keyed by the object itself. The weak reference keeps
/// the address from being used again.
type PersistedScores = HashMap<usize, (Weak<RefCell<UnifiedMemoryEntry>>, f64)>;

thread_local! {
    static PERSISTED_SCORES: RefCell<PersistedScores> = RefCell::new(HashMap::new());
}

fn written_score(entry: &EntryRef) -> Option<f64> {
    PERSISTED_SCORES.with_borrow(|scores| scores.get(&(Rc::as_ptr(entry) as usize)).map(|s| s.1))
}

fn set_written_score(entry: &EntryRef, score: f64) {
    PERSISTED_SCORES.with_borrow_mut(|scores| {
        if scores.len() == scores.capacity() {
            scores.retain(|_, (held, _)| held.strong_count() > 0);
        }
        scores.insert(Rc::as_ptr(entry) as usize, (Rc::downgrade(entry), score));
    });
}

/// Exponential decay of every entry whose domain is not exempt.
pub fn decay_sweep(ctx: &dyn AgentDbTieringContext) {
    let now = get_now();
    let Some(config) = ctx.decay_config().filter(|c| c.enabled) else {
        return;
    };
    let mut decayed_ids: Vec<String> = Vec::new();

    let snapshot = ctx.sqlite().entries.borrow().values();
    for entry in snapshot {
        let (moved, new_score, written) = {
            let held = entry.borrow();
            if held
                .state
                .domain
                .as_ref()
                .is_some_and(|d| !d.is_empty() && config.exempt_domains.contains(d))
            {
                continue;
            }

            // Only the time not yet decayed: the score is already decayed up to the last pass.
            let decayed_at = kept(&held, "decayedAt")
                .map_or_else(|| held.state.decayed_at.unwrap_or(0.0), numeric);
            let decay_from = js_max(last_accessed_at(&held), decayed_at);
            let days_undecayed = (now - decay_from) / MS_PER_DAY;
            if days_undecayed <= 0.0 {
                continue;
            }

            let lambda = match tier_of(&held) {
                Some("working") => config.lambdas.working,
                Some("ephemeral") => config.lambdas.ephemeral,
                Some("persistent") => config.lambdas.persistent,
                _ => f64::NAN,
            };
            let current = importance_score(&held);
            let decayed = current * libm::exp(-days_undecayed * lambda);
            let new_score = js_max(decayed, 0.01);
            let written = written_score(&entry).unwrap_or(current);
            let moved = (new_score - written).abs() >= DECAY_PERSIST_EPSILON;
            (moved, new_score, written)
        };
        {
            let mut held = entry.borrow_mut();
            held.base.read_from.remove("decayedAt");
            held.state.decayed_at = Some(now);
            held.base.read_from.remove("importanceScore");
            held.state.importance_score = new_score;
        }
        set_written_score(&entry, if moved { new_score } else { written });
        if moved {
            decayed_ids.push(entry.borrow().base.id.clone());
        }
    }

    // Only the entries whose scores moved by the epsilon are written.
    if !decayed_ids.is_empty() {
        persist_decayed_entries(ctx.sqlite(), &decayed_ids);
        log!(
            Debug,
            "[AgentDBMemory] Decay sweep complete",
            "decayedCount" => decayed_ids.len() as f64
        );
    }
}

fn tier_order(tier: &str) -> Option<f64> {
    match tier {
        "working" => Some(0.0),
        "ephemeral" => Some(1.0),
        "persistent" => Some(2.0),
        _ => None,
    }
}

/// A full sweep: the decay pass, then promotions and demotions, then the limits.
pub async fn auto_tiering_sweep(
    ctx: Rc<dyn AgentDbTieringContext>,
    promotion_threshold: f64,
    demotion_timeout_days: f64,
) -> Result<(), AppError> {
    let now = get_now();
    let mut promoted = 0.0;
    let mut demoted = 0.0;

    decay_sweep(&*ctx);

    let snapshot = ctx.sqlite().entries.borrow().values();
    for entry in snapshot {
        let (current, target) = {
            let held = entry.borrow();
            let days_since_access = (now - last_accessed_at(&held)) / MS_PER_DAY;
            let Some(current) = tier_of(&held).map(str::to_owned) else {
                continue;
            };
            let target = if access_count(&held) >= promotion_threshold && days_since_access < 1.0 {
                // Promotion: used often and lately.
                match current.as_str() {
                    "persistent" => Some(MemoryTier::Ephemeral),
                    "ephemeral" => Some(MemoryTier::Working),
                    _ => None,
                }
            } else if days_since_access > demotion_timeout_days {
                // Demotion: stale.
                match current.as_str() {
                    "working" => Some(MemoryTier::Ephemeral),
                    "ephemeral" => Some(MemoryTier::Persistent),
                    _ => None,
                }
            } else {
                None
            };
            (current, target)
        };

        if let Some(target) = target {
            let is_promotion = tier_order(target.as_str()) < tier_order(&current);
            let id = entry.borrow().base.id.clone();
            if is_promotion {
                // The result is not read.
                let _ = start(ctx.promote_entry(&id, target.clone())).await;
                promoted += 1.0;
            } else {
                let _ = start(ctx.demote_entry(&id, target.clone())).await;
                demoted += 1.0;
            }
            log!(
                Debug,
                format!(
                    "[AgentDBMemory] Entry {} {} {}->{}",
                    entry.borrow().base.id,
                    if is_promotion { "promoted" } else { "demoted" },
                    current,
                    target.as_str()
                )
            );
        }
    }

    // After the moves, the limits of every tier.
    for tier in [
        MemoryTier::Working,
        MemoryTier::Ephemeral,
        MemoryTier::Persistent,
    ] {
        match ctx.enforce_tier_limits_override(tier.clone()) {
            Some(enforced) => start(enforced).await?,
            None => start(enforce_tier_limits(ctx.clone(), tier)).await?,
        }
    }

    if promoted > 0.0 || demoted > 0.0 {
        log!(
            Debug,
            "[AgentDBMemory] Auto-tiering sweep complete",
            "promoted" => promoted,
            "demoted" => demoted
        );
    }
    Ok(())
}
