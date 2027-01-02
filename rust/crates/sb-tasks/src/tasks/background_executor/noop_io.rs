//! The IO of a background or worker run: events become progress, and nothing is delivered.

use sb_contracts::agent_core::events::agent_event::{ProgressInput, agent_event_to_task_progress};
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::tasks::orchestrator_contract::ProgressSink;
use sb_engine::agent_core::runner::agent_runner::{IOStrategy, RunnerMode};
use sb_js::JsString;
use sb_rt::{AbortSignal, Thrown};

pub(super) struct NoopIo {
    pub(super) mode: RunnerMode,
    pub(super) on_progress: ProgressSink,
    pub(super) signal: AbortSignal,
}

impl IOStrategy for NoopIo {
    fn mode(&self) -> RunnerMode {
        self.mode
    }
    fn on_event(&self, event: ProgressInput) -> Result<(), Thrown> {
        (self.on_progress)(agent_event_to_task_progress(event))
            .map_err(|error| Thrown(error.message))
    }
    // Background and worker runs never deliver to a channel: the result carries the text.
    fn deliver_final(&self, _text: &JsString, _state: &AgentState) -> Result<(), Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.signal.clone()
    }
}
