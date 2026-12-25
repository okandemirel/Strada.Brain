//! `agent-core/control/run-clock.ts`: every wall-clock deadline of a run, in two scopes, task
//! and call. A call's limits are carved from what the task has left, and the silence of all
//! calls adds up.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_rt::agent_core::control::clock::{Clock, TimerHandle};
use sb_rt::{CancelReason, CancelToken, ScopeLevel};

use super::policy::RunBudgetPolicy;
use crate::math::{js_max, js_min};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CallLimits {
    pub first_response_ms: f64,
    pub stall_ms: f64,
    pub hard_ms: f64,
}

pub trait CallScope {
    /// The abort node of this call, a child of the task token.
    fn token(&self) -> CancelToken;
    /// The first visible token: from the first-response window to the stall window.
    fn first_token_seen(&self);
    /// A chunk arrived: the inactivity timer starts again.
    fn touch(&self);
    /// Clears this call's timers and adds its silence to the task.
    fn leave(&self);
}

pub trait RunClock {
    fn view(&self) -> Rc<dyn RunClockView>;
    fn task_token(&self) -> CancelToken;
    fn enter_call(&self, limits: CallLimits) -> Rc<dyn CallScope>;
    fn remaining_task_ms(&self) -> f64;
    fn silence_ceiling_exceeded(&self) -> bool;
    fn hard_task_expired(&self) -> bool;
    fn dispose(&self);
    /// The silence accumulator, which only tests read.
    #[cfg(any(test, feature = "test-hooks"))]
    fn accumulated_silent_ms(&self) -> f64;
}

/// What the scope of the live call and the clock share.
#[derive(Default)]
struct Silence {
    total_ms: Cell<f64>,
    active: RefCell<Option<Rc<Call>>>,
}

struct Call {
    clock: Rc<dyn Clock>,
    token: CancelToken,
    last_activity_at: Cell<f64>,
    saw_first_token: Cell<bool>,
    first_response_ms: f64,
    stall_ms: f64,
    inactivity_timer: Cell<Option<TimerHandle>>,
    hard_timer: Cell<Option<TimerHandle>>,
    left: Cell<bool>,
    silence: Weak<Silence>,
}

impl Call {
    fn arm_inactivity(&self, ms: f64) {
        if let Some(timer) = self.inactivity_timer.take() {
            self.clock.clear_timer(timer);
        }
        // A window that is not finite means no limit: a timer of Infinity would fire at once.
        if !ms.is_finite() {
            return;
        }
        let token = self.token.clone();
        let timer = self.clock.set_timer(
            ms,
            Box::new(move || {
                token.cancel(CancelReason::ProviderStall {
                    scope: ScopeLevel::Call,
                });
            }),
        );
        self.inactivity_timer.set(Some(timer));
    }

    fn arm_hard(&self, ms: f64, entered_at: f64) {
        if !ms.is_finite() {
            return;
        }
        let elapsed = self.clock.now() - entered_at;
        let token = self.token.clone();
        let timer = self.clock.set_timer(
            js_max(0.0, ms - elapsed),
            Box::new(move || {
                token.cancel(CancelReason::HardTimeout {
                    scope: ScopeLevel::Call,
                });
            }),
        );
        self.hard_timer.set(Some(timer));
    }
}

impl CallScope for Call {
    fn token(&self) -> CancelToken {
        self.token.clone()
    }

    fn first_token_seen(&self) {
        if self.left.get() {
            return;
        }
        self.saw_first_token.set(true);
        self.last_activity_at.set(self.clock.now());
        self.arm_inactivity(self.stall_ms);
    }

    fn touch(&self) {
        if self.left.get() {
            return;
        }
        self.last_activity_at.set(self.clock.now());
        self.arm_inactivity(if self.saw_first_token.get() {
            self.stall_ms
        } else {
            self.first_response_ms
        });
    }

    fn leave(&self) {
        if self.left.replace(true) {
            return;
        }
        if let Some(timer) = self.inactivity_timer.take() {
            self.clock.clear_timer(timer);
        }
        if let Some(timer) = self.hard_timer.take() {
            self.clock.clear_timer(timer);
        }
        // The silent share is the gap since the last activity: all of a call that never
        // produced a token, about none of a productive one.
        let silent = js_max(0.0, self.clock.now() - self.last_activity_at.get());
        if let Some(silence) = self.silence.upgrade() {
            silence.total_ms.set(silence.total_ms.get() + silent);
            let mut active = silence.active.borrow_mut();
            if active
                .as_ref()
                .is_some_and(|call| std::ptr::eq(Rc::as_ptr(call), self))
            {
                let left = active.take();
                drop(active);
                drop(left);
            }
        }
        // Unlinked from the task token without cancelling: the reason it carries stays.
        self.token.detach();
    }
}

/// The task's deadline, which the clock and its read-only views share.
#[derive(Clone)]
struct Deadline {
    clock: Rc<dyn Clock>,
    task_hard_ms: f64,
    started_at: f64,
}

impl RunClockView for Deadline {
    fn now(&self) -> f64 {
        self.clock.now()
    }

    fn remaining_task_ms(&self) -> f64 {
        if !self.task_hard_ms.is_finite() {
            return f64::INFINITY;
        }
        js_max(
            0.0,
            self.task_hard_ms - (self.clock.now() - self.started_at),
        )
    }
}

struct Run {
    deadline: Deadline,
    task_token: CancelToken,
    task_inactivity_ms: f64,
    task_hard_timer: Cell<Option<TimerHandle>>,
    silence: Rc<Silence>,
    disposed: Cell<bool>,
}

impl Run {
    fn active(&self) -> Option<Rc<Call>> {
        self.silence.active.borrow().clone()
    }
}

impl RunClock for Run {
    fn view(&self) -> Rc<dyn RunClockView> {
        Rc::new(self.deadline.clone())
    }

    fn task_token(&self) -> CancelToken {
        self.task_token.clone()
    }

    fn enter_call(&self, limits: CallLimits) -> Rc<dyn CallScope> {
        // One live call per clock: one that was abandoned is left now, so that its silence
        // counts.
        if let Some(call) = self.active() {
            call.leave();
        }
        let remaining = self.deadline.remaining_task_ms();
        let hard_ms = js_min(limits.hard_ms, remaining);
        let first_response_ms = js_min(limits.first_response_ms, remaining);
        let stall_ms = js_min(limits.stall_ms, remaining);
        let clock = self.deadline.clock.clone();
        let token = self.task_token.child();
        let entered_at = clock.now();
        let call = Rc::new(Call {
            clock,
            token,
            last_activity_at: Cell::new(entered_at),
            saw_first_token: Cell::new(false),
            first_response_ms,
            stall_ms,
            inactivity_timer: Cell::new(None),
            hard_timer: Cell::new(None),
            left: Cell::new(false),
            silence: Rc::downgrade(&self.silence),
        });
        call.arm_inactivity(first_response_ms);
        call.arm_hard(hard_ms, entered_at);
        let previous = self.silence.active.replace(Some(call.clone()));
        drop(previous);
        call
    }

    fn remaining_task_ms(&self) -> f64 {
        self.deadline.remaining_task_ms()
    }

    fn silence_ceiling_exceeded(&self) -> bool {
        self.silence.total_ms.get() >= self.task_inactivity_ms
    }

    fn hard_task_expired(&self) -> bool {
        self.deadline.remaining_task_ms() <= 0.0
    }

    fn dispose(&self) {
        if self.disposed.replace(true) {
            return;
        }
        if let Some(timer) = self.task_hard_timer.take() {
            self.deadline.clock.clear_timer(timer);
        }
        if let Some(call) = self.active() {
            call.leave();
        }
        if !self.task_token.aborted() {
            // Winding down releases whatever is still in flight.
            self.task_token.cancel(CancelReason::TaskWinddown);
        }
    }

    #[cfg(any(test, feature = "test-hooks"))]
    fn accumulated_silent_ms(&self) -> f64 {
        self.silence.total_ms.get()
    }
}

pub fn open_run_clock(clock: Rc<dyn Clock>, policy: &RunBudgetPolicy) -> Rc<dyn RunClock> {
    let started_at = clock.now();
    let run = Run {
        deadline: Deadline {
            clock,
            task_hard_ms: policy.task_hard_ms,
            started_at,
        },
        task_token: CancelToken::new(),
        task_inactivity_ms: policy.task_inactivity_ms,
        task_hard_timer: Cell::new(None),
        silence: Rc::default(),
        disposed: Cell::new(false),
    };
    if run.deadline.task_hard_ms.is_finite() {
        let remaining = run.deadline.remaining_task_ms();
        let token = run.task_token.clone();
        let timer = run.deadline.clock.set_timer(
            remaining,
            Box::new(move || {
                token.cancel(CancelReason::HardTimeout {
                    scope: ScopeLevel::Task,
                });
            }),
        );
        run.task_hard_timer.set(Some(timer));
    }
    Rc::new(run)
}
