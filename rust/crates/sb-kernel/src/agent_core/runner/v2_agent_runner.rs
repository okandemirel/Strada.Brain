//! The control-plane declarations of `agent-core/runner/v2-agent-runner.ts`.

use std::rc::Rc;

use sb_contracts::agent_core::control::budget::{Budget, ChildBudget};
use sb_contracts::agent_core::control::run_clock::RunClockView;

use super::agent_runner::IOStrategy;
use crate::agent_core::control::failure_ledger::FailureLedger;
use crate::agent_core::control::policy::RunMode;
use crate::agent_core::control::run_clock::RunClock;
use crate::agent_core::events::event_bus::AgentRunEventBus;

pub struct OpenRunResult {
    pub clock: Rc<dyn RunClock>,
    pub ledger: Rc<dyn FailureLedger>,
    pub budget: Rc<dyn Budget>,
}

pub trait ControlPlane {
    /// With a parent's clock view and a child budget, a delegated child opens inside both.
    fn open_run(
        &self,
        mode: RunMode,
        parent_clock_view: Option<Rc<dyn RunClockView>>,
        child_budget: Option<ChildBudget>,
    ) -> OpenRunResult;

    fn open_bus(
        &self,
        run_id: &str,
        io: Rc<dyn IOStrategy>,
        parent_run_id: Option<&str>,
    ) -> Rc<dyn AgentRunEventBus>;
}
