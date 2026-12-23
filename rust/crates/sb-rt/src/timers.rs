//! Node's timers: the time is read in whole milliseconds as a timer is armed, timers of one
//! delay stand in one list, and a list whose head is due fires everything due in it before the
//! next list is looked at.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use crate::exec::{current, exec};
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

    pub(crate) fn next_expiry(&self) -> Option<u64> {
        self.order.first().map(|&(expiry, ..)| expiry)
    }
}

/// `new Promise(resolve => setTimeout(resolve, ms))`, armed by this call.
pub fn sleep(ms: f64) -> Sleep {
    // Node's clamp, and then it cuts the fraction off.
    let after = sb_js::timer_delay(ms) as u64;
    let exec = exec();
    let (key, waiting) = (exec.id(), Waiting::default());
    exec.arm(after, key, waiting.0.clone());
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

/// `clearTimeout` is [`TimerHandle::clear`].
#[derive(Clone)]
pub struct TimerHandle(u64);

impl TimerHandle {
    pub fn clear(&self) {
        if let Some(exec) = current() {
            exec.remove_task(self.0);
        }
    }
}

pub fn set_timeout(ms: f64, callback: impl FnOnce() + 'static) -> TimerHandle {
    let timer = sleep(ms);
    TimerHandle(exec().spawn(Box::pin(async move {
        timer.await;
        callback();
    })))
}
