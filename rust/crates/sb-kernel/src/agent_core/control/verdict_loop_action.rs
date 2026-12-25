//! `agent-core/control/verdict-loop-action.ts`: what a failure site does with a verdict.

use super::failure_ledger::RunVerdict;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopActionControl {
    Continue,
    Break,
    Return,
}

impl LoopActionControl {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::Break => "break",
            Self::Return => "return",
        }
    }
}

/// How a site leaves its loop on a terminal stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbortControl {
    Break,
    Return,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoopAction {
    pub control: LoopActionControl,
    /// Delay before retrying (0 = none).
    pub backoff_ms: f64,
}

pub fn map_verdict_to_loop_action(verdict: &RunVerdict, abort_control: AbortControl) -> LoopAction {
    let (control, backoff_ms) = match verdict {
        RunVerdict::Stop { .. } => (
            match abort_control {
                AbortControl::Break => LoopActionControl::Break,
                AbortControl::Return => LoopActionControl::Return,
            },
            0.0,
        ),
        RunVerdict::AskUser { backoff_ms, .. } | RunVerdict::Retry { backoff_ms, .. } => {
            (LoopActionControl::Continue, *backoff_ms)
        }
        RunVerdict::Done | RunVerdict::Continue => (LoopActionControl::Continue, 0.0),
    };
    LoopAction {
        control,
        backoff_ms,
    }
}
