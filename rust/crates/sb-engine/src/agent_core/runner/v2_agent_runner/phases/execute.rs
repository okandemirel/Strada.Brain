//! The tool turn.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::EmittableEvent;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::supervisor::supervisor_types::ToolTraceRow;
use sb_kernel::agent_core::events::event_bus::AgentRunEventBus;
use sb_rt::agent_core::control::clock::Clock;
use sb_rt::start;

use super::super::waits::keep_alive_while;
use crate::agent_core::runner::orchestrator_port::{
    ExecuteToolCallsParams, OrchestratorPort, ToolTurnResult, ToolTurnRow,
};

/// Hands the whole tool turn to the port. The run stays the only writer of the state: it
/// applies the advanced state the port answers.
pub(in super::super) async fn execute_tools(
    port: Rc<dyn OrchestratorPort>,
    clock: Rc<dyn Clock>,
    params: ExecuteToolCallsParams,
    keepalive: Rc<dyn Fn()>,
) -> Result<ToolTurnResult, AppError> {
    let pending = start(port.execute_tool_calls(params));
    start(keep_alive_while(clock, pending, keepalive)).await
}

/// Each row of a turn into the run's tool sequence and its `tool.finished`. The rows are the
/// calls that ran: a write the phase refused has none.
pub(in super::super) fn finish_tools(
    trace: &[ToolTurnRow],
    tool_trace: &mut Vec<ToolTraceRow>,
    touched_files: &mut Vec<String>,
    bus: &dyn AgentRunEventBus,
) {
    for row in trace {
        tool_trace.push(row.row.clone());
        for file in row.touched_files.iter().flatten() {
            if !touched_files.contains(file) {
                touched_files.push(file.clone());
            }
        }
        bus.emit(EmittableEvent::ToolFinished {
            tool_name: row.row.tool_name.clone(),
            tool_call_id: row.row.tool_call_id.clone(),
            success: row.row.success,
            error_category: row.error_category.clone(),
            touched_files: row.touched_files.clone(),
        });
    }
}

/// The phase move after a tool turn whose port answered no state.
pub(in super::super) fn advance_after_tools(state: AgentState) -> AgentState {
    if state.phase == AgentPhase::Executing {
        return AgentState {
            phase: AgentPhase::Reflecting,
            iteration: state.iteration + 1.0,
            ..state
        };
    }
    state
}
