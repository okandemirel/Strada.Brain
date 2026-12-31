//! `orchestrator-dispose.test.ts` (ORC-11).

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod ag2_turns_support;

use std::rc::Rc;

use ag2_turns_support::*;
use sb_agent::agents::orchestrator::Orchestrator;
use sb_budget::budget::budget_config_store::BudgetConfigStorage;
use sb_budget::budget::events::{BudgetEvent, BudgetEventBus};
use sb_budget::budget::ledger::{BudgetEntry, BudgetStorage, DailyHistoryRow, StorageCapabilities};
use sb_budget::budget::owner::{BudgetProcessOptions, OwnerRow};
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_contracts::AppError;
use sb_js::json::Object;
use sb_replay::TempDir;

const UPDATED: &str =
    "Budget config updated — orchestrator will read fresh interactive token budget";

fn build(project: &TempDir) -> Rc<Orchestrator> {
    let model = Model::new(queued(Vec::new(), None));
    let channel: Rc<Chan> = Rc::default();
    Orchestrator::new(options(&model, Vec::new(), &channel, &project.path())).unwrap()
}

/// Storage for a configuration nobody reads back.
struct Stored;

impl BudgetConfigStorage for Stored {
    fn set_budget_config(&self, _: &str, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn get_all_budget_config(&self) -> Result<Object, AppError> {
        Ok(Object::new())
    }
}

impl BudgetStorage for Stored {
    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities::default()
    }
    fn budget_transaction(
        &self,
        work: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        work()
    }
    fn sum_budget_since(&self, _: f64) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn sum_budget_by_source(&self, _: f64) -> Result<Object, AppError> {
        Ok(Object::new())
    }
    fn insert_budget_entry(&self, _: BudgetEntry) -> Result<(), AppError> {
        Ok(())
    }
    fn insert_budget_entry_with_source(&self, _: BudgetEntry) -> Result<(), AppError> {
        Ok(())
    }
    fn sum_budget_for_source(&self, _: &str, _: f64) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn sum_budget_since_for_agent(&self, _: f64, _: &str) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn get_daily_history(&self, _: f64) -> Result<Vec<DailyHistoryRow>, AppError> {
        Ok(Vec::new())
    }
    fn upsert_budget_reservation(&self, _: ReservationRow) -> Result<(), AppError> {
        Ok(())
    }
    fn charge_budget_reservation(&self, _: &str, _: f64, _: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn delete_budget_reservation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn reconcile_budget_reservation(&self, _: &str, _: f64) -> Result<bool, AppError> {
        Ok(false)
    }
    fn list_budget_reservations(&self) -> Result<Vec<ReservationRow>, AppError> {
        Ok(Vec::new())
    }
    fn touch_budget_owner(&self, _: f64, _: &str, _: f64, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn list_budget_owners(&self) -> Result<Vec<OwnerRow>, AppError> {
        Ok(Vec::new())
    }
    fn prune_budget_owners(&self, _: f64) -> Result<(), AppError> {
        Ok(())
    }
}

struct Quiet;

impl BudgetEventBus for Quiet {
    fn emit(&self, _: BudgetEvent) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn constructing_and_disposing_50_orchestrators_leaves_the_timer_count_at_its_baseline() {
    run(async {
        let project = TempDir::new().unwrap();
        let armed = sb_rt::set_timeout(60_000.0, || {});
        let baseline = sb_rt::pending_timer_count();
        assert!(baseline >= 1, "the count sees an armed timer");
        let mut settled = Vec::new();
        for _ in 0..50 {
            settled.push(build(&project).dispose());
        }
        assert_eq!(sb_rt::pending_timer_count(), baseline);
        for writes in settled {
            writes.await;
        }
        armed.clear();
    });
}

/// The listener logs each update it is told of, which is what stands for the spy.
#[test]
fn detaches_the_budget_config_listener() {
    run(async {
        let project = TempDir::new().unwrap();
        let manager = Rc::new(UnifiedBudgetManager::new(
            Rc::new(Stored),
            Rc::new(Quiet),
            Some(Rc::new(|_: &str| None)),
            BudgetProcessOptions::default(),
        ));
        let orch = build(&project);
        orch.set_unified_budget_manager(manager.clone());
        manager.update_config(&Default::default()).unwrap();
        assert_eq!(logged(UPDATED).len(), 1);
        orch.dispose().await;
        manager.update_config(&Default::default()).unwrap();
        assert_eq!(logged(UPDATED).len(), 1);
    });
}
