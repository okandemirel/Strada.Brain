//! Node's `EventEmitter`, and the typed bus of `core/event-bus.ts`. Both call the listeners
//! there are at the call, on the caller's stack, in the order they were added.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use crate::Thrown;
use crate::exec::start;
use crate::task::Task;
use crate::wait::yield_now;

/// An event of one bus, under the name the original emits it by.
pub trait Event {
    fn name(&self) -> &'static str;
}

struct Listener<F: ?Sized> {
    id: u64,
    call: Rc<F>,
    once: Option<Rc<Cell<bool>>>,
}

struct Listeners<F: ?Sized> {
    by_name: RefCell<HashMap<&'static str, Vec<Listener<F>>>>,
    next: Cell<u64>,
}

impl<F: ?Sized> Default for Listeners<F> {
    fn default() -> Self {
        Listeners {
            by_name: RefCell::default(),
            next: Cell::new(0),
        }
    }
}

impl<F: ?Sized> Listeners<F> {
    fn add(&self, name: &'static str, call: Rc<F>, once: bool) -> u64 {
        let id = self.next.get();
        self.next.set(id + 1);
        self.by_name
            .borrow_mut()
            .entry(name)
            .or_default()
            .push(Listener {
                id,
                call,
                once: once.then(Rc::default),
            });
        id
    }

    /// The removed ones are dropped after the borrow: dropping one may come back here.
    fn take_out(&self, name: &str, gone: impl Fn(&Listener<F>) -> bool) {
        let removed: Vec<Listener<F>> = match self.by_name.borrow_mut().get_mut(name) {
            Some(listeners) => listeners
                .extract_if(.., |listener| gone(listener))
                .collect(),
            None => return,
        };
        drop(removed);
    }

    fn remove(&self, name: &str, id: u64) {
        self.take_out(name, |listener| listener.id == id);
    }

    fn snapshot(&self, name: &str) -> Vec<Listener<F>> {
        let by_name = self.by_name.borrow();
        let listeners = by_name.get(name).map_or(&[][..], Vec::as_slice);
        listeners
            .iter()
            .map(|listener| Listener {
                id: listener.id,
                call: listener.call.clone(),
                once: listener.once.clone(),
            })
            .collect()
    }

    fn holds(&self, name: &str, call: &Rc<F>) -> bool {
        let by_name = self.by_name.borrow();
        by_name
            .get(name)
            .is_some_and(|all| all.iter().any(|listener| Rc::ptr_eq(&listener.call, call)))
    }

    fn remove_call(&self, name: &str, call: &Rc<F>) {
        self.take_out(name, |listener| Rc::ptr_eq(&listener.call, call));
    }

    fn count(&self, name: &str) -> usize {
        self.by_name.borrow().get(name).map_or(0, Vec::len)
    }
}

type Plain<E, X> = dyn Fn(&E) -> Result<(), X>;

/// The first listener that fails ends the emit, and the failure reaches the caller of `emit`.
pub struct NodeEmitter<E, X = Thrown>(Listeners<Plain<E, X>>);

impl<E: Event, X> Default for NodeEmitter<E, X> {
    fn default() -> Self {
        NodeEmitter(Listeners::default())
    }
}

impl<E: Event, X> NodeEmitter<E, X> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on(&self, name: &'static str, listener: impl Fn(&E) -> Result<(), X> + 'static) -> u64 {
        self.0.add(name, Rc::new(listener), false)
    }

    pub fn once(
        &self,
        name: &'static str,
        listener: impl Fn(&E) -> Result<(), X> + 'static,
    ) -> u64 {
        self.0.add(name, Rc::new(listener), true)
    }

    pub fn off(&self, name: &str, id: u64) {
        self.0.remove(name, id);
    }

    pub fn listener_count(&self, name: &str) -> usize {
        self.0.count(name)
    }

    /// True if the event had a listener.
    pub fn emit(&self, event: &E) -> Result<bool, X> {
        let name = event.name();
        let listeners = self.0.snapshot(name);
        for listener in &listeners {
            if let Some(fired) = &listener.once {
                if fired.replace(true) {
                    continue;
                }
                self.0.remove(name, listener.id);
            }
            (listener.call)(event)?;
        }
        Ok(!listeners.is_empty())
    }

    /// Every listener of `rawListeners(name)` in turn, what one throws handed to `failed` and the
    /// next one called all the same. A `once` listener goes when it runs.
    pub fn emit_each(&self, event: &E, mut failed: impl FnMut(X)) {
        let name = event.name();
        for listener in self.0.snapshot(name) {
            if let Some(fired) = &listener.once {
                if fired.replace(true) {
                    continue;
                }
                self.0.remove(name, listener.id);
            }
            if let Err(error) = (listener.call)(event) {
                failed(error);
            }
        }
    }
}

/// What a bus listener did: finished, or returned a promise.
pub enum Handled {
    Done(Result<(), Thrown>),
    Pending(Pin<Box<dyn Future<Output = Result<(), Thrown>>>>),
}

/// A listener that failed, for the owner to log. `warn` is true at most once a minute an event.
pub struct ListenerError<'a> {
    pub event: &'static str,
    pub message: &'a str,
    pub warn: bool,
}

/// A subscription is the listener itself: keep the `Rc` to take it off again.
pub type BusListener<E> = Rc<dyn Fn(&E) -> Handled>;

/// The half of a bus that its producers get (`IEventEmitter`).
pub trait Emit<E> {
    fn emit(&self, event: &E);
}

impl<E: Event + 'static> Emit<E> for Bus<E> {
    fn emit(&self, event: &E) {
        Bus::emit(self, event);
    }
}

struct BusState<E> {
    listeners: Listeners<dyn Fn(&E) -> Handled>,
    stopped: Cell<bool>,
    in_flight: Cell<usize>,
    drained: RefCell<Vec<Task<()>>>,
    warned_at: RefCell<HashMap<&'static str, f64>>,
    report: Box<dyn Fn(ListenerError<'_>)>,
    now: Box<dyn Fn() -> f64>,
    attached: RefCell<HashMap<std::any::TypeId, Rc<dyn std::any::Any>>>,
}

impl<E> BusState<E> {
    fn failed(&self, event: &'static str, thrown: &Thrown) {
        let now = (self.now)();
        let warn = self
            .warned_at
            .borrow()
            .get(event)
            .is_none_or(|last| now - last >= 60_000.0);
        if warn {
            self.warned_at.borrow_mut().insert(event, now);
        }
        (self.report)(ListenerError {
            event,
            message: &thrown.0,
            warn,
        });
    }

    fn finished(&self) {
        self.in_flight.set(self.in_flight.get() - 1);
        if self.in_flight.get() == 0 {
            for waiter in self.drained.take() {
                waiter.settle(());
            }
        }
    }
}

/// Each listener is isolated; shutdown waits for the ones still running and drops later emits.
pub struct Bus<E>(Rc<BusState<E>>);

impl<E> Clone for Bus<E> {
    fn clone(&self) -> Self {
        Bus(self.0.clone())
    }
}

impl<E: Event + 'static> Bus<E> {
    /// `now` is the wall clock in milliseconds.
    pub fn new(
        report: impl Fn(ListenerError<'_>) + 'static,
        now: impl Fn() -> f64 + 'static,
    ) -> Self {
        Bus(Rc::new(BusState {
            listeners: Listeners::default(),
            stopped: Cell::new(false),
            in_flight: Cell::new(0),
            drained: RefCell::default(),
            warned_at: RefCell::default(),
            report: Box::new(report),
            now: Box::new(now),
            attached: RefCell::default(),
        }))
    }

    /// The `T` kept with this bus, made on first use: a `WeakMap<bus, T>`.
    pub fn attached<T: Default + 'static>(&self) -> Rc<T> {
        let made = self
            .0
            .attached
            .borrow_mut()
            .entry(std::any::TypeId::of::<T>())
            .or_insert_with(|| Rc::new(T::default()))
            .clone();
        // The entry under `T`'s id is a `T`.
        made.downcast().unwrap_or_default()
    }

    /// A listener that is on the event already stays once.
    pub fn on(&self, name: &'static str, listener: &BusListener<E>) {
        if !self.0.listeners.holds(name, listener) {
            self.0.listeners.add(name, listener.clone(), false);
        }
    }

    pub fn off(&self, name: &str, listener: &BusListener<E>) {
        self.0.listeners.remove_call(name, listener);
    }

    pub fn listener_count(&self, name: &str) -> usize {
        if self.0.stopped.get() {
            return 0;
        }
        self.0.listeners.count(name)
    }

    pub fn emit(&self, event: &E) {
        if self.0.stopped.get() {
            return;
        }
        let name = event.name();
        for listener in self.0.listeners.snapshot(name) {
            self.0.in_flight.set(self.0.in_flight.get() + 1);
            match (listener.call)(event) {
                Handled::Done(result) => {
                    if let Err(thrown) = &result {
                        self.0.failed(name, thrown);
                    }
                    self.0.finished();
                }
                Handled::Pending(promise) => {
                    let state = self.0.clone();
                    // The promise, then `catch`, then `finally`: a tick each.
                    let promise = start(promise);
                    start(async move {
                        let result = promise.await;
                        if let Err(thrown) = &result {
                            state.failed(name, thrown);
                        }
                        yield_now().await;
                        state.finished();
                    });
                }
            }
        }
    }

    pub async fn shutdown(&self) {
        self.0.stopped.set(true);
        if self.0.in_flight.get() > 0 {
            let drained = Task::pending();
            self.0.drained.borrow_mut().push(drained.clone());
            drained.await;
        }
        let listeners = std::mem::take(&mut *self.0.listeners.by_name.borrow_mut());
        drop(listeners);
    }
}
