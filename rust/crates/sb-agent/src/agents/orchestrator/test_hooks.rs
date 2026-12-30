//! What a test puts in place of a method.

use std::rc::Rc;

use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::{AppError, LocalFuture};

/// What a test puts in place of a method, here or in the engine.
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
