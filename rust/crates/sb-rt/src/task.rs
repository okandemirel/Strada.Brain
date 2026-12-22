//! A promise: what [`crate::start`] returns, and what code creates to settle later.

use std::cell::RefCell;
use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

enum Waiter<T> {
    Awaiter(Waker),
    Reaction(Box<dyn FnOnce(&T)>),
}

struct State<T> {
    value: Option<T>,
    /// In registration order, which is the order they resume in.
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

    /// The first call wins; later ones do nothing.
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
            match waiter {
                Waiter::Awaiter(waker) => waker.wake(),
                Waiter::Reaction(reaction) => reaction(&value),
            }
        }
    }

    pub fn peek(&self) -> Option<T> {
        self.0.borrow().value.clone()
    }

    pub fn is_settled(&self) -> bool {
        self.0.borrow().value.is_some()
    }

    /// Runs `reaction` when the value is there, inside `settle`; at once if it already is.
    pub(crate) fn react(&self, reaction: impl FnOnce(&T) + 'static) {
        let value = self.peek();
        match value {
            Some(value) => reaction(&value),
            None => self
                .0
                .borrow_mut()
                .waiters
                .push(Waiter::Reaction(Box::new(reaction))),
        }
    }
}

impl<T: Clone + 'static> IntoFuture for Task<T> {
    type Output = T;
    type IntoFuture = Awaiting<T>;

    fn into_future(self) -> Awaiting<T> {
        Awaiting {
            task: self,
            slot: None,
            yielded: false,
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

pub struct Awaiting<T> {
    task: Task<T>,
    slot: Option<usize>,
    yielded: bool,
}

impl<T: Clone + 'static> Future for Awaiting<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let this = &mut *self;
        let mut state = this.task.0.borrow_mut();
        if let Some(value) = state.value.clone() {
            // `await` of a settled promise still takes a tick.
            if this.slot.is_none() && !std::mem::replace(&mut this.yielded, true) {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            return Poll::Ready(value);
        }
        let waiter = Waiter::Awaiter(cx.waker().clone());
        match this.slot.and_then(|slot| state.waiters.get_mut(slot)) {
            Some(place) => *place = waiter,
            None => {
                this.slot = Some(state.waiters.len());
                state.waiters.push(waiter);
            }
        }
        Poll::Pending
    }
}
