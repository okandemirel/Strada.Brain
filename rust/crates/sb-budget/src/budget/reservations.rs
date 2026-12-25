//! In-process reservations and their durable rows.

use sb_js::json::{Object, Value};
use sb_js::number::to_fixed;
use sb_log::get_logger_safe;
use sb_log::logger::{Meta, MetaValue, error_value};
use sb_rt::date_now;

use super::budget_types::BudgetSource;
use super::owner::random_uuid;
use super::unified_budget_manager::{BudgetError, UnifiedBudgetManager};

/// Registrations nobody has refreshed for this long are dropped.
const OWNER_REGISTRY_RETENTION_MS: f64 = 30.0 * 24.0 * 60.0 * 60.0 * 1000.0;

/// An in-flight commitment against the wallet that has not been recorded yet.
#[derive(Clone, Debug)]
pub(super) struct WalletReservation {
    pub source: BudgetSource,
    pub source_id: Option<String>,
    pub estimate_usd: f64,
    /// Real cost already recorded against this reservation (shrinks it).
    pub charged_usd: f64,
    pub last_activity_at: Option<f64>,
    pub created_at: f64,
}

/// One durable reservation row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReservationRow {
    pub id: String,
    pub source: String,
    pub source_id: Option<String>,
    pub estimate_usd: f64,
    pub charged_usd: f64,
    pub owner_pid: f64,
    pub owner_generation: Option<String>,
    pub owner_host: Option<String>,
    pub created_at: f64,
    pub claim_seq: Option<f64>,
    pub last_activity_at: Option<f64>,
    pub reconciled_at: Option<f64>,
}

/// The filter of `outstandingUsd`.
#[derive(Clone, Copy, Debug, Default)]
pub struct OutstandingFilter<'a> {
    pub source: Option<BudgetSource>,
    pub source_id: Option<&'a str>,
    pub ignore_reservation_id: Option<&'a str>,
    pub since: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReservationReconciliation {
    /// Newly recovered reservations whose owner generation could not be verified alive.
    pub orphans: usize,
    /// Always zero, since recovery cannot establish provider spend.
    pub booked_usd: f64,
    /// Uncertain remainder retained as an estimate.
    pub estimated_usd: Option<f64>,
}

/// `Math.max(0, n)`.
pub(super) fn at_least_zero(n: f64) -> f64 {
    if n.is_nan() || n > 0.0 { n } else { 0.0 }
}

impl UnifiedBudgetManager {
    /// Reserve a pessimistic estimate for work about to start. The caller releases the id on
    /// every exit. A non-positive estimate reserves nothing but still returns an id.
    pub fn reserve(
        &self,
        estimate_usd: f64,
        source: BudgetSource,
        source_id: Option<&str>,
    ) -> Result<String, BudgetError> {
        let id = random_uuid();
        let created_at = date_now();
        let amount = if estimate_usd.is_finite() && estimate_usd > 0.0 {
            estimate_usd
        } else {
            0.0
        };
        let reservation = WalletReservation {
            source,
            source_id: source_id.filter(|s| !s.is_empty()).map(str::to_owned),
            estimate_usd: amount,
            charged_usd: 0.0,
            last_activity_at: None,
            created_at,
        };
        // The liability is written before the work is dispatched.
        if !self.storage.capabilities().upsert {
            return Err(BudgetError::ReservationsUnavailable);
        }
        // Register as a live owner before the row exists.
        self.heartbeat();
        self.storage.upsert_budget_reservation(ReservationRow {
            id: id.clone(),
            source: source.as_str().to_owned(),
            source_id: source_id.map(str::to_owned),
            estimate_usd: amount,
            charged_usd: 0.0,
            owner_pid: self.identity.pid,
            owner_generation: Some(self.identity.generation.clone()),
            owner_host: Some(self.this_host()),
            created_at,
            claim_seq: None,
            last_activity_at: None,
            reconciled_at: None,
        })?;
        self.reservations
            .borrow_mut()
            .insert(id.clone(), reservation);
        Ok(id)
    }

    /// Drop a reservation without charging anything. Idempotent.
    pub fn release(&self, reservation_id: &str) {
        self.reservations.borrow_mut().remove(reservation_id);
        self.persist(
            || {
                if self.storage.capabilities().delete {
                    self.storage.delete_budget_reservation(reservation_id)?;
                }
                Ok(())
            },
            "release",
        );
    }

    /// The durable rows, or the local ones where the storage cannot list them.
    pub(super) fn rows(&self) -> Result<Vec<ReservationRow>, BudgetError> {
        if self.storage.capabilities().list {
            return Ok(self.storage.list_budget_reservations()?);
        }
        Ok(self
            .reservations
            .borrow()
            .iter()
            .map(|(id, r)| ReservationRow {
                id: id.clone(),
                source: r.source.as_str().to_owned(),
                source_id: r.source_id.clone(),
                estimate_usd: r.estimate_usd,
                charged_usd: r.charged_usd,
                created_at: r.created_at,
                last_activity_at: r.last_activity_at,
                ..ReservationRow::default()
            })
            .collect())
    }

    /// Total still reserved across in-flight work, optionally narrowed.
    pub fn outstanding_usd(&self, filter: OutstandingFilter<'_>) -> Result<f64, BudgetError> {
        let source_id = filter.source_id.filter(|s| !s.is_empty());
        let mut outstanding = 0.0;
        for row in self.rows()? {
            if filter.ignore_reservation_id == Some(row.id.as_str())
                || filter.source.is_some_and(|s| row.source != s.as_str())
                || source_id.is_some_and(|s| row.source_id.as_deref() != Some(s))
            {
                continue;
            }
            // A reconciled liability belongs to the window it arose in.
            if let Some(since) = filter.since
                && row.reconciled_at.is_some()
                && row.last_activity_at.unwrap_or(row.created_at) < since
            {
                continue;
            }
            outstanding += at_least_zero(row.estimate_usd - row.charged_usd);
        }
        Ok(outstanding)
    }

    /// Check and reserve in one step, or refuse.
    pub fn reserve_if_affordable(
        &self,
        estimate_usd: f64,
        source: BudgetSource,
        source_id: Option<&str>,
    ) -> Option<String> {
        let caps = self.storage.capabilities();
        if !(caps.transaction && caps.upsert && caps.list && caps.charge && caps.reconcile) {
            return None;
        }
        let mut pending_id = None;
        let admitted = self.reconcile_orphaned_reservations().and_then(|_| {
            self.transaction(|| {
                if !self.can_spend(estimate_usd, source, source_id, Default::default())? {
                    return Ok(None);
                }
                let id = self.reserve(estimate_usd, source, source_id)?;
                pending_id = Some(id.clone());
                Ok(Some(id))
            })
        });
        match admitted {
            Ok(id) => id,
            Err(error) => {
                if let Some(id) = pending_id {
                    self.reservations.borrow_mut().remove(&id);
                }
                let thrown = error.thrown();
                let mut meta = Meta::new();
                meta.insert(
                    "error",
                    error_value(
                        thrown.name,
                        thrown.message,
                        None,
                        thrown.code.map(MetaValue::from),
                        None,
                    ),
                );
                let _ =
                    get_logger_safe().warn("Budget admission could not be persisted", Some(meta));
                None
            }
        }
    }

    /// Number of reservations currently held.
    pub fn reservation_count(&self) -> usize {
        self.reservations.borrow().len()
    }

    /// Atomically mark unverified/dead owner remainders as estimates.
    pub fn reconcile_orphaned_reservations(
        &self,
    ) -> Result<ReservationReconciliation, BudgetError> {
        let none = ReservationReconciliation {
            orphans: 0,
            booked_usd: 0.0,
            estimated_usd: None,
        };
        if !self.storage.capabilities().list {
            return Ok(none);
        }
        let rows = self.storage.list_budget_reservations()?;
        if rows.is_empty() {
            return Ok(none);
        }
        // Claim this pid for this incarnation first.
        self.heartbeat();
        self.persist(
            || {
                if self.storage.capabilities().prune_owners {
                    self.storage
                        .prune_budget_owners(date_now() - OWNER_REGISTRY_RETENTION_MS)?;
                }
                Ok(())
            },
            "prune owners",
        );
        let registry = self.owner_registry()?;
        let mut orphans = 0;
        let mut estimated_usd = 0.0;
        for candidate in &rows {
            if candidate.reconciled_at.is_some() {
                continue;
            }
            // Only proven death releases someone else's liability.
            if !self.is_reclaimable(candidate, &registry) {
                continue;
            }
            let recovered = self.transaction(|| {
                let found = self
                    .storage
                    .list_budget_reservations()?
                    .into_iter()
                    .find(|r| r.id == candidate.id);
                let Some(row) = found else { return Ok(None) };
                if row.owner_pid != candidate.owner_pid
                    || row.owner_generation != candidate.owner_generation
                    || row.reconciled_at.is_some()
                    || !self.storage.capabilities().reconcile
                    || !self
                        .storage
                        .reconcile_budget_reservation(&row.id, date_now())?
                {
                    return Ok(None);
                }
                Ok(Some(at_least_zero(row.estimate_usd - row.charged_usd)))
            })?;
            if let Some(unbilled) = recovered {
                orphans += 1;
                estimated_usd += unbilled;
            }
        }
        if orphans > 0 {
            let rounded = to_fixed(estimated_usd, 4)
                .map_or(estimated_usd, |text| sb_js::number::to_number(&text));
            let mut details = Object::new();
            details.insert("orphans", Value::Number(orphans as f64));
            details.insert("estimatedUsd", Value::Number(rounded));
            let meta: Meta = details
                .iter()
                .map(|(k, v)| (k.clone(), MetaValue::from(v.clone())))
                .collect();
            let _ = get_logger_safe().warn(
                "Retained orphaned reservation remainders as uncertain estimates",
                Some(meta),
            );
        }
        Ok(ReservationReconciliation {
            orphans,
            booked_usd: 0.0,
            estimated_usd: (orphans > 0).then_some(estimated_usd),
        })
    }
}
