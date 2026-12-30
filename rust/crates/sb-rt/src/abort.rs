//! `AbortController` and `AbortSignal`, as one handle: the flag, the reason, and listeners that
//! run inside `abort`, in the order they were added.

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::{Future, poll_fn};
use std::rc::{Rc, Weak};
use std::task::Poll;

use sb_js::{ErrorKind, JsError};

use crate::Thrown;
use crate::cancel::CancelReason;
use crate::exec::{current, uncaught};
use crate::timers::set_timeout;
use crate::wait::Waiting;

#[derive(Clone, Debug, PartialEq)]
pub enum AbortReason {
    /// `abort()` with no reason: a `DOMException` named `AbortError`.
    Aborted,
    /// `AbortSignal.timeout`: a `DOMException` named `TimeoutError`.
    TimedOut,
    Cancelled(Rc<CancelReason>),
    Other(Rc<str>),
}

type Listener = Box<dyn FnOnce(&AbortReason) -> Result<(), Thrown>>;

#[derive(Default)]
struct State {
    reason: RefCell<Option<AbortReason>>,
    listeners: RefCell<Listeners>,
    /// The signals `any` made from this one.
    dependents: RefCell<Vec<Dependent>>,
    /// What this signal was made from, if `any` made it.
    sources: RefCell<Vec<Weak<State>>>,
}

struct Dependent {
    signal: Weak<State>,
    /// Set while it has listeners: it then lives as long as its source, held or not.
    kept: Option<Rc<State>>,
}

/// The listener list of Node's `EventTarget`: linked, because dispatch takes the next one
/// before it calls the current one. So a listener added by the last one never runs, one added by
/// an earlier one does, and a removed one is stepped over.
#[derive(Default)]
struct Listeners {
    links: HashMap<u64, Link>,
    /// The id of the last one in the list; 0 is the head.
    tail: u64,
    next_id: u64,
    dispatched: bool,
}

#[derive(Default)]
struct Link {
    previous: u64,
    next: Option<u64>,
    /// `None` once it is removed or has run.
    call: Option<Listener>,
}

impl Listeners {
    /// Gives the listener back if the list will not run it, to be dropped outside the borrow.
    fn add(&mut self, call: Listener) -> (u64, Option<Listener>) {
        self.next_id += 1;
        let id = self.next_id;
        if self.dispatched {
            return (id, Some(call));
        }
        let previous = std::mem::replace(&mut self.tail, id);
        self.links.entry(previous).or_default().next = Some(id);
        self.links.insert(
            id,
            Link {
                previous,
                next: None,
                call: Some(call),
            },
        );
        (id, None)
    }

    /// Unlinks, and keeps the removed one's own `next` for a dispatch that stands on it.
    fn remove(&mut self, id: u64) -> Option<Listener> {
        let link = self.links.get_mut(&id)?;
        let call = link.call.take()?;
        let (previous, next) = (link.previous, link.next);
        if let Some(before) = self.links.get_mut(&previous) {
            before.next = next;
        }
        match next.and_then(|next| self.links.get_mut(&next)) {
            Some(after) => after.previous = previous,
            None => self.tail = previous,
        }
        Some(call)
    }

    fn after(&self, id: u64) -> Option<u64> {
        self.links.get(&id).and_then(|link| link.next)
    }
}

/// What a holder can read and listen to. Only its [`AbortController`], `any` or `timeout` can
/// abort it.
#[derive(Clone)]
pub struct AbortSignal(Rc<State>);

/// `new AbortController()`. Clones are the same controller.
#[derive(Clone)]
pub struct AbortController(AbortSignal);

impl Default for AbortController {
    fn default() -> Self {
        AbortController(AbortSignal::live())
    }
}

impl AbortController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn signal(&self) -> &AbortSignal {
        &self.0
    }

    /// `abort(reason)`; the second call does nothing.
    pub fn abort(&self, reason: AbortReason) {
        self.0.abort(reason);
    }
}

impl AbortSignal {
    fn live() -> Self {
        AbortSignal(Rc::default())
    }

    pub fn aborted(&self) -> bool {
        self.0.reason.borrow().is_some()
    }

    pub fn reason(&self) -> Option<AbortReason> {
        self.0.reason.borrow().clone()
    }

    /// `===`: the same signal object.
    pub fn ptr_eq(&self, other: &AbortSignal) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// `throwIfAborted`.
    pub fn check(&self) -> Result<(), AbortReason> {
        self.reason().map_or(Ok(()), Err)
    }

    fn abort(&self, reason: AbortReason) {
        if self.aborted() {
            return;
        }
        *self.0.reason.borrow_mut() = Some(reason.clone());
        // Every signal made from this one reads as aborted before any listener runs.
        let dependents: Vec<AbortSignal> = self
            .0
            .dependents
            .take()
            .iter()
            .filter_map(|dependent| dependent.signal.upgrade())
            .map(AbortSignal)
            .filter(|dependent| !dependent.aborted())
            .collect();
        for dependent in &dependents {
            *dependent.0.reason.borrow_mut() = Some(reason.clone());
        }
        self.dispatch(&reason);
        for dependent in &dependents {
            dependent.dispatch(&reason);
        }
    }

    fn dispatch(&self, reason: &AbortReason) {
        let mut at = self.0.listeners.borrow().after(0);
        while let Some(id) = at {
            let (next, call) = {
                let mut listeners = self.0.listeners.borrow_mut();
                let next = listeners.after(id);
                // Listened with `once`: unlinked before the call.
                (next, listeners.remove(id))
            };
            if let Some(Err(thrown)) = call.map(|call| call(reason)) {
                uncaught(thrown);
            }
            at = next;
        }
        let done = std::mem::take(&mut self.0.listeners.borrow_mut().links);
        self.0.listeners.borrow_mut().dispatched = true;
        drop(done);
    }

    /// `addEventListener("abort", .., { once: true })`. Once the signal has run its listeners,
    /// it never runs.
    pub fn add_listener(
        &self,
        listener: impl FnOnce(&AbortReason) -> Result<(), Thrown> + 'static,
    ) -> u64 {
        let (id, refused) = self.0.listeners.borrow_mut().add(Box::new(listener));
        drop(refused);
        self.keep_alive();
        id
    }

    pub fn remove_listener(&self, id: u64) {
        let removed = {
            let mut listeners = self.0.listeners.borrow_mut();
            let removed = listeners.remove(id);
            // Outside a dispatch nothing stands on a removed link.
            if listeners
                .links
                .get(&id)
                .is_some_and(|link| link.call.is_none())
                && !self.aborted()
            {
                listeners.links.remove(&id);
            }
            removed
        };
        drop(removed);
        self.keep_alive();
    }

    fn keep_alive(&self) {
        let listened = self
            .0
            .listeners
            .borrow()
            .links
            .values()
            .any(|link| link.call.is_some());
        for source in self.0.sources.borrow().iter().filter_map(Weak::upgrade) {
            for dependent in source.dependents.borrow_mut().iter_mut() {
                if std::ptr::eq(dependent.signal.as_ptr(), Rc::as_ptr(&self.0)) {
                    dependent.kept = listened.then(|| self.0.clone());
                }
            }
        }
    }

    /// `AbortSignal.any`.
    pub fn any(signals: &[AbortSignal]) -> AbortSignal {
        let made = AbortSignal::live();
        if let Some(reason) = signals.iter().find_map(AbortSignal::reason) {
            *made.0.reason.borrow_mut() = Some(reason);
            made.0.listeners.borrow_mut().dispatched = true;
            return made;
        }
        for signal in signals {
            let inner = signal.0.sources.borrow();
            let sources: Vec<Rc<State>> = if inner.is_empty() {
                vec![signal.0.clone()]
            } else {
                inner.iter().filter_map(Weak::upgrade).collect()
            };
            for source in sources {
                let mine = &made.0.sources;
                let known = |have: &Weak<State>| std::ptr::eq(have.as_ptr(), Rc::as_ptr(&source));
                if mine.borrow().iter().any(known) {
                    continue;
                }
                let mut dependents = source.dependents.borrow_mut();
                dependents.retain(|dependent| dependent.signal.strong_count() > 0);
                dependents.push(Dependent {
                    signal: Rc::downgrade(&made.0),
                    kept: None,
                });
                mine.borrow_mut().push(Rc::downgrade(&source));
            }
        }
        made
    }

    /// `AbortSignal.timeout`, which takes a whole number of 32 bits.
    pub fn timeout(ms: f64) -> Result<AbortSignal, JsError> {
        let range = if ms.fract() != 0.0 || !ms.is_finite() {
            Some("an integer")
        } else if !(0.0..=f64::from(u32::MAX)).contains(&ms) {
            Some(">= 0 && <= 4294967295")
        } else {
            None
        };
        if let Some(range) = range {
            return Err(JsError {
                kind: ErrorKind::RangeError,
                message: format!(
                    "The value of \"delay\" is out of range. It must be {range}. Received {}",
                    received(ms)
                ),
            });
        }
        let signal = AbortSignal::live();
        let fire = signal.clone();
        // Node's timer is `unref`ed: `idle` does not wait for it.
        set_timeout(ms, move || fire.abort(AbortReason::TimedOut)).unref();
        Ok(signal)
    }
}

/// The number as Node's argument errors print it: a large whole one with `_` between thousands,
/// counted over its text, which for `1e+21` gives `1e_+21`.
fn received(value: f64) -> String {
    let text = sb_js::number::number_to_string(value);
    if value.fract() != 0.0 || !value.is_finite() || value.abs() <= 4_294_967_296.0 {
        return text;
    }
    let start = usize::from(text.starts_with('-'));
    let chars: Vec<char> = text.chars().collect();
    let mut end = chars.len();
    let mut groups = Vec::new();
    while end >= start + 4 {
        groups.push(chars[end - 3..end].iter().collect::<String>());
        end -= 3;
    }
    let mut out: String = chars[..end].iter().collect();
    for group in groups.iter().rev() {
        out.push('_');
        out.push_str(group);
    }
    out
}

/// The signal aborted before the work finished.
#[derive(Clone, Debug, PartialEq)]
pub struct Aborted(pub AbortReason);

/// The one sanctioned way to drop a future: pure IO that TypeScript hands the signal to. Code
/// with effects observes the signal and returns.
pub async fn abortable<F: Future>(future: F, signal: &AbortSignal) -> Result<F::Output, Aborted> {
    if let Some(reason) = signal.reason() {
        return Err(Aborted(reason));
    }
    // The listener queues the rejection: the wait ends at its place among the microtasks.
    let waiting = Waiting::default();
    let rejected = waiting.0.clone();
    let listener = signal.add_listener(move |_| {
        match current() {
            Some(exec) => exec.microtask(rejected.job()),
            None => drop(rejected.finish()),
        }
        Ok(())
    });
    let _listening = Listening(signal, listener);
    let mut future = std::pin::pin!(future);
    poll_fn(|cx| {
        if waiting.0.poll(cx).is_ready() {
            let reason = signal.reason().unwrap_or(AbortReason::Aborted);
            return Poll::Ready(Err(Aborted(reason)));
        }
        if signal.aborted() {
            return Poll::Pending;
        }
        future.as_mut().poll(cx).map(Ok)
    })
    .await
}

struct Listening<'a>(&'a AbortSignal, u64);

impl Drop for Listening<'_> {
    fn drop(&mut self) {
        self.0.remove_listener(self.1);
    }
}
