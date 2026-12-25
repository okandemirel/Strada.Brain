//! Decay, auto-tiering, tier moves, expiry, and the contexts the helpers work through.

use std::cell::{Cell, RefCell};
use std::future::{Ready, ready};
use std::rc::Rc;

use sb_contracts::memory::memory_interface::{DecayStats, DecayTierStats, MemoryDecayConfig};
use sb_contracts::memory::unified::unified_memory_interface::{
    MemoryTier, UnifiedMemoryConfig, UnifiedMemoryEntry,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Object;
use sb_log::log;
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::{set_interval, start, yield_now};

use super::super::agentdb_retrieval::{AgentDbRetrievalContext, VectorSource, js_max, terms_of};
use super::super::agentdb_sqlite::{
    AgentDbSqliteContext, EntryRef, SharedEntries, average_score, importance_score, kept, numeric,
    persist_entry, remove_persisted_entry, truthy,
};
use super::super::agentdb_tiering::{
    AgentDbTieringContext, auto_tiering_sweep, decay_sweep, enforce_tier_limits,
};
use super::super::agentdb_time::get_now;
use super::super::agentdb_vector::{
    AgentDbVectorContext, MemoryVectorStore, StoreFuture, TieringParams,
};
use super::super::memory_store::{AgentStore, as_vector_store};
use super::AgentDbMemory;
use crate::memory::text_index::TextIndex;

fn app_error(name: &str, message: &str) -> AppError {
    AppError {
        name: name.to_owned(),
        ..AppError::new(message)
    }
}

impl AgentDbMemory {
    /// Configures the decay of importance scores.
    pub fn set_decay_config(&self, config: MemoryDecayConfig) {
        *self.0.decay_config.borrow_mut() = Some(config);
    }

    /// Entries, average score, entries at the floor and lambda of each tier.
    pub fn get_decay_stats(&self) -> DecayStats {
        let config = self.0.decay_config.borrow();
        let enabled = config.as_ref().is_some_and(|c| c.enabled);
        let lambdas = config.as_ref().map_or([0.0; 3], |c| {
            [c.lambdas.working, c.lambdas.ephemeral, c.lambdas.persistent]
        });
        let exempt_domains = config
            .as_ref()
            .map(|c| c.exempt_domains.clone())
            .unwrap_or_default();

        let names = ["working", "ephemeral", "persistent"];
        let mut tiers: Vec<(String, DecayTierStats)> = names
            .iter()
            .zip(lambdas)
            .map(|(name, lambda)| {
                let stats = DecayTierStats {
                    entries: 0.0,
                    avg_score: 0.0,
                    at_floor: 0.0,
                    lambda,
                };
                ((*name).to_owned(), stats)
            })
            .collect();
        let mut counted: [Vec<EntryRef>; 3] = Default::default();
        let mut total_exempt = 0.0;

        for held in self.0.sqlite.entries.borrow().values() {
            let entry = held.borrow();
            if entry
                .state
                .domain
                .as_ref()
                .is_some_and(|d| !d.is_empty() && exempt_domains.contains(d))
            {
                total_exempt += 1.0;
                continue;
            }
            if kept(&entry, "tier").is_some() {
                continue;
            }
            let Some(at) = names.iter().position(|n| *n == entry.state.tier.as_str()) else {
                continue;
            };
            let score = importance_score(&entry);
            if let (Some((_, stats)), Some(counted)) = (tiers.get_mut(at), counted.get_mut(at)) {
                stats.entries += 1.0;
                counted.push(held.clone());
                if score <= 0.01 {
                    stats.at_floor += 1.0;
                }
            }
        }
        for ((_, stats), counted) in tiers.iter_mut().zip(&counted) {
            if !counted.is_empty() {
                stats.avg_score = average_score(counted);
            }
        }

        DecayStats {
            enabled,
            tiers,
            exempt_domains,
            total_exempt,
        }
    }

    pub fn start_auto_tiering(
        &self,
        interval_ms: f64,
        promotion_threshold: f64,
        demotion_timeout_days: f64,
    ) {
        if self.0.tiering_timer.borrow().is_some() {
            return;
        }
        self.0.tiering_params.set(Some(TieringParams {
            interval_ms,
            promotion_threshold,
            demotion_timeout_days,
        }));
        let this = self.clone();
        let timer = set_interval(interval_ms, move || {
            let sweep = start(this.auto_tiering_sweep(promotion_threshold, demotion_timeout_days));
            let this = this.clone();
            start(async move {
                if let Err(error) = sweep.await {
                    log!(
                        Error,
                        "[AgentDBMemory] Auto-tiering sweep failed",
                        "error" => Self::thrown_text(&error)
                    );
                }
                // Expired entries are cleaned up on the same cadence.
                yield_now().await;
                let cleaned = start(async move { this.cleanup_expired().await });
                if let Err(error) = cleaned.await {
                    log!(
                        Error,
                        "[AgentDBMemory] Expired-entry cleanup failed",
                        "error" => Self::thrown_text(&error)
                    );
                }
            });
        });
        timer.unref();
        *self.0.tiering_timer.borrow_mut() = Some(timer);
    }

    pub fn stop_auto_tiering(&self) {
        if let Some(timer) = self.0.tiering_timer.borrow_mut().take() {
            timer.clear();
        }
    }

    /// The decay pass alone on a timer, for when auto-tiering is off.
    pub fn start_decay(&self, interval_ms: f64) {
        if self.0.decay_timer.borrow().is_some() {
            return;
        }
        let this = self.clone();
        let timer = set_interval(interval_ms, move || decay_sweep(&this));
        timer.unref();
        *self.0.decay_timer.borrow_mut() = Some(timer);
    }

    pub fn stop_decay(&self) {
        if let Some(timer) = self.0.decay_timer.borrow_mut().take() {
            timer.clear();
        }
    }

    /// The method returns the helper's promise: two more ticks.
    fn auto_tiering_sweep(
        &self,
        promotion_threshold: f64,
        demotion_timeout_days: f64,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let ctx = Rc::new(self.clone());
        Box::pin(async move {
            let swept = start(auto_tiering_sweep(
                ctx,
                promotion_threshold,
                demotion_timeout_days,
            ));
            yield_now().await;
            swept.await
        })
    }

    /// The method returns the helper's promise: two more ticks.
    pub(super) fn enforce_tier_limits(
        &self,
        tier: MemoryTier,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        #[cfg(any(test, feature = "test-hooks"))]
        ENFORCED.with_borrow_mut(|tiers| tiers.push(tier.clone()));
        let ctx = Rc::new(self.clone());
        Box::pin(async move {
            let enforced = start(enforce_tier_limits(ctx, tier));
            yield_now().await;
            enforced.await
        })
    }

    fn entry(&self, id: &str) -> Result<EntryRef, AppError> {
        self.0
            .sqlite
            .entries
            .borrow()
            .get(id)
            .ok_or_else(|| AppError::new(format!("Entry not found: {id}")))
    }

    fn persist(&self, entry: &EntryRef) -> Result<(), AppError> {
        persist_entry(&self.0.sqlite, entry).map_err(|e| app_error(e.name(), e.message()))
    }

    pub fn promote_entry(
        &self,
        id: &str,
        new_tier: MemoryTier,
    ) -> Ready<Result<EntryRef, AppError>> {
        ready(self.promoted(id, new_tier))
    }

    fn promoted(&self, id: &str, new_tier: MemoryTier) -> Result<EntryRef, AppError> {
        let entry = self.entry(id)?;
        {
            let mut held = entry.borrow_mut();
            // A persistent entry that is promoted into Ephemeral does not expire.
            if kept(&held, "tier").is_none() && held.state.tier == MemoryTier::Persistent {
                held.base.read_from.remove("persistentOrigin");
                held.state.persistent_origin = Some(true);
            }
            held.base.read_from.remove("tier");
            held.state.tier = new_tier.clone();
            let score = js_max(importance_score(&held), 0.7);
            held.base.read_from.remove("importanceScore");
            held.state.importance_score = score;
            let expires_at = self.ephemeral_expiry(&held, &new_tier);
            held.base.read_from.remove("expiresAt");
            held.state.expires_at = expires_at;
        }
        self.persist(&entry)?;
        log!(
            Debug,
            "[AgentDBMemory] Promoted entry",
            "id" => id,
            "newTier" => new_tier.as_str()
        );
        Ok(entry)
    }

    /// The expiry an entry gets on entering `tier`: only an Ephemeral entry that was never
    /// Persistent expires.
    fn ephemeral_expiry(&self, entry: &UnifiedMemoryEntry, tier: &MemoryTier) -> Option<f64> {
        if *tier != MemoryTier::Ephemeral || entry.state.persistent_origin == Some(true) {
            return None;
        }
        Some(sb_rt::date_now() + self.config().ephemeral_ttl_ms)
    }

    pub fn demote_entry(
        &self,
        id: &str,
        new_tier: MemoryTier,
    ) -> Ready<Result<EntryRef, AppError>> {
        ready(self.demoted(id, new_tier))
    }

    fn demoted(&self, id: &str, new_tier: MemoryTier) -> Result<EntryRef, AppError> {
        let entry = self.entry(id)?;
        {
            let mut held = entry.borrow_mut();
            held.base.read_from.remove("tier");
            held.state.tier = new_tier.clone();
            // Ephemeral gets a fresh expiry, every other tier has none.
            let expires_at = self.ephemeral_expiry(&held, &new_tier);
            held.base.read_from.remove("expiresAt");
            held.state.expires_at = expires_at;
        }
        self.persist(&entry)?;
        log!(
            Debug,
            "[AgentDBMemory] Demoted entry",
            "id" => id,
            "newTier" => new_tier.as_str()
        );
        Ok(entry)
    }

    /// Removes the Ephemeral entries whose time is over.
    pub async fn cleanup_expired(&self) -> Result<f64, AppError> {
        let now = get_now();
        let mut removed = 0.0;
        let entries = self.0.sqlite.entries.clone();
        let mut place = 0;

        loop {
            let next = entries.borrow().next_after(place);
            let Some((at, entry)) = next else { break };
            place = at;
            let (id, terms) = {
                let held = entry.borrow();
                let ephemeral =
                    kept(&held, "tier").is_none() && held.state.tier == MemoryTier::Ephemeral;
                let expired = match kept(&held, "expiresAt") {
                    Some(value) => truthy(value) && numeric(value) < now,
                    None => held
                        .state
                        .expires_at
                        .is_some_and(|at| at != 0.0 && at < now),
                };
                if !(ephemeral && expired) {
                    continue;
                }
                // The terms are read before the entry leaves the map.
                (held.base.id.clone(), terms_of(&held)?)
            };
            self.0.text_index.borrow_mut().remove_document(&terms);
            entries.borrow_mut().delete(&id);
            if let Some(store) = self.store() {
                let mutex = self.0.write_mutex.clone();
                let gone = vec![id.clone()];
                start(async move { mutex.with_lock(move || store.remove(gone)).await }).await?;
            }
            remove_persisted_entry(&self.0.sqlite, &id);
            removed += 1.0;
        }

        if removed > 0.0 {
            log!(
                Info,
                "[AgentDBMemory] Cleaned up expired entries",
                "removed" => removed
            );
        }
        Ok(removed)
    }
}

impl AgentDbTieringContext for AgentDbMemory {
    fn sqlite(&self) -> &AgentDbSqliteContext {
        &self.0.sqlite
    }

    fn config(&self) -> &UnifiedMemoryConfig {
        AgentDbMemory::config(self)
    }

    fn hnsw_store(&self) -> Option<Rc<dyn AgentStore>> {
        self.store()
    }

    fn write_mutex(&self) -> Rc<HnswWriteMutex> {
        self.0.write_mutex.clone()
    }

    fn decay_config(&self) -> Option<MemoryDecayConfig> {
        self.0.decay_config.borrow().clone()
    }

    fn text_index(&self) -> Rc<RefCell<TextIndex>> {
        self.0.text_index.clone()
    }

    fn promote_entry(
        &self,
        id: &str,
        new_tier: MemoryTier,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let outcome = self.promoted(id, new_tier).map(drop);
        Box::pin(ready(outcome))
    }

    fn demote_entry(
        &self,
        id: &str,
        new_tier: MemoryTier,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let outcome = self.demoted(id, new_tier).map(drop);
        Box::pin(ready(outcome))
    }

    fn enforce_tier_limits_override(
        &self,
        tier: MemoryTier,
    ) -> Option<LocalFuture<'static, Result<(), AppError>>> {
        Some(self.enforce_tier_limits(tier))
    }
}

impl AgentDbRetrievalContext for AgentDbMemory {
    fn config(&self) -> &UnifiedMemoryConfig {
        AgentDbMemory::config(self)
    }

    fn entries(&self) -> SharedEntries {
        self.0.sqlite.entries.clone()
    }

    fn hnsw_store(&self) -> Option<Rc<dyn AgentStore>> {
        self.store()
    }

    fn text_index(&self) -> Rc<RefCell<TextIndex>> {
        self.0.text_index.clone()
    }

    fn search_times(&self) -> &RefCell<Vec<f64>> {
        &self.0.search_times
    }

    fn persist_entry(&self, entry: &EntryRef) -> Result<(), AppError> {
        self.persist(entry)
    }

    fn on_query_vector_mismatch(&self, source: VectorSource, dimensions: f64) {
        AgentDbMemory::on_query_vector_mismatch(self, source, dimensions);
    }
}

impl AgentDbVectorContext for AgentDbMemory {
    fn sqlite(&self) -> &AgentDbSqliteContext {
        &self.0.sqlite
    }

    fn config(&self) -> &UnifiedMemoryConfig {
        AgentDbMemory::config(self)
    }

    fn hnsw_store(&self) -> Option<Rc<dyn MemoryVectorStore>> {
        self.store().map(as_vector_store)
    }

    fn set_hnsw_store(&self, store: Rc<dyn MemoryVectorStore>) {
        let made = self.0.made_store.borrow_mut().take();
        debug_assert!(
            made.as_ref()
                .is_some_and(|made| { std::ptr::addr_eq(Rc::as_ptr(made), Rc::as_ptr(&store)) })
        );
        *self.0.store.borrow_mut() = made;
    }

    fn write_mutex(&self) -> Rc<HnswWriteMutex> {
        self.0.write_mutex.clone()
    }

    fn rebuild_in_progress(&self) -> &Cell<bool> {
        &self.0.rebuild_in_progress
    }

    fn tiering_timer_active(&self) -> bool {
        self.0.tiering_timer.borrow().is_some()
    }

    fn tiering_params(&self) -> Option<TieringParams> {
        self.0.tiering_params.get()
    }

    fn start_auto_tiering(&self, params: TieringParams) {
        AgentDbMemory::start_auto_tiering(
            self,
            params.interval_ms,
            params.promotion_threshold,
            params.demotion_timeout_days,
        );
    }

    fn stop_auto_tiering(&self) {
        AgentDbMemory::stop_auto_tiering(self);
    }

    fn create_store(&self, path: String, config: Object) -> StoreFuture<Rc<dyn MemoryVectorStore>> {
        let this = self.clone();
        Box::pin(async move {
            let store = sb_retrieval::rag::hnsw::hnsw_vector_store::create_hnsw_vector_store(
                &path, &config,
            )
            .await?;
            let store: Rc<dyn AgentStore> = Rc::new(store);
            *this.0.made_store.borrow_mut() = Some(store.clone());
            Ok(as_vector_store(store))
        })
    }
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static ENFORCED: RefCell<Vec<MemoryTier>> = const { RefCell::new(Vec::new()) };
}

/// The tiers this thread's memories were asked to hold to their limits, since the last take.
#[cfg(any(test, feature = "test-hooks"))]
pub fn take_enforced_tiers() -> Vec<MemoryTier> {
    ENFORCED.take()
}

/// The private methods the original's tests call.
#[cfg(any(test, feature = "test-hooks"))]
impl AgentDbMemory {
    pub fn run_auto_tiering_sweep(
        &self,
        promotion_threshold: f64,
        demotion_timeout_days: f64,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.auto_tiering_sweep(promotion_threshold, demotion_timeout_days)
    }

    pub fn run_enforce_tier_limits(
        &self,
        tier: MemoryTier,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.enforce_tier_limits(tier)
    }

    pub fn tiering_timer_is_set(&self) -> bool {
        self.0.tiering_timer.borrow().is_some()
    }

    pub fn decay_timer_is_set(&self) -> bool {
        self.0.decay_timer.borrow().is_some()
    }
}
