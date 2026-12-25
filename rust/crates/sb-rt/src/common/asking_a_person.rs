//! `common/asking-a-person.ts`: a time budget that stands still while a person is being asked
//! (ADR-017). Budgets nest, and a question holds every one around it.

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;

use crate::{TimerHandle, ambient_of, ambient_scope, date_now, set_timeout, start};

/// `Math.max(0, ms)`: NaN stays NaN.
fn not_negative(ms: f64) -> f64 {
    if ms.is_nan() { ms } else { ms.max(0.0) }
}

struct State {
    left: f64,
    since: f64,
    holds: i64,
    over: bool,
    timer: Option<TimerHandle>,
    expire: Option<Box<dyn FnOnce()>>,
}

type Budget = Rc<RefCell<State>>;

/// The budgets around the current chain of calls, outermost first.
struct Around(Vec<Budget>);

fn around() -> Vec<Budget> {
    ambient_of::<Around>().map_or_else(Vec::new, |around| around.0.clone())
}

fn arm(budget: &Budget, ms: f64) {
    let fired = budget.clone();
    let timer = set_timeout(ms, move || {
        // Bound first: `expire` may clear the deadline.
        let expire = {
            let mut state = fired.borrow_mut();
            state.over = true;
            state.expire.take()
        };
        if let Some(expire) = expire {
            expire();
        }
    });
    budget.borrow_mut().timer = Some(timer);
}

fn disarm(budget: &Budget) {
    let timer = budget.borrow_mut().timer.take();
    if let Some(timer) = timer {
        timer.clear();
    }
}

fn hold(budget: &Budget) {
    {
        let mut state = budget.borrow_mut();
        let held = state.holds;
        state.holds += 1;
        if held > 0 || state.over {
            return;
        }
    }
    disarm(budget);
    let mut state = budget.borrow_mut();
    state.left -= date_now() - state.since;
}

fn release(budget: &Budget) {
    let left = {
        let mut state = budget.borrow_mut();
        state.holds -= 1;
        if state.holds > 0 || state.over {
            return;
        }
        state.since = date_now();
        not_negative(state.left)
    };
    arm(budget, left);
}

pub struct Deadline(Budget);

impl Deadline {
    /// Runs work whose questions hold this deadline: what `work` starts is under it.
    pub fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        let mut budgets = around();
        budgets.push(self.0.clone());
        ambient_scope(Around(budgets), work)
    }

    pub fn clear(&self) {
        self.0.borrow_mut().over = true;
        disarm(&self.0);
    }
}

/// As `setTimeout`: `expire` runs once, after `ms` of time nobody was being asked.
pub fn start_deadline(ms: f64, expire: impl FnOnce() + 'static) -> Deadline {
    let budget = Rc::new(RefCell::new(State {
        left: ms,
        since: date_now(),
        holds: 0,
        over: false,
        timer: None,
        expire: Some(Box::new(expire)),
    }));
    arm(&budget, ms);
    Deadline(budget)
}

struct Held(Vec<Budget>);

impl Drop for Held {
    fn drop(&mut self) {
        for budget in &self.0 {
            release(budget);
        }
    }
}

/// `await whileAskingAPerson(ask)` is `start(while_asking_a_person(ask)).await`.
pub async fn while_asking_a_person<T, F>(ask: impl FnOnce() -> F) -> T
where
    T: Clone + 'static,
    F: Future<Output = T> + 'static,
{
    let held = Held(around());
    for budget in &held.0 {
        hold(budget);
    }
    start(ask()).await
}
