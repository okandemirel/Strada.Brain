//! `dashboard/server-settings-routes.test.ts`, "maps an updateConfig failure to 400": the
//! update itself fails, at the write. W10-WEB3's case of the same name fails the read of the
//! config that follows an empty update.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_routes_support;

use std::cell::Cell;
use std::rc::Rc;

use sb_budget::budget::budget_config_store::BudgetConfigStorage;
use sb_budget::budget::events::{BudgetEvent, BudgetEventBus};
use sb_budget::budget::owner::OwnerRow;
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::{
    BudgetEntry, BudgetProcessOptions, BudgetStorage, DailyHistoryRow, StorageCapabilities,
    UnifiedBudgetManager,
};
use sb_contracts::AppError;
use sb_js::json::Object;
use sb_web::dashboard::server_settings_routes::handle_settings_routes;
use serde_json::json;
use w10_web3_routes_support::*;

/// A budget storage that refuses every config write and counts the reads of the config.
#[derive(Default)]
struct ReadOnly {
    config_reads: Cell<usize>,
}

impl BudgetConfigStorage for ReadOnly {
    fn set_budget_config(&self, _: &str, _: &str) -> Result<(), AppError> {
        Err(AppError::new("invalid config"))
    }
    fn get_all_budget_config(&self) -> Result<Object, AppError> {
        self.config_reads.set(self.config_reads.get() + 1);
        Ok(Object::new())
    }
}

impl BudgetStorage for ReadOnly {
    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities::default()
    }
    fn budget_transaction(
        &self,
        work: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        work()
    }
    fn insert_budget_entry(&self, _: BudgetEntry) -> Result<(), AppError> {
        Ok(())
    }
    fn insert_budget_entry_with_source(&self, _: BudgetEntry) -> Result<(), AppError> {
        Ok(())
    }
    fn sum_budget_since(&self, _: f64) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn sum_budget_by_source(&self, _: f64) -> Result<Object, AppError> {
        Ok(Object::new())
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

struct Silent;

impl BudgetEventBus for Silent {
    fn emit(&self, _: BudgetEvent) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn an_update_config_failure_is_400_and_the_config_is_not_echoed() {
    run(async {
        let storage = Rc::new(ReadOnly::default());
        let manager = Rc::new(UnifiedBudgetManager::new(
            storage.clone(),
            Rc::new(Silent),
            Some(Rc::new(|_| None)),
            BudgetProcessOptions::default(),
        ));
        let mut ctx = context();
        ctx.unified_budget_manager = Some(manager);
        let routes = Routes::new(handle_settings_routes, ctx);
        let before = storage.config_reads.get();
        let answer = routes
            .post("/api/budget/config", &json!({"dailyLimitUsd": 25}))
            .await;
        assert_eq!(answer.status, 400);
        assert_eq!(answer.json(), json!({"error": "invalid config"}));
        assert_eq!(storage.config_reads.get(), before);
    });
}
