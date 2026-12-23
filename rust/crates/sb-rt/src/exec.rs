//! The spine's scheduler: Node's two queues on top of a tokio `current_thread` runtime.
//!
//! A wake that comes from a task being polled is a microtask: it runs before anything from the
//! outside, in wake order. A wake from outside (a socket, a timer, another thread, a task a
//! library spawned on tokio) is a macrotask: one at a time, with the microtasks drained after
//! each. Tokio's own `LocalSet` cannot give this order: it queues a new task when it is spawned,
//! so two tasks resume in the order they were started, not the order their awaits settled. It is
//! here only for the libraries that need one.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use tokio::time::Instant;

use crate::Thrown;
use crate::ambient::{self, Ambient};
use crate::task::Task;

type Job = Pin<Box<dyn Future<Output = ()>>>;
type Panic = Box<dyn std::any::Any + Send>;

const IDLE: u8 = 0;
const MACRO: u8 = 1;
const MICRO: u8 = 2;

thread_local! {
    static CURRENT: RefCell<Option<Rc<Exec>>> = const { RefCell::new(None) };
    /// Set while a task of this thread is being polled: what wakes then is a microtask.
    static IN_TASK: Cell<bool> = const { Cell::new(false) };
    /// Set while the driver runs. What is queued or armed outside it has to wake it.
    static IN_DRIVER: Cell<bool> = const { Cell::new(false) };
}

#[derive(Default)]
struct Queues {
    micro: VecDeque<u64>,
    macros: VecDeque<u64>,
    driver: Option<Waker>,
}

/// The part a waker needs, which may be on another thread.
#[derive(Default)]
struct Shared(Mutex<Queues>);

impl Shared {
    fn queues(&self) -> MutexGuard<'_, Queues> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For a queue or a timer changed while the driver may be asleep: by a library's task, or
    /// from another thread.
    fn wake_driver(&self) {
        if IN_DRIVER.get() {
            return;
        }
        let driver = self.queues().driver.clone();
        if let Some(driver) = driver {
            driver.wake();
        }
    }
}

struct TaskWaker {
    id: u64,
    /// The queue the task stands in, so that it stands in one only.
    queued: AtomicU8,
    shared: Arc<Shared>,
}

impl Wake for TaskWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let inside = IN_TASK.get();
        let kind = if inside { MICRO } else { MACRO };
        // A microtask wake moves a task that waits as a macrotask forward; the entry it leaves
        // behind no longer matches and is skipped.
        if self.queued.fetch_max(kind, Ordering::AcqRel) >= kind {
            return;
        }
        {
            let mut queues = self.shared.queues();
            let queue = if inside {
                &mut queues.micro
            } else {
                &mut queues.macros
            };
            queue.push_back(self.id);
        }
        self.shared.wake_driver();
    }
}

struct Entry {
    job: RefCell<Option<Job>>,
    waker: Arc<TaskWaker>,
    ambient: Ambient,
}

type RejectionHook = Box<dyn Fn(&str, &Thrown)>;

/// Who is told when something escapes a task.
pub struct Hooks {
    /// A detached task failed: Node's unhandled rejection. The count of the last 60 s and the
    /// storm rule are the shutdown handler's.
    pub rejection: RejectionHook,
    /// A listener of an abort signal threw: Node's `uncaughtException`.
    pub uncaught: Box<dyn Fn(&Thrown)>,
}

impl Default for Hooks {
    fn default() -> Self {
        Hooks {
            rejection: Box::new(|_, _| {}),
            uncaught: Box::new(|_| {}),
        }
    }
}

struct Exec {
    shared: Arc<Shared>,
    tasks: RefCell<HashMap<u64, Rc<Entry>>>,
    next: Cell<u64>,
    /// Keyed by deadline and age, which is the order Node fires timers in.
    timers: RefCell<BTreeMap<(Instant, u64), Waker>>,
    /// The time new timers count from: the start of this turn, as libuv's loop time.
    now: Cell<Instant>,
    idle: RefCell<Vec<Task<()>>>,
    panic: RefCell<Option<Panic>>,
    hooks: Hooks,
}

fn current() -> Option<Rc<Exec>> {
    CURRENT.with_borrow(Clone::clone)
}

fn exec() -> Rc<Exec> {
    // A kernel call outside `run` is a mistake in the composition, not something data causes.
    #[allow(clippy::expect_used)]
    current().expect("sb_rt: not inside run()")
}

impl Exec {
    fn id(&self) -> u64 {
        let id = self.next.get();
        self.next.set(id + 1);
        id
    }

    /// Takes the job and polls it once, on this stack.
    fn poll_entry(&self, entry: &Rc<Entry>) {
        let Some(mut job) = entry.job.borrow_mut().take() else {
            return;
        };
        let waker = Waker::from(entry.waker.clone());
        let was_in_task = IN_TASK.replace(true);
        let outer = ambient::enter(entry.ambient.clone());
        let polled = catch_unwind(AssertUnwindSafe(|| {
            job.as_mut().poll(&mut Context::from_waker(&waker))
        }));
        ambient::enter(outer);
        IN_TASK.set(was_in_task);
        match polled {
            Ok(Poll::Pending) => *entry.job.borrow_mut() = Some(job),
            Ok(Poll::Ready(())) => {
                self.tasks.borrow_mut().remove(&entry.waker.id);
            }
            Err(panic) => {
                self.tasks.borrow_mut().remove(&entry.waker.id);
                // Kept until the driver sees it: unwinding into the caller would let its own
                // cleanup catch what has to end the process.
                self.panic.borrow_mut().get_or_insert(panic);
            }
        }
    }

    fn spawn(&self, job: Job) -> u64 {
        let id = self.id();
        let entry = Rc::new(Entry {
            job: RefCell::new(Some(job)),
            waker: Arc::new(TaskWaker {
                id,
                queued: AtomicU8::new(IDLE),
                shared: self.shared.clone(),
            }),
            ambient: ambient::current(),
        });
        self.tasks.borrow_mut().insert(id, entry.clone());
        self.poll_entry(&entry);
        id
    }

    fn run_next(&self, kind: u8) -> bool {
        let id = {
            let mut queues = self.shared.queues();
            if kind == MICRO {
                queues.micro.pop_front()
            } else {
                queues.macros.pop_front()
            }
        };
        let Some(id) = id else { return false };
        let entry = self.tasks.borrow().get(&id).cloned();
        if let Some(entry) = entry
            && entry
                .waker
                .queued
                .compare_exchange(kind, IDLE, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            self.poll_entry(&entry);
        }
        true
    }

    fn fire_timers(&self) {
        let now = Instant::now();
        self.now.set(now);
        loop {
            let due = {
                let mut timers = self.timers.borrow_mut();
                match timers.first_key_value() {
                    Some((&(at, _), _)) if at <= now => timers.pop_first(),
                    _ => None,
                }
            };
            let Some((_, waker)) = due else { return };
            waker.wake();
        }
    }

    fn check_panic(&self) {
        let panic = self.panic.borrow_mut().take();
        if let Some(panic) = panic {
            resume_unwind(panic);
        }
    }
}

struct Driving;

impl Driving {
    fn enter() -> Driving {
        IN_DRIVER.set(true);
        Driving
    }
}

/// On a panic too.
impl Drop for Driving {
    fn drop(&mut self) {
        IN_DRIVER.set(false);
    }
}

/// Runs until the task has a value.
async fn drive<T: Clone + 'static>(exec: Rc<Exec>, root: Task<T>) -> T {
    let mut alarm = std::pin::pin!(tokio::time::sleep(Duration::ZERO));
    poll_fn(move |cx| {
        let _driving = Driving::enter();
        exec.shared.queues().driver = Some(cx.waker().clone());
        loop {
            exec.fire_timers();
            // Only what already waits: what arrives during this turn waits for the next one.
            let mut turn = exec.shared.queues().macros.len();
            loop {
                while exec.run_next(MICRO) {
                    exec.check_panic();
                }
                exec.check_panic();
                if let Some(value) = root.peek() {
                    return Poll::Ready(value);
                }
                if turn == 0 || !exec.run_next(MACRO) {
                    break;
                }
                turn -= 1;
            }
            let waiting = {
                let queues = exec.shared.queues();
                !queues.micro.is_empty() || !queues.macros.is_empty()
            };
            if waiting {
                // Let tokio look at its sockets before the next turn.
                let _ = std::pin::pin!(tokio::task::yield_now()).poll(cx);
                return Poll::Pending;
            }
            let next_timer = exec.timers.borrow().keys().next().map(|key| key.0);
            let Some(at) = next_timer else {
                let idle = std::mem::take(&mut *exec.idle.borrow_mut());
                if idle.is_empty() {
                    return Poll::Pending;
                }
                for task in idle {
                    task.settle(());
                }
                continue;
            };
            alarm.as_mut().reset(at);
            if alarm.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
        }
    })
    .await
}

/// Runs `main` on this thread until it returns. What is still pending then is dropped, as a
/// Node process drops it on exit.
pub fn run<T: Clone + 'static>(main: impl Future<Output = T> + 'static) -> std::io::Result<T> {
    run_with(Hooks::default(), main)
}

#[allow(clippy::disallowed_types)]
pub fn run_with<T: Clone + 'static>(
    hooks: Hooks,
    main: impl Future<Output = T> + 'static,
) -> std::io::Result<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let exec = Rc::new(Exec {
        shared: Arc::default(),
        tasks: RefCell::default(),
        next: Cell::new(0),
        timers: RefCell::default(),
        now: Cell::new(Instant::now()),
        idle: RefCell::default(),
        panic: RefCell::default(),
        hooks,
    });
    let outer = CURRENT.replace(Some(exec.clone()));
    let value = catch_unwind(AssertUnwindSafe(|| {
        // The set is for libraries that call `spawn_local`; its tasks wake ours as sockets do.
        // Unconstrained: tokio's cooperative budget would answer `Pending` for something that
        // is ready, and the task would resume out of order.
        tokio::task::LocalSet::new().block_on(
            &runtime,
            tokio::task::unconstrained(async {
                let root = start(main);
                exec.check_panic();
                drive(exec.clone(), root).await
            }),
        )
    }));
    // Dropped while the kernel is still current: a future may clear a timer as it goes.
    let left = std::mem::take(&mut *exec.tasks.borrow_mut());
    for entry in left.values() {
        let job = entry.job.borrow_mut().take();
        drop(job);
    }
    drop(runtime);
    CURRENT.set(outer);
    value.or_else(|panic| resume_unwind(panic))
}

/// An async function called and not awaited yet: it runs on the caller's stack up to its first
/// await, then goes on by itself.
pub fn start<T: Clone + 'static>(future: impl Future<Output = T> + 'static) -> Task<T> {
    let task = Task::pending();
    let settle = task.clone();
    exec().spawn(Box::pin(async move { settle.settle(future.await) }));
    task
}

/// [`start`] for work nobody awaits: a failure is reported as an unhandled rejection.
pub fn detach(name: &'static str, future: impl Future<Output = Result<(), Thrown>> + 'static) {
    let exec = exec();
    let hooks = Rc::downgrade(&exec);
    exec.spawn(Box::pin(async move {
        if let Err(thrown) = future.await
            && let Some(exec) = hooks.upgrade()
        {
            (exec.hooks.rejection)(name, &thrown);
        }
    }));
}

/// Reports what an event listener threw, after the code that is running now.
pub(crate) fn uncaught(thrown: Thrown) {
    let Some(exec) = current() else { return };
    let hooks = Rc::downgrade(&exec);
    exec.spawn(Box::pin(async move {
        yield_now().await;
        if let Some(exec) = hooks.upgrade() {
            (exec.hooks.uncaught)(&thrown);
        }
    }));
}

/// One microtask: `await Promise.resolve()`.
pub fn yield_now() -> impl Future<Output = ()> {
    let mut yielded = false;
    poll_fn(move |cx| {
        if std::mem::replace(&mut yielded, true) {
            return Poll::Ready(());
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    })
}

/// `setImmediate`: after everything that is queued now.
pub fn set_immediate() -> impl Future<Output = ()> {
    let mut queued = false;
    poll_fn(move |cx| {
        if std::mem::replace(&mut queued, true) {
            return Poll::Ready(());
        }
        // Woken as if from outside, which is the macrotask queue.
        let was_in_task = IN_TASK.replace(false);
        cx.waker().wake_by_ref();
        IN_TASK.set(was_in_task);
        Poll::Pending
    })
}

/// A wait that counts from the start of this turn of the loop, with Node's clamp of the delay.
pub fn sleep(ms: f64) -> Sleep {
    let delay = Duration::from_secs_f64(sb_js::timer_delay(ms) / 1000.0);
    Sleep {
        at: exec().now.get() + delay,
        key: None,
    }
}

pub struct Sleep {
    at: Instant,
    key: Option<(Instant, u64)>,
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let exec = exec();
        // Due only once the driver has taken it out, so that two timers fire in their order.
        if let Some(key) = self.key
            && !exec.timers.borrow().contains_key(&key)
        {
            self.key = None;
            return Poll::Ready(());
        }
        let key = match self.key {
            Some(key) => key,
            None => (self.at, exec.id()),
        };
        self.key = Some(key);
        exec.timers.borrow_mut().insert(key, cx.waker().clone());
        exec.shared.wake_driver();
        Poll::Pending
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        if let (Some(key), Some(exec)) = (self.key, current()) {
            exec.timers.borrow_mut().remove(&key);
        }
    }
}

/// `clearTimeout` is [`TimerHandle::clear`].
#[derive(Clone)]
pub struct TimerHandle(Option<u64>);

impl TimerHandle {
    pub fn clear(&self) {
        let (Some(id), Some(exec)) = (self.0, current()) else {
            return;
        };
        let entry = exec.tasks.borrow_mut().remove(&id);
        // A callback that clears its own timer is running and has no job to take.
        if let Some(entry) = entry {
            let job = entry.job.borrow_mut().take();
            drop(job);
        }
    }
}

pub fn set_timeout(ms: f64, callback: impl FnOnce() + 'static) -> TimerHandle {
    let timer = sleep(ms);
    TimerHandle(Some(exec().spawn(Box::pin(async move {
        timer.await;
        callback();
    }))))
}

/// Settles once nothing is queued and no timer is pending. Sockets may still be open: this is
/// for tests and for draining, not a proof that nothing more will happen.
pub fn idle() -> Task<()> {
    let task = Task::pending();
    let exec = exec();
    exec.idle.borrow_mut().push(task.clone());
    exec.shared.wake_driver();
    task
}
