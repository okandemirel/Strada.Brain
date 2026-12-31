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

    /// `clearTimeout`. The list that an `unref`ed timer leaves empty stays, as Node leaves it: a
    /// later timer of this delay stands in it, at its place in the order.
    fn remove(&mut self, after: u64, key: u64) -> Option<Wait> {
        let (_, wait) = self.lists.get_mut(&after)?.items.remove(&key)?;
        if !wait.is_unref() {
            self.sweep(after);
        }
        Some(wait)
    }

    /// Drops the list of this delay if it is empty.
    fn sweep(&mut self, after: u64) {
        if let Some(list) = self.lists.get(&after)
            && list.items.is_empty()
        {
            self.order.remove(&(list.expiry, list.id, after));
            self.lists.remove(&after);
        }
    }

    /// [`Timers::sweep`] after a timer of the list `id` fired, if that is still the list: its
    /// callback may have dropped it and started another.
    pub(crate) fn fired(&mut self, after: u64, id: u64) {
        if self.lists.get(&after).is_some_and(|list| list.id == id) {
            self.sweep(after);
        }
    }

    /// The next timer to fire at `now`, taken out, with its delay and its list. The list stays
    /// until [`Timers::fired`], so that its callback can append to it.
    pub(crate) fn due(&mut self, now: u64) -> Option<(u64, u64, Wait)> {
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
            let first = list.items.pop_first();
            return first.map(|(_, (_, wait))| (after, id, wait));
        }
    }

    /// The timers armed, `unref`ed ones too.
    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn len(&self) -> usize {
        self.lists.values().map(|list| list.items.len()).sum()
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

/// A wait of `ms` with the clock of a thread's sleep: a timer of the runtime may take 16 ms on
/// Windows, where Node's own timers come sooner.
#[cfg(windows)]
pub async fn fine_sleep(ms: u64) {
    let wait = std::time::Duration::from_millis(ms);
    let _ = tokio::task::spawn_blocking(move || std::thread::sleep(wait)).await;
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
    after: u64,
    /// The wait of the timer that is armed now.
    wait: RefCell<Wait>,
    unref: Cell<bool>,
    cleared: Cell<bool>,
    /// Its callback is running.
    firing: Cell<bool>,
}

impl Timer {
    fn of(sleep: &Sleep) -> Rc<Timer> {
        Rc::new(Timer {
            wait: RefCell::new(sleep.waiting.0.clone()),
            unref: Cell::new(false),
            cleared: Cell::new(false),
            firing: Cell::new(false),
            after: sleep.after,
        })
    }

    fn fire(&self, callback: impl FnOnce()) {
        self.firing.set(true);
        callback();
        self.firing.set(false);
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
        if self.timer.cleared.replace(true) {
            return;
        }
        if let Some(exec) = current() {
            exec.remove_task(self.task);
            // Cleared by its own callback, it takes its empty list with it: what the callback
            // arms after this starts a new one.
            if self.timer.firing.get() && !self.timer.unref.get() {
                exec.timers.borrow_mut().sweep(self.timer.after);
            }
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
    let shared = timer.clone();
    let task = exec().spawn(Box::pin(async move {
        sleep.await;
        shared.fire(callback);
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
            shared.fire(&mut callback);
            if shared.cleared.get() {
                return;
            }
            next = armed(&exec(), after, started);
            shared.rearmed(&next);
        }
    }));
    TimerHandle { task, timer }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// What fires, in order, when a timer of 40 ms arms another of 40 ms and, ten milliseconds
    /// of work later, one of 30 ms: two lists that expire together.
    fn armed_by_a_callback(clears_itself: bool, unref: bool) -> Vec<&'static str> {
        let fired: Rc<RefCell<Vec<&'static str>>> = Rc::default();
        let seen = fired.clone();
        crate::run(async move {
            crate::use_virtual_time();
            let own: Rc<RefCell<Option<TimerHandle>>> = Rc::default();
            let handle = own.clone();
            let timer = set_timeout(40.0, move || {
                if clears_itself {
                    handle.borrow().as_ref().unwrap().clear();
                }
                let log = seen.clone();
                set_timeout(40.0, move || log.borrow_mut().push("40"));
                crate::pass_virtual_time(10);
                let log = seen.clone();
                set_timeout(30.0, move || log.borrow_mut().push("30"));
            });
            if unref {
                timer.unref();
            }
            own.replace(Some(timer));
            sleep(200.0).await;
        })
        .unwrap();
        fired.take()
    }

    /// Node 26 gives these four orders.
    #[test]
    fn a_timer_cleared_by_its_own_callback_takes_its_list_with_it() {
        assert_eq!(armed_by_a_callback(false, false), ["30", "40"]);
        assert_eq!(armed_by_a_callback(true, false), ["40", "30"]);
        assert_eq!(armed_by_a_callback(false, true), ["30", "40"]);
        assert_eq!(armed_by_a_callback(true, true), ["30", "40"]);
    }
}
