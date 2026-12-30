//! A promise: what [`crate::start`] returns, and what code creates to settle later.

use std::cell::RefCell;
use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use crate::exec::current;
use crate::wait::{Wait, Waiting};

enum Waiter<T> {
    Await(Wait),
    Then(Box<dyn FnOnce(&T)>),
}

struct State<T> {
    value: Option<T>,
    /// In registration order, which is the order they are queued in.
    waiters: Vec<Waiter<T>>,
}

/// Clones share one value. Dropping every clone does not stop the work behind it.
pub struct Task<T>(Rc<RefCell<State<T>>>);

impl<T> Clone for Task<T> {
    fn clone(&self) -> Self {
        Task(self.0.clone())
    }
}

impl<T: Clone + 'static> Task<T> {
    /// A promise nobody has settled: `new Promise` with its resolve function kept.
    pub fn pending() -> Self {
        Task(Rc::new(RefCell::new(State {
            value: None,
            waiters: Vec::new(),
        })))
    }

    /// The first call wins; later ones do nothing. Whoever waits is queued as a microtask, from
    /// wherever this is called.
    pub fn settle(&self, value: T) {
        let waiters = {
            let mut state = self.0.borrow_mut();
            if state.value.is_some() {
                return;
            }
            state.value = Some(value.clone());
            std::mem::take(&mut state.waiters)
        };
        for waiter in waiters {
            react(waiter, &value);
        }
    }

    /// `a === b` of two promises.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub fn peek(&self) -> Option<T> {
        self.0.borrow().value.clone()
    }

    pub fn is_settled(&self) -> bool {
        self.0.borrow().value.is_some()
    }

    fn wait(&self, waiter: Waiter<T>) {
        let value = self.peek();
        match value {
            Some(value) => react(waiter, &value),
            None => self.0.borrow_mut().waiters.push(waiter),
        }
    }

    /// [`then`](Self::then) for the crates above: `.then(reaction)` with nothing chained on it.
    pub fn react(&self, reaction: impl FnOnce(&T) + 'static) {
        self.then(reaction);
    }

    /// `then`: a microtask that runs `reaction` once the value is there.
    pub(crate) fn then(&self, reaction: impl FnOnce(&T) + 'static) {
        self.wait(Waiter::Then(Box::new(reaction)));
    }
}

/// Queues the reaction of one waiter. Outside `run` it happens at once.
fn react<T: Clone + 'static>(waiter: Waiter<T>, value: &T) {
    match (waiter, current()) {
        (Waiter::Await(wait), Some(exec)) => exec.microtask(wait.job()),
        (Waiter::Await(wait), None) => {
            if let Some(crate::wait::Target::Other(waker)) = wait.finish() {
                waker.wake();
            }
        }
        (Waiter::Then(reaction), Some(exec)) => {
            let value = value.clone();
            exec.microtask(Box::new(move |_| reaction(&value)));
        }
        (Waiter::Then(reaction), None) => reaction(value),
    }
}

impl<T: Clone + 'static> IntoFuture for Task<T> {
    type Output = T;
    type IntoFuture = Awaiting<T>;

    fn into_future(self) -> Awaiting<T> {
        Awaiting {
            task: self,
            waiting: None,
        }
    }
}

impl<T: Clone + 'static> IntoFuture for &Task<T> {
    type Output = T;
    type IntoFuture = Awaiting<T>;

    fn into_future(self) -> Awaiting<T> {
        self.clone().into_future()
    }
}

/// `await` of a [`Task`]: one tick after it settles, or one from now if it has.
pub struct Awaiting<T> {
    task: Task<T>,
    waiting: Option<Waiting>,
}

impl<T: Clone + 'static> Future for Awaiting<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let this = &mut *self;
        let wait = match &this.waiting {
            Some(waiting) => &waiting.0,
            None => {
                let waiting = this.waiting.insert(Waiting::default());
                this.task.wait(Waiter::Await(waiting.0.clone()));
                // A settled task outside `run` has finished the wait, with nobody to wake.
                if waiting.0.done() {
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
                &waiting.0
            }
        };
        match (wait.poll(cx), this.task.peek()) {
            (Poll::Ready(()), Some(value)) => Poll::Ready(value),
            _ => Poll::Pending,
        }
    }
}
