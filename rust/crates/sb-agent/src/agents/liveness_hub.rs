//! `agents/liveness-hub.ts`: tool activity relayed by chat id, process wide.
//!
//! Every orchestrator instance reports here; the background executor subscribes with its task's
//! chat id, so a worker's tool call keeps the parent task alive whichever instance ran it.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_rt::{Thrown, date_now, set_interval, start};

/// A listener of one chat's activity; an `Err` is what it threw.
pub type LivenessListener = Rc<dyn Fn() -> Result<(), Thrown>>;

/// The `Set` of one chat: what is added gets the next number, so a walk sees what is added
/// while it runs and steps over what is removed.
#[derive(Default)]
struct Listeners {
    entries: Vec<(u64, LivenessListener)>,
}

type Set = Rc<RefCell<Listeners>>;

#[derive(Default)]
struct Hub {
    listeners: LinkedHashMap<String, Set>,
    last_notify_at: LinkedHashMap<String, f64>,
}

thread_local! {
    static HUB: RefCell<Hub> = RefCell::default();
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

/// Floor between notifications per chat id.
const NOTIFY_MIN_INTERVAL_MS: f64 = 20_000.0;

/// How often a long provider call reports that its task is alive.
pub const LIVENESS_HEARTBEAT_MS: f64 = 30_000.0;

/// What [`subscribe_task_liveness`] returns: calling it unsubscribes.
pub type Unsubscribe = Box<dyn Fn()>;

/// Registers a listener for tool activity on a chat. The caller must run what is returned when
/// the task settles.
pub fn subscribe_task_liveness(chat_id: &str, listener: LivenessListener) -> Unsubscribe {
    let set = HUB.with_borrow_mut(|hub| match hub.listeners.get(chat_id) {
        Some(set) => set.clone(),
        None => {
            let set = Set::default();
            hub.listeners.insert(chat_id.to_owned(), set.clone());
            set
        }
    });
    let known = set
        .borrow()
        .entries
        .iter()
        .any(|(_, held)| Rc::ptr_eq(held, &listener));
    if !known {
        let id = NEXT.get() + 1;
        NEXT.set(id);
        set.borrow_mut().entries.push((id, listener.clone()));
    }
    let chat_id = chat_id.to_owned();
    Box::new(move || {
        let removed: Vec<_> = {
            let mut set = set.borrow_mut();
            let at = set
                .entries
                .iter()
                .position(|(_, held)| Rc::ptr_eq(held, &listener));
            at.map(|at| set.entries.remove(at)).into_iter().collect()
        };
        drop(removed);
        if set.borrow().entries.is_empty() {
            HUB.with_borrow_mut(|hub| {
                hub.listeners.remove(&chat_id);
                hub.last_notify_at.remove(&chat_id);
            });
        }
    })
}

/// Reports tool activity on a chat, throttled per chat id. What a listener throws is swallowed.
pub fn notify_task_liveness(chat_id: &str) {
    let Some(set) = HUB.with_borrow(|hub| hub.listeners.get(chat_id).cloned()) else {
        return;
    };
    if set.borrow().entries.is_empty() {
        return;
    }
    let now = date_now();
    let last = HUB.with_borrow(|hub| hub.last_notify_at.get(chat_id).copied().unwrap_or(0.0));
    if now - last < NOTIFY_MIN_INTERVAL_MS {
        return;
    }
    HUB.with_borrow_mut(|hub| {
        hub.last_notify_at.replace(chat_id.to_owned(), now);
    });
    let mut seen = 0;
    loop {
        let next = set
            .borrow()
            .entries
            .iter()
            .find(|(id, _)| *id > seen)
            .cloned();
        let Some((id, listener)) = next else { break };
        seen = id;
        // A broken listener never takes down tool execution.
        let _ = listener();
    }
}

/// Runs a long await while the task's watchdog keeps hearing from it: a tick at once, then one
/// every `interval_ms` until `run` settles; `extra` is ticked with each.
pub async fn with_liveness_heartbeat<T, F>(
    chat_id: String,
    run: impl FnOnce() -> F + 'static,
    extra: Option<LivenessListener>,
    interval_ms: f64,
) -> T
where
    T: Clone + 'static,
    F: Future<Output = T> + 'static,
{
    let tick = move || {
        notify_task_liveness(&chat_id);
        if let Some(extra) = &extra {
            // A listener's failure is not the call's.
            let _ = extra();
        }
    };
    tick();
    let timer = set_interval(interval_ms, tick);
    timer.unref();
    let result = start(async move { run().await }).await;
    timer.clear();
    result
}
