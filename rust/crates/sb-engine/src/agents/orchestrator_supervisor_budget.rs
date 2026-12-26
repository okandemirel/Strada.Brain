//! `agents/orchestrator-supervisor-budget.ts`: a supervisor run's Budget, and the scope its own
//! calls are debited in.
//!
//! The supervisor runs before any run is open, so there is no run budget to carve its nodes
//! from: they share the global headroom other in-flight work has not reserved. Only cost is
//! shared; the output-token cap stays per node run. Each node's run opens its own scope on its
//! slice, so nothing is counted twice.

use std::cell::OnceCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::control::budget::Budget;
use sb_kernel::agent_core::control::budget::create_budget;
use sb_kernel::agent_core::control::budget_scope::with_run_budget;

use crate::agent_core::engine::budget::{BudgetManagerSource, resolve_unreserved_cost_cap_usd};

/// One supervisor admission's Budget, opened on first use.
pub struct SupervisorRunBudget {
    unified_budget_manager: BudgetManagerSource,
    budget: OnceCell<Rc<dyn Budget>>,
}

impl SupervisorRunBudget {
    /// Every call `work` makes spends this budget. An async `work` is started inside it
    /// (`sb_rt::start`), which carries the scope along its chain.
    pub fn within<T>(&self, work: impl FnOnce(Rc<dyn Budget>) -> T) -> Result<T, AppError> {
        let budget = match self.budget.get() {
            Some(budget) => budget.clone(),
            None => {
                let cap = resolve_unreserved_cost_cap_usd(&self.unified_budget_manager)?;
                self.budget
                    .get_or_init(|| create_budget(f64::INFINITY, cap, None))
                    .clone()
            }
        };
        Ok(with_run_budget(Some(budget.clone()), || work(budget)))
    }
}

pub fn supervisor_run_budget(unified_budget_manager: BudgetManagerSource) -> SupervisorRunBudget {
    SupervisorRunBudget {
        unified_budget_manager,
        budget: OnceCell::new(),
    }
}
