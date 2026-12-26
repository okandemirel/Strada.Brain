//! `agent-core/engine/phase-write-access.ts`: which phases may run a write, which calls of a
//! model turn run, and what a refused one is told.

use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_js::json::Value;

/// The phases in which a write may run.
pub const PHASES_ALLOWING_WRITES: [AgentPhase; 3] = [
    AgentPhase::Executing,
    AgentPhase::Complete,
    AgentPhase::Failed,
];

pub fn phase_allows_writes(phase: AgentPhase) -> bool {
    PHASES_ALLOWING_WRITES.contains(&phase)
}

/// The text a write called in `phase` gets in place of running.
pub fn phase_write_refusal(phase: AgentPhase) -> String {
    format!(
        "Write operations are not available while the agent is {}. Finish planning or reflecting first; writes run in the executing phase.",
        phase.as_str()
    )
}

/// The error result the model reads in place of the call's.
pub fn phase_write_refusal_result(tool_call_id: &Value, phase: AgentPhase) -> ToolResult {
    ToolResult {
        tool_call_id: tool_call_id.clone(),
        content: phase_write_refusal(phase).into(),
        is_error: Some(true),
        metadata: None,
    }
}

/// Whether a call of this tool made in this phase is refused.
pub type PhaseRefuses<'a> = dyn Fn(&str, AgentPhase) -> bool + 'a;

/// A model turn's calls, split once by the phase they were made in.
#[derive(Clone, Debug, PartialEq)]
pub struct PhaseCallSplit {
    /// Every call of the turn, in the model's order.
    pub as_made: Vec<ToolCall>,
    /// The calls that run.
    pub runnable: Vec<ToolCall>,
    /// The answer of each refused call. A `Map` by call id: one answer an id, at the place the
    /// id was first refused.
    pub refusals: Vec<ToolResult>,
}

impl PhaseCallSplit {
    /// `refusals.get`.
    pub fn refusal(&self, tool_call_id: &Value) -> Option<&ToolResult> {
        self.refusals
            .iter()
            .find(|r| r.tool_call_id == *tool_call_id)
    }
}

/// The one place the rule is decided.
pub fn split_calls_by_phase(
    calls: &[ToolCall],
    phase: AgentPhase,
    refuses: &PhaseRefuses<'_>,
) -> PhaseCallSplit {
    let mut split = PhaseCallSplit {
        as_made: calls.to_vec(),
        runnable: Vec::new(),
        refusals: Vec::new(),
    };
    for call in calls {
        if !refuses(&call.name, phase) {
            split.runnable.push(call.clone());
        } else if split.refusal(&call.id).is_none() {
            split
                .refusals
                .push(phase_write_refusal_result(&call.id, phase));
        }
    }
    split
}

/// A split in which every call runs.
pub fn all_calls_run(calls: &[ToolCall]) -> PhaseCallSplit {
    PhaseCallSplit {
        as_made: calls.to_vec(),
        runnable: calls.to_vec(),
        refusals: Vec::new(),
    }
}

/// The names that a call made now, in `phase`, would run.
pub fn tool_names_runnable_in(
    tool_names: &[String],
    phase: AgentPhase,
    refuses: &PhaseRefuses<'_>,
) -> Vec<String> {
    tool_names
        .iter()
        .filter(|name| !refuses(name, phase))
        .cloned()
        .collect()
}

/// The turn-context section of a phase that does not write; `None` in one that does.
pub fn build_phase_write_notice(phase: AgentPhase) -> Option<String> {
    if phase_allows_writes(phase) {
        return None;
    }
    let listed = format!(
        "The agent is {}. Your tool list is the same in every phase, but ",
        phase.as_str()
    );
    let lines = if phase == AgentPhase::Reflecting {
        [
            listed
                + "no tool called in this turn runs, a read or a write, and none is answered: writes run in the executing phase.",
            "This is a reflection turn: answer with your decision. A tool call made in it is not run."
                .to_owned(),
        ]
    } else {
        [
            listed
                + "a write tool called now does not run: it is answered with a refusal, and writes run in the executing phase.",
            "Read what you need with read-only tools, then answer with the plan.".to_owned(),
        ]
    };
    Some(format!("## Writes in this phase\n{}", lines.join("\n")))
}
