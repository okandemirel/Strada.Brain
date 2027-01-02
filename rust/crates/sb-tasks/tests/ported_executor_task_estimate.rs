//! `src/tasks/background-executor.test.ts`: the case of a task that carries its own estimate.
#![allow(clippy::unwrap_used)]

mod executor_fakes;

use std::cell::RefCell;
use std::rc::Rc;

use executor_fakes::{Fake, advance, bare, virtual_run, with};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_contracts::AppError;
use sb_contracts::tasks::types::TaskStatus;
use sb_rt::AbortController;
use sb_tasks::tasks::background_executor::RunWallet;

/// `createReservingManager()`: what was reserved and released.
#[derive(Default)]
struct Reserving {
    reserved: RefCell<Vec<(f64, &'static str, Option<String>)>>,
    released: RefCell<Vec<String>>,
}

impl RunWallet for Reserving {
    fn can_reserve(&self) -> bool {
        true
    }
    fn reserve_if_affordable(
        &self,
        estimate: f64,
        source: BudgetSource,
        source_id: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        let source = if source == BudgetSource::Agent {
            "agent"
        } else {
            "other"
        };
        self.reserved
            .borrow_mut()
            .push((estimate, source, source_id.map(str::to_owned)));
        Ok(Some("res_1".to_owned()))
    }
    fn release(&self, reservation_id: &str) -> Result<(), AppError> {
        self.released.borrow_mut().push(reservation_id.to_owned());
        Ok(())
    }
    fn get_task_reservation_usd(&self) -> Result<f64, AppError> {
        Ok(0.5)
    }
    fn is_global_exceeded(&self, _: Option<&str>) -> Result<bool, AppError> {
        Ok(false)
    }
    fn can_spend(&self, _: f64, _: BudgetSource, _: Option<&str>) -> Result<bool, AppError> {
        Ok(true)
    }
    fn record_cost(&self, _: f64, _: BudgetSource, _: &CostMetadata) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn c_a_tasks_own_estimate_wins_over_the_configured_default_and_an_agent_task_reserves_on_the_agent()
{
    virtual_run(async {
        let row = with("task_res_est", |t| {
            t.status = TaskStatus::Pending;
            t.agent_id = Some("agent_9".to_owned());
            t.estimated_cost_usd = Some(1.5);
        });
        let executor = bare(Fake::new(vec![row.clone()]));
        let wallet = Rc::new(Reserving::default());
        executor.set_unified_budget_manager(wallet.clone());
        executor
            .enqueue(
                row,
                AbortController::new().signal().clone(),
                Rc::new(|_| Ok(())),
            )
            .unwrap();
        advance(100.0).await;
        assert_eq!(
            *wallet.reserved.borrow(),
            [(1.5, "agent", Some("agent_9".to_owned()))]
        );
        assert_eq!(*wallet.released.borrow(), ["res_1"]);
    });
}
