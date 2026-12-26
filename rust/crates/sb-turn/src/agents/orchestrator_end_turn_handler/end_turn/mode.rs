//! Where the end-turn and reflection routes differ while running the same completion.

use sb_contracts::agent_core::routing::routing_types::ExecutionPhase;
use sb_contracts::agents::agent_state::AgentState;

use crate::agents::orchestrator_phase_telemetry::to_execution_phase;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionMode {
    /// A reflecting turn's completion: it moves the state on, writes the journal on a replan and
    /// records the phase "reflecting".
    Reflection,
    /// A final response outside reflection: it records the state's own phase.
    EndTurn {
        /// `daemonMode ?? false`.
        daemon_mode: bool,
    },
}

impl CompletionMode {
    pub fn phase(self, state: &AgentState) -> ExecutionPhase {
        match self {
            Self::Reflection => ExecutionPhase::Reflecting,
            Self::EndTurn { .. } => to_execution_phase(state.phase),
        }
    }

    pub fn is_reflection(self) -> bool {
        self == Self::Reflection
    }

    /// Loop recovery runs in daemon mode: always for reflection.
    pub fn daemon_mode(self) -> bool {
        match self {
            Self::Reflection => true,
            Self::EndTurn { daemon_mode } => daemon_mode,
        }
    }
}
