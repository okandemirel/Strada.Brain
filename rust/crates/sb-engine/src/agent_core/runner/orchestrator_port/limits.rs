//! Iteration limits, epoch rollover and the live token budget.

use std::rc::Rc;

use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::{AppError, LocalFuture};

/// What runs on each change; a failure is the emitter's to handle.
pub type BudgetListener = Rc<dyn Fn() -> Result<(), AppError>>;

/// Ends a subscription; a port with nothing to subscribe to answers one that does nothing.
pub type Unsubscribe = Box<dyn FnOnce()>;

pub trait LimitPort {
    fn get_interactive_iteration_limit(&self) -> Result<f64, AppError>;
    fn get_background_epoch_iteration_limit(&self) -> Result<f64, AppError>;
    fn can_auto_continue_background_epoch(
        &self,
        completed_epoch_count: f64,
    ) -> Result<bool, AppError>;
    /// Off unless the run was asked to work to a finish line.
    fn can_auto_continue_interactive_epoch(
        &self,
        completed_epoch_count: f64,
    ) -> Result<bool, AppError>;

    /// The end-of-epoch side effects, once per boundary; `continued` says whether the next
    /// epoch starts. The outer error is a throw at the call, which no await comes before; a
    /// port whose side effects are synchronous answers a ready future.
    fn on_epoch_rollover(
        &self,
        continued: bool,
        epoch: f64,
        agent_state: AgentState,
    ) -> Result<LocalFuture<'static, Result<(), AppError>>, AppError>;

    fn get_live_interactive_token_budget(&self) -> Result<f64, AppError>;
    /// The live output-token cap with -1 read as infinity.
    fn get_live_output_token_cap(&self) -> Result<f64, AppError>;
    /// Shows the token-budget notice on the interactive budget stop.
    fn render_interactive_budget_exceeded(&self) -> LocalFuture<'static, Result<(), AppError>>;
    /// Calls `listener` on every runtime change of the budget config.
    fn on_budget_config_changed(&self, listener: BudgetListener) -> Result<Unsubscribe, AppError>;
}
