//! Node's timers: the time is read in whole milliseconds as a timer is armed, timers of one
//! delay stand in one list, and a list whose head is due fires everything due in it before the
//! next list is looked at.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use crate::exec::{Exec, current, exec};
use crate::wait::{Wait, Waiting};

struct List {
    /// Its age among lists, which orders two that expire together.
    id: u64,
    expiry: u64,
    /// By arming order: when it was armed, and who waits.
    items: BTreeMap<u64, (u64, Wait)>,
}

#[derive(Default)]
pub(crate) struct Timers {
    /// By delay in milliseconds.
    lists: HashMap<u64, List>,
    /// Expiry, list age, delay.
    order: BTreeSet<(u64, u64, u64)>,
    next_list: u64,
}

impl Timers {
    pub(crate) fn insert(&mut self, after: u64, now: u64, key: u64, wait: Wait) {
        let list = self.lists.entry(after).or_insert_with(|| {
            self.next_list += 1;
            let list = List {
                id: self.next_list,
                expiry: now + after,
                items: BTreeMap::new(),
            };
            self.order.insert((list.expiry, list.id, after));
            list
        });
        list.items.insert(key, (now, wait));
    }

    fn remove(&mut self, after: u64, key: u64) -> Option<Wait> {
        let removed = self.lists.get_mut(&after)?.items.remove(&key);
        self.sweep(after);
        removed.map(|(_, wait)| wait)
    }

    /// Drops the list of this delay if it is empty.
    pub(crate) fn sweep(&mut self, after: u64) {
        if let Some(list) = self.lists.get(&after)
            && list.items.is_empty()
        {
            self.order.remove(&(list.expiry, list.id, after));
            self.lists.remove(&after);
        }
    }

    /// The next timer to fire at `now`, taken out. Its list stays until [`Timers::sweep`], so
    /// that its callback can append to it.
    pub(crate) fn due(&mut self, now: u64) -> Option<(u64, Wait)> {
        loop {
            let &(expiry, id, after) = self.order.first()?;
            if expiry > now {
                return None;
            }
            let list = self.lists.get_mut(&after)?;
            let head = list.items.first_key_value();
            let Some(armed) = head.map(|(_, (armed, _))| *armed) else {
                self.sweep(after);
                continue;
            };
            if now.saturating_sub(armed) < after {
                // Its head is not due: the list is put back, as new as one made now.
                self.order.remove(&(expiry, id, after));
                self.next_list += 1;
                list.id = self.next_list;
                list.expiry = (armed + after).max(now + 1);
                self.order.insert((list.expiry, list.id, after));
                continue;
            }
            return list.items.pop_first().map(|(_, (_, wait))| (after, wait));
        }
    }

    /// A timer that was not `unref`ed is pending.
    pub(crate) fn has_ref(&self) -> bool {
        self.lists
            .values()
            .any(|list| list.items.values().any(|(_, wait)| !wait.is_unref()))
    }

    pub(crate) fn next_expiry(&self) -> Option<u64> {
        self.order.first().map(|&(expiry, ..)| expiry)
    }
}

/// `new Promise(resolve => setTimeout(resolve, ms))`, armed by this call.
pub fn sleep(ms: f64) -> Sleep {
    let exec = exec();
    armed(&exec, delay(ms), exec.now_ms())
}

/// Node's clamp, and then it cuts the fraction off.
fn delay(ms: f64) -> u64 {
    sb_js::timer_delay(ms) as u64
}

fn armed(exec: &Exec, after: u64, now: u64) -> Sleep {
    let (key, waiting) = (exec.id(), Waiting::default());
    exec.arm_at(after, now, key, waiting.0.clone());
    Sleep {
        waiting,
        after,
        key,
        polled: false,
    }
}

pub struct Sleep {
    waiting: Waiting,
    after: u64,
    key: u64,
    polled: bool,
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // Fired before anyone waited: the `await` of a settled promise still takes a tick.
        if !std::mem::replace(&mut self.polled, true) && self.waiting.0.done() {
            self.waiting = Waiting::default();
            exec().microtask(self.waiting.0.job());
        }
        self.waiting.0.poll(cx)
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        if !self.waiting.0.done()
            && let Some(exec) = current()
        {
            let removed = exec.timers.borrow_mut().remove(self.after, self.key);
            drop(removed);
        }
    }
}

/// `clearTimeout` and `clearInterval` are [`TimerHandle::clear`].
#[derive(Clone)]
pub struct TimerHandle {
    task: u64,
    timer: Rc<Timer>,
}

/// What a handle and its task share.
struct Timer {
    /// The wait of the timer that is armed now.
    wait: RefCell<Wait>,
    unref: Cell<bool>,
    cleared: Cell<bool>,
}

impl Timer {
    fn of(sleep: &Sleep) -> Rc<Timer> {
        Rc::new(Timer {
            wait: RefCell::new(sleep.waiting.0.clone()),
            unref: Cell::new(false),
            cleared: Cell::new(false),
        })
    }

    fn rearmed(&self, sleep: &Sleep) {
        if self.unref.get() {
            sleep.waiting.0.unref();
        }
        self.wait.replace(sleep.waiting.0.clone());
    }
}

impl TimerHandle {
    pub fn clear(&self) {
        self.timer.cleared.set(true);
        if let Some(exec) = current() {
            exec.remove_task(self.task);
        }
    }

    /// `unref()`: [`crate::idle`] does not wait for this timer.
    pub fn unref(&self) {
        self.timer.unref.set(true);
        self.timer.wait.borrow().unref();
    }
}

pub fn set_timeout(ms: f64, callback: impl FnOnce() + 'static) -> TimerHandle {
    let sleep = sleep(ms);
    let timer = Timer::of(&sleep);
    let task = exec().spawn(Box::pin(async move {
        sleep.await;
        callback();
    }));
    TimerHandle { task, timer }
}

/// `setInterval`: after each callback the timer is armed again, counting from just before that
/// callback, behind what the callback armed.
pub fn set_interval(ms: f64, mut callback: impl FnMut() + 'static) -> TimerHandle {
    let after = delay(ms);
    let mut next = sleep(ms);
    let timer = Timer::of(&next);
    let shared = timer.clone();
    let task = exec().spawn(Box::pin(async move {
        loop {
            next.await;
            let Some(started) = current().map(|exec| exec.now_ms()) else {
                return;
            };
            callback();
            if shared.cleared.get() {
                return;
            }
            next = armed(&exec(), after, started);
            shared.rearmed(&next);
        }
    }));
    TimerHandle { task, timer }
}
