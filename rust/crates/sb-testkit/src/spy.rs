//! `vi.fn`: a function that records its calls and whose behaviour a test can replace.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::LocalFuture;

thread_local! {
    /// `mock.invocationCallOrder` is counted over every spy of the test.
    static INVOCATIONS: Cell<u64> = const { Cell::new(0) };
}

/// What a spy of an async function returns. As a promise, it may settle late or never.
pub type Promised<T> = LocalFuture<'static, T>;

type Behaviour<A, R> = Rc<dyn Fn(&A) -> R>;

/// A recording function of arguments `A` (a tuple, as `mock.calls` holds them) and result `R`.
pub struct Spy<A, R> {
    calls: RefCell<Vec<(u64, A)>>,
    once: RefCell<VecDeque<Behaviour<A, R>>>,
    behaviour: RefCell<Behaviour<A, R>>,
}

impl<A: Clone + 'static, R: 'static> Spy<A, R> {
    /// `vi.fn(behaviour)`.
    pub fn new(behaviour: impl Fn(&A) -> R + 'static) -> Self {
        Self {
            calls: RefCell::default(),
            once: RefCell::default(),
            behaviour: RefCell::new(Rc::new(behaviour)),
        }
    }

    /// `spy(...args)`. The call is recorded before the behaviour runs.
    pub fn call(&self, args: A) -> R {
        let once = self.once.borrow_mut().pop_front();
        let behaviour = once.unwrap_or_else(|| self.behaviour.borrow().clone());
        let order = INVOCATIONS.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        self.calls.borrow_mut().push((order, args.clone()));
        behaviour(&args)
    }

    /// `mock.calls`.
    pub fn calls(&self) -> Vec<A> {
        self.calls.borrow().iter().map(|(_, a)| a.clone()).collect()
    }

    pub fn call_count(&self) -> usize {
        self.calls.borrow().len()
    }

    /// `mock.invocationCallOrder`.
    pub fn invocation_call_order(&self) -> Vec<u64> {
        self.calls.borrow().iter().map(|(n, _)| *n).collect()
    }

    pub fn mock_implementation(&self, behaviour: impl Fn(&A) -> R + 'static) {
        *self.behaviour.borrow_mut() = Rc::new(behaviour);
    }

    pub fn mock_implementation_once(&self, behaviour: impl Fn(&A) -> R + 'static) {
        self.once.borrow_mut().push_back(Rc::new(behaviour));
    }

    /// `mockReturnValue`.
    pub fn mock_return_value(&self, value: R)
    where
        R: Clone,
    {
        self.mock_implementation(move |_| value.clone());
    }

    pub fn mock_return_value_once(&self, value: R)
    where
        R: Clone,
    {
        self.mock_implementation_once(move |_| value.clone());
    }

    /// `mockClear()`: the recorded calls only.
    pub fn mock_clear(&self) {
        self.calls.borrow_mut().clear();
    }
}

fn settled<A, T: Clone + 'static>(value: T) -> impl Fn(&A) -> Promised<T> + 'static {
    move |_| Box::pin(std::future::ready(value.clone()))
}

impl<A: Clone + 'static, T: Clone + 'static> Spy<A, Promised<T>> {
    /// `vi.fn().mockResolvedValue(value)`.
    pub fn resolving(value: T) -> Self {
        Self::new(settled(value))
    }

    /// `mockResolvedValue`, and `mockRejectedValue` where the value is an `Err`.
    pub fn mock_resolved_value(&self, value: T) {
        self.mock_implementation(settled(value));
    }

    pub fn mock_resolved_value_once(&self, value: T) {
        self.mock_implementation_once(settled(value));
    }
}
