//! `agent-core/control/policy.ts`: the run's time and resource limits, resolved once from the
//! configuration seed and the mode.

use sb_js::number::number_to_string;

use crate::math::js_min;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunMode {
    Interactive,
    Background,
    SupervisorNode,
    Delegate,
}

impl RunMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Interactive => "interactive",
            Self::Background => "background",
            Self::SupervisorNode => "supervisor-node",
            Self::Delegate => "delegate",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunBudgetPolicy {
    pub mode: RunMode,
    /// Absolute task wall-clock ceiling (infinite = none), never re-armed.
    pub task_hard_ms: f64,
    /// Ceiling on the total silent time across all calls of the task.
    pub task_inactivity_ms: f64,
    /// Per-call wait for the first token.
    pub call_first_response_ms: f64,
    /// Per-call gap between tokens.
    pub call_stall_ms: f64,
    /// Per-call absolute wall-clock ceiling.
    pub call_hard_ms: f64,
    pub output_token_cap: f64,
    pub cost_cap_usd: f64,
}

/// The configuration's defaults, handed in by the caller.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PolicySeed {
    pub stream_initial_timeout_ms: f64,
    pub stream_stall_timeout_ms: f64,
    pub provider_first_response_ms: f64,
    pub task_inactivity_ms: f64,
    pub min_inactivity_over_stream_ratio: f64,
    pub output_token_cap: f64,
    pub cost_cap_usd: f64,
    pub task_hard_ms: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PolicyResolution {
    pub policy: RunBudgetPolicy,
    /// Clamp warnings for the caller to log.
    pub warnings: Vec<String>,
}

/// How many maximally silent calls a run may accumulate before it is inactive.
pub const MIN_INACTIVITY_OVER_FIRST_RESPONSE_CALLS: f64 = 3.0;

/// The policy of a run in `mode`. A seed that breaks the ordering of the deadlines is clamped,
/// with a warning.
pub fn resolve_run_budget_policy(mode: RunMode, seed: &PolicySeed) -> PolicyResolution {
    let n = number_to_string;
    let mut warnings = Vec::new();

    let call_hard_ms = seed.stream_initial_timeout_ms;
    let call_first_response_ms = js_min(seed.provider_first_response_ms, call_hard_ms);
    let mut call_stall_ms = seed.stream_stall_timeout_ms;
    if call_stall_ms > call_hard_ms {
        warnings.push(format!(
            "streamStallTimeoutMs ({}ms) > callHardMs ({}ms); clamped to {}ms so the stall window never outlives the call's hard ceiling.",
            n(call_stall_ms),
            n(call_hard_ms),
            n(call_hard_ms)
        ));
        call_stall_ms = call_hard_ms;
    }

    let floor = seed.min_inactivity_over_stream_ratio * call_stall_ms;
    let mut task_inactivity_ms = seed.task_inactivity_ms;
    if task_inactivity_ms < floor {
        warnings.push(format!(
            "taskInactivityMs ({}ms) < {}×callStallMs ({}ms); clamped to {}ms so the task silence ceiling never trips before a single call's stall window.",
            n(task_inactivity_ms),
            n(seed.min_inactivity_over_stream_ratio),
            n(floor),
            n(floor)
        ));
        task_inactivity_ms = floor;
    }
    // A call may be silent for at most its hard ceiling; a task ceiling under a few such calls
    // stops a provider that is slow but answering.
    let first_response_floor = MIN_INACTIVITY_OVER_FIRST_RESPONSE_CALLS * call_hard_ms;
    if task_inactivity_ms < first_response_floor {
        warnings.push(format!(
            "taskInactivityMs ({}ms) < {}×callHardMs ({}ms); raised to {}ms so a slow-but-answering provider is not read as an inactive task.",
            n(task_inactivity_ms),
            n(MIN_INACTIVITY_OVER_FIRST_RESPONSE_CALLS),
            n(first_response_floor),
            n(first_response_floor)
        ));
        task_inactivity_ms = first_response_floor;
    }

    PolicyResolution {
        policy: RunBudgetPolicy {
            mode,
            task_hard_ms: seed.task_hard_ms.unwrap_or(f64::INFINITY),
            task_inactivity_ms,
            call_first_response_ms,
            call_stall_ms,
            call_hard_ms,
            // The seed's token cap is the interactive task budget; other modes are bounded by
            // cost, their iteration limits and the loop guard.
            output_token_cap: if mode == RunMode::Interactive {
                seed.output_token_cap
            } else {
                f64::INFINITY
            },
            cost_cap_usd: seed.cost_cap_usd,
        },
        warnings,
    }
}
