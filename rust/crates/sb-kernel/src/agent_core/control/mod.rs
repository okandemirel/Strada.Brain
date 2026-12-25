//! `agent-core/control/index.ts`: the public surface of the control plane. Cancellation and the
//! clock are `sb-rt`'s, the budget's declarations `sb-contracts`'.

pub mod budget;
pub mod budget_scope;
pub mod capability_bindings;
pub mod capability_guard;
pub mod capability_registry;
pub mod control_plane;
pub mod failure_ledger;
pub mod iteration_health_core_adapter;
pub mod policy;
pub mod run_clock;
pub mod verdict_loop_action;

pub use sb_contracts::agent_core::control::budget::{Budget, BudgetSlice, ChildBudget, TokenUsage};
pub use sb_contracts::agent_core::control::run_clock::RunClockView;
pub use sb_rt::agent_core::control::clock::{Clock, FakeClock, SystemClock, TimerHandle};
pub use sb_rt::{CancelReason, CancelToken, Registration, ScopeLevel, TokenResource, VerdictCause};

pub use budget::*;
pub use capability_bindings::*;
pub use capability_guard::*;
pub use capability_registry::*;
pub use control_plane::*;
pub use failure_ledger::*;
pub use iteration_health_core_adapter::*;
pub use policy::*;
pub use run_clock::*;
pub use verdict_loop_action::*;
