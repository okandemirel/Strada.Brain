//! `agent-core/control/control-plane.ts`: the control plane the runner reads the clock, the
//! ledger, the budget and the event bus through.

use std::rc::Rc;

use sb_contracts::agent_core::control::budget::ChildBudget;
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agent_core::events::agent_event::{AgentEvent, ProgressInput};
use sb_contracts::core::event_bus::LearningEvent;
use sb_rt::Emit;
use sb_rt::agent_core::control::clock::Clock;

use super::budget::create_budget;
use super::failure_ledger::{HealthCore, create_failure_ledger};
use super::policy::{PolicySeed, RunBudgetPolicy, RunMode, resolve_run_budget_policy};
use super::run_clock::open_run_clock;
use crate::agent_core::events::bounded_sink::{BoundedSinkOptions, Flushed, create_bounded_sink};
use crate::agent_core::events::event_bus::{
    AgentRunEventBus, AgentRunEventBusOptions, create_agent_run_event_bus,
};
use crate::agent_core::events::learning_bridge::create_learning_bridge_sink;
use crate::agent_core::runner::agent_runner::IOStrategy;
use crate::agent_core::runner::v2_agent_runner::{ControlPlane, OpenRunResult};
use crate::math::js_min;

/// What the assembler takes once for every run it opens.
pub struct ControlPlaneDeps {
    /// The time source of the run's timers and of the event stamps.
    pub clock: Rc<dyn Clock>,
    pub seed: PolicySeed,
    /// A fresh health core for each run, so that failures do not carry over.
    pub create_health_core: Box<dyn Fn() -> Rc<dyn HealthCore>>,
    /// The process's learning emitter; with it a run's bus feeds learning.
    pub learning: Option<Rc<dyn Emit<LearningEvent>>>,
    /// Ring capacity of the bus, if not its default.
    pub ring_capacity: Option<f64>,
}

struct Assembled(ControlPlaneDeps);

impl ControlPlane for Assembled {
    fn open_run(
        &self,
        mode: RunMode,
        parent_clock_view: Option<Rc<dyn RunClockView>>,
        child_budget: Option<ChildBudget>,
    ) -> OpenRunResult {
        let deps = &self.0;
        // The warnings are the caller's to log: it resolves the same policy.
        let policy = resolve_run_budget_policy(mode, &deps.seed).policy;
        let health = (deps.create_health_core)();
        // A delegated child never outlives its parent's task ceiling, and gates on its slice.
        let task_hard_ms = match &parent_clock_view {
            Some(parent) => js_min(policy.task_hard_ms, parent.remaining_task_ms()),
            None => policy.task_hard_ms,
        };
        let clock = open_run_clock(
            deps.clock.clone(),
            &RunBudgetPolicy {
                task_hard_ms,
                ..policy
            },
        );
        let ledger = create_failure_ledger(health);
        let budget = match child_budget {
            Some(child) => create_budget(
                js_min(policy.output_token_cap, child.slice.output_tokens),
                js_min(policy.cost_cap_usd, child.slice.cost_usd),
                Some(child.parent),
            ),
            None => create_budget(policy.output_token_cap, policy.cost_cap_usd, None),
        };
        OpenRunResult {
            clock,
            ledger,
            budget,
        }
    }

    fn open_bus(
        &self,
        run_id: &str,
        io: Rc<dyn IOStrategy>,
        parent_run_id: Option<&str>,
    ) -> Rc<dyn AgentRunEventBus> {
        let deps = &self.0;
        let bus = create_agent_run_event_bus(AgentRunEventBusOptions {
            run_id: run_id.to_owned(),
            parent_run_id: parent_run_id.map(str::to_owned),
            clock: deps.clock.clone(),
            ring_capacity: deps.ring_capacity,
        });
        // The progress sink is handed the events as they are, behind a bounded sink so that a
        // slow channel never blocks `emit`.
        let io_sink = create_bounded_sink(BoundedSinkOptions {
            id: "io".to_owned(),
            flush: Box::new(move |batch: &[Rc<AgentEvent>]| {
                for event in batch {
                    io.on_event(ProgressInput::Event(Box::new(AgentEvent::clone(event))))?;
                }
                Ok(Flushed::Done)
            }),
            max_queue: None,
        });
        // The bus outlives no sink: nothing unsubscribes these two.
        let _ = bus.add_sink(io_sink);
        if let Some(learning) = &deps.learning {
            let _ = bus.add_sink(create_learning_bridge_sink(run_id, learning.clone()));
        }
        bus
    }
}

pub fn create_control_plane(deps: ControlPlaneDeps) -> Rc<dyn ControlPlane> {
    Rc::new(Assembled(deps))
}
