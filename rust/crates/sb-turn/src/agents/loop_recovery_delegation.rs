//! `agents/loop-recovery-delegation.ts`: the loop recovery's choice of a delegate.
//!
//! The recovery runs the delegate itself, through the tool-call gate and with the state it was
//! handed, so it chooses only among the tools the gate runs in that state's phase.

use sb_contracts::agents::agent_state::AgentPhase;
use sb_kernel::agent_core::engine::phase_write_access::{PhaseRefuses, tool_names_runnable_in};

/// The names of `tool_names` the recovery may delegate to in `phase`: those the gate runs there.
pub fn delegation_candidates_in(
    tool_names: Option<&[String]>,
    phase: AgentPhase,
    refuses: &PhaseRefuses<'_>,
) -> Option<Vec<String>> {
    tool_names.map(|names| tool_names_runnable_in(names, phase, refuses))
}

pub fn select_loop_recovery_delegation_tool(
    available_tool_names: Option<&[String]>,
    touched_files: &[String],
) -> Option<&'static str> {
    let names = available_tool_names.filter(|names| !names.is_empty())?;
    let has = |name: &str| names.iter().any(|n| n == name);
    if !touched_files.is_empty() && has("delegate_code_review") {
        return Some("delegate_code_review");
    }
    if has("delegate_analysis") {
        return Some("delegate_analysis");
    }
    if has("delegate_code_review") {
        return Some("delegate_code_review");
    }
    None
}
