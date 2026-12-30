//! The methods of the second half of `orchestrator.ts` (unit W8-AG2) that the first half calls.
//! Each panics until that unit ports it.

use std::rc::Rc;

use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::port::TrajectoryCredit;

use super::Orchestrator;

/// What a test puts in place of a method of the second half, or of the engine.
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Clone, Default)]
pub struct TestHooks {
    pub handle_message: Option<HandleMessageHook>,
    pub record_provider_usage: Option<super::engine_bridge::ProviderUsageHook>,
    pub record_execution_trace: Option<super::engine_bridge::ExecutionTraceHook>,
    pub record_phase_outcome: Option<super::engine_bridge::PhaseOutcomeHook>,
    pub record_auxiliary_usage: Option<super::engine_bridge::ProviderUsageHook>,
}

#[cfg(any(test, feature = "test-hooks"))]
pub type HandleMessageHook =
    Rc<dyn Fn(IncomingMessage) -> LocalFuture<'static, Result<(), AppError>>>;

fn not_ported(name: &str) -> ! {
    panic!("W8-AG2: Orchestrator.{name} is not ported yet")
}

impl Orchestrator {
    pub fn handle_message(
        self: &Rc<Self>,
        msg: IncomingMessage,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.handle_message.clone() {
            return hook(msg);
        }
        let _ = msg;
        not_ported("handleMessage")
    }

    pub(crate) fn record_in_run_trajectory_credit(
        &self,
        _credit: TrajectoryCredit,
    ) -> Result<(), AppError> {
        not_ported("recordInRunTrajectoryCredit")
    }
}
