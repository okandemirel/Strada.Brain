//! `agent-core/control/failure-ledger.ts`: the one owner of "continue, retry, ask, stop or done,
//! and why". The order of the rules is the arbiter.

use std::rc::Rc;

use sb_rt::{CancelReason, ScopeLevel, TokenResource, VerdictCause};

/// What the health tracker provides.
pub trait HealthCore {
    fn record_success(&self);
    fn record_failure(&self);
    /// A failure rate of 80% or more and 5 consecutive failures or more.
    fn should_abort(&self) -> bool;
    /// 3 consecutive failures or a failure rate of 40% or more.
    fn should_ask_user(&self) -> bool;
    fn backoff_ms(&self) -> f64;
    /// Consecutive failures.
    fn consecutive(&self) -> f64;
}

/// What the loop knows at each gate.
#[derive(Clone, Debug, PartialEq)]
pub struct VerdictInput {
    /// The task token's reason if it is aborted.
    pub task_cancel_reason: Option<CancelReason>,
    pub hard_timeout_blown: bool,
    pub hard_timeout_scope: ScopeLevel,
    /// `None` is `false`.
    pub resource_exhausted: Option<TokenResource>,
    pub task_inactivity_exceeded: bool,
    /// True only on the verdict taken for a step whose provider call just failed.
    pub last_step_failed: bool,
    pub model_proposed_done: bool,
    pub reflection_wants_extend: bool,
    pub loop_detection_blocked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finalize {
    Graceful,
    Hard,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RunVerdict {
    Continue,
    Retry {
        backoff_ms: f64,
        guidance: Option<String>,
    },
    AskUser {
        backoff_ms: f64,
        reason: String,
    },
    Stop {
        reason: CancelReason,
        finalize: Finalize,
    },
    /// A completion the arbiter honoured; it finalizes gracefully.
    Done,
}

impl RunVerdict {
    pub fn decision(&self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::Retry { .. } => "retry",
            Self::AskUser { .. } => "ask_user",
            Self::Stop { .. } => "stop",
            Self::Done => "done",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuccessKind {
    Real,
    Probe,
}

pub trait FailureLedger {
    fn record_success(&self, provider: &str, kind: SuccessKind);
    fn record_failure(&self, provider: &str, benign: bool);
    fn verdict(&self, input: &VerdictInput) -> RunVerdict;
}

struct Ledger {
    core: Rc<dyn HealthCore>,
}

fn stop(reason: CancelReason) -> RunVerdict {
    RunVerdict::Stop {
        reason,
        finalize: Finalize::Graceful,
    }
}

impl FailureLedger for Ledger {
    fn record_success(&self, _provider: &str, kind: SuccessKind) {
        // A probe success is the provider registry's concern and resets nothing here.
        if kind == SuccessKind::Real {
            self.core.record_success();
        }
    }

    fn record_failure(&self, _provider: &str, benign: bool) {
        if !benign {
            self.core.record_failure();
        }
    }

    /// The first rule that matches wins.
    fn verdict(&self, input: &VerdictInput) -> RunVerdict {
        // 1 and 1b. A task token that is aborted, benignly or not, stops the run.
        if let Some(reason) = &input.task_cancel_reason {
            return stop(reason.clone());
        }
        // 2. The hard wall clock overrides the reflection override.
        if input.hard_timeout_blown {
            return stop(CancelReason::HardTimeout {
                scope: input.hard_timeout_scope,
            });
        }
        // 3. Output tokens or cost.
        if let Some(resource) = input.resource_exhausted {
            return stop(CancelReason::BudgetExhausted { resource });
        }
        // 4. The silence of the whole task.
        if input.task_inactivity_exceeded {
            return stop(CancelReason::TaskInactivity);
        }
        // 5. Health abort.
        if self.core.should_abort() {
            return RunVerdict::Stop {
                reason: CancelReason::VerdictStop {
                    cause: VerdictCause::Health,
                },
                finalize: Finalize::Hard,
            };
        }
        // 7. Ask or retry, for a fresh failure only.
        if input.last_step_failed && self.core.should_ask_user() {
            return RunVerdict::AskUser {
                backoff_ms: self.core.backoff_ms(),
                reason: "Repeated provider failures — manual guidance requested.".to_owned(),
            };
        }
        if input.last_step_failed && self.core.consecutive() > 0.0 && !input.model_proposed_done {
            return RunVerdict::Retry {
                backoff_ms: self.core.backoff_ms(),
                guidance: Some("Previous step failed; retrying with backoff.".to_owned()),
            };
        }
        // 8. Reflection arbitration: the runaway guard suppresses the override.
        if input.model_proposed_done {
            if input.loop_detection_blocked {
                return RunVerdict::Done;
            }
            if input.reflection_wants_extend {
                return RunVerdict::Continue;
            }
            return RunVerdict::Done;
        }
        // 9. Default.
        RunVerdict::Continue
    }
}

pub fn create_failure_ledger(core: Rc<dyn HealthCore>) -> Rc<dyn FailureLedger> {
    Rc::new(Ledger { core })
}
