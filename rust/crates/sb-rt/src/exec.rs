//! The spine's scheduler: Node's event loop on top of a tokio `current_thread` runtime.
//!
//! A turn fires the timers that are due, then what was woken from outside (a socket, another
//! thread, a task a library spawned on tokio), then the immediates queued before that phase
//! began. After each of these come the microtasks, in the order they were queued, with what
//! Node queues on `process.nextTick` and reports as unhandled around them. Tokio's own
//! `LocalSet` cannot give this order: it queues a new task when it is spawned, so two tasks
//! resume in the order they were started, not the order their awaits settled. It is here only
//! for the libraries that need one.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::time::Instant;

use crate::Thrown;
use crate::ambient::{self, Ambient};
use crate::queue::{Driving, IDLE, MICRO, OUTSIDE, Shared, TaskWaker, as_microtask};
use crate::task::Task;
use crate::timers::Timers;
use crate::wait::{Target, Wait};

type Work = Pin<Box<dyn Future<Output = ()>>>;
type Panic = Box<dyn std::any::Any + Send>;
/// A queued step that is not a woken task.
pub(crate) type Job = Box<dyn FnOnce(&Exec)>;

thread_local! {
    static CURRENT: RefCell<Option<Rc<Exec>>> = const { RefCell::new(None) };
}

struct Entry {
    work: RefCell<Option<Work>>,
    waker: Arc<TaskWaker>,
    handle: Waker,
    ambient: Ambient,
}

type RejectionHook = Box<dyn Fn(&str, &Thrown)>;

/// Who is told when something escapes a task. With no hooks of its own a run ends, as a Node
/// process with no handler does.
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
            rejection: Box::new(|name, thrown| {
                panic!("unhandled rejection in {name}: {}", thrown.0)
            }),
            uncaught: Box::new(|thrown| panic!("uncaught exception: {}", thrown.0)),
        }
    }
}

pub(crate) struct Exec {
    shared: Arc<Shared>,
    tasks: RefCell<BTreeMap<u64, Rc<Entry>>>,
    next: Cell<u64>,
    /// The task being polled.
    running: Cell<Option<u64>>,
    /// The microtasks that are not a woken task, by their place in the queue.
    jobs: RefCell<HashMap<u64, Job>>,
    immediates: RefCell<VecDeque<Job>>,
    next_ticks: RefCell<VecDeque<Job>>,
    rejections: RefCell<Vec<(&'static str, Thrown)>>,
    pub(crate) timers: RefCell<Timers>,
    /// Where the milliseconds of the timers count from.
    epoch: Instant,
    /// What the wall clock read at `epoch`.
    wall: f64,
    /// Set by [`use_virtual_time`]: the milliseconds since `epoch`, moved by timers only.
    frozen: Cell<Option<u64>>,
    /// Set by [`shift_wall_clock`]: what `date_now` adds to the wall clock.
    #[cfg(any(test, feature = "test-hooks"))]
    shift: Cell<f64>,
    idle: RefCell<Vec<Task<()>>>,
    panic: RefCell<Option<Panic>>,
    hooks: Hooks,
}

pub(crate) fn current() -> Option<Rc<Exec>> {
    CURRENT
        .try_with(|current| current.borrow().clone())
        .ok()
        .flatten()
}

pub(crate) fn exec() -> Rc<Exec> {
    // A kernel call outside `run` is a mistake in the composition, not something data causes.
    #[allow(clippy::expect_used)]
    current().expect("sb_rt: not inside run()")
}

/// A tick for a future that a test polls by hand.
pub(crate) async fn yield_outside_run() {
    let mut yielded = false;
    poll_fn(move |cx| {
        if std::mem::replace(&mut yielded, true) {
            return Poll::Ready(());
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await;
}

impl Exec {
    pub(crate) fn id(&self) -> u64 {
        let id = self.next.get();
        self.next.set(id + 1);
        id
    }

    pub(crate) fn now_ms(&self) -> u64 {
        if let Some(frozen) = self.frozen.get() {
            return frozen;
        }
        sb_js::test_clock::timers(
            u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX),
        )
    }

    /// A timer that counts from `now`, which may have passed.
    pub(crate) fn arm_at(&self, after: u64, now: u64, key: u64, wait: Wait) {
        self.timers.borrow_mut().insert(after, now, key, wait);
        self.shared.wake_driver();
    }

    pub(crate) fn microtask(&self, job: Job) {
        let id = self.id();
        self.jobs.borrow_mut().insert(id, job);
        self.shared.queues().micro.push_back(id);
        self.shared.wake_driver();
    }

    pub(crate) fn immediate(&self, job: Job) {
        self.immediates.borrow_mut().push_back(job);
        self.shared.wake_driver();
    }

    pub(crate) fn next_tick(&self, job: Job) {
        self.next_ticks.borrow_mut().push_back(job);
        self.shared.wake_driver();
    }

    fn reject(&self, name: &'static str, thrown: Thrown) {
        self.rejections.borrow_mut().push((name, thrown));
        self.shared.wake_driver();
    }

    /// The task whose own waker this is, if it is the one being polled.
    pub(crate) fn running(&self, waker: &Waker) -> Option<u64> {
        let id = self.running.get()?;
        let tasks = self.tasks.borrow();
        tasks.get(&id)?.handle.will_wake(waker).then_some(id)
    }

    /// A wait is over: whoever waits goes on.
    pub(crate) fn reach(&self, wait: &Wait) {
        match wait.finish() {
            Some(Target::Task(id)) => {
                let entry = self.tasks.borrow().get(&id).cloned();
                if let Some(entry) = entry {
                    self.poll_entry(&entry);
                }
            }
            Some(Target::Other(waker)) => as_microtask(|| waker.wake()),
            None => {}
        }
    }

    pub(crate) fn remove_task(&self, id: u64) {
        // Bound first: what the entry holds may call back into the kernel as it is dropped.
        let entry = self.tasks.borrow_mut().remove(&id);
        // A callback that removes its own task is running and has no work to take.
        if let Some(entry) = entry {
            let work = entry.work.borrow_mut().take();
            drop(work);
        }
    }

    /// Takes the work and polls it once, on this stack.
    fn poll_entry(&self, entry: &Rc<Entry>) {
        let Some(mut work) = entry.work.borrow_mut().take() else {
            return;
        };
        let outer_task = self.running.replace(Some(entry.waker.id));
        let outer = ambient::enter(entry.ambient.clone());
        // A task started by a task runs on its stack, and Node's is deeper than a thread's.
        let polled = stacker::maybe_grow(128 * 1024, 4 * 1024 * 1024, || {
            catch_unwind(AssertUnwindSafe(|| {
                as_microtask(|| work.as_mut().poll(&mut Context::from_waker(&entry.handle)))
            }))
        });
        ambient::enter(outer);
        self.running.set(outer_task);
        match polled {
            Ok(Poll::Pending) => *entry.work.borrow_mut() = Some(work),
            Ok(Poll::Ready(())) => self.remove_task(entry.waker.id),
            Err(panic) => {
                self.remove_task(entry.waker.id);
                // Kept until the driver sees it: unwinding into the caller would let its own
                // cleanup catch what has to end the process.
                self.panic.borrow_mut().get_or_insert(panic);
                self.shared.wake_driver();
            }
        }
    }

    pub(crate) fn spawn(&self, work: Work) -> u64 {
        let id = self.id();
        let waker = Arc::new(TaskWaker {
            id,
            queued: AtomicU8::new(IDLE),
            shared: self.shared.clone(),
        });
        let entry = Rc::new(Entry {
            work: RefCell::new(Some(work)),
            handle: Waker::from(waker.clone()),
            waker,
            ambient: ambient::current(),
        });
        self.tasks.borrow_mut().insert(id, entry.clone());
        self.poll_entry(&entry);
        id
    }

    /// Runs the head of the microtask queue or of the queue of outside wakes.
    fn run_next(&self, kind: u8) -> bool {
        let id = {
            let mut queues = self.shared.queues();
            if kind == MICRO {
                queues.micro.pop_front()
            } else {
                queues.outside.pop_front()
            }
        };
        let Some(id) = id else { return false };
        let job = self.jobs.borrow_mut().remove(&id);
        if let Some(job) = job {
            self.run_job(job);
            return true;
        }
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

    fn run_job(&self, job: Job) {
        as_microtask(|| job(self));
    }

    fn run_next_ticks(&self) {
        loop {
            let job = self.next_ticks.borrow_mut().pop_front();
            let Some(job) = job else { return };
            self.run_job(job);
            self.check_panic();
        }
    }

    /// Node's `processTicksAndRejections`: the ticks, then every microtask, again while there
    /// are ticks, then the unhandled rejections, and all of it again. Code that runs as a
    /// microtask already (`macrotask` false) has the microtasks first.
    fn checkpoint(&self, macrotask: bool) {
        let mut ticks = macrotask;
        loop {
            self.check_panic();
            if ticks {
                self.run_next_ticks();
            }
            ticks = true;
            while self.run_next(MICRO) {
                self.check_panic();
            }
            if !self.next_ticks.borrow().is_empty() {
                continue;
            }
            let rejected = std::mem::take(&mut *self.rejections.borrow_mut());
            if rejected.is_empty() {
                return;
            }
            for (name, thrown) in rejected {
                as_microtask(|| (self.hooks.rejection)(name, &thrown));
            }
        }
    }

    /// Nothing waits for its turn.
    fn quiet(&self) -> bool {
        let queued = {
            let queues = self.shared.queues();
            queues.micro.is_empty() && queues.outside.is_empty()
        };
        queued
            && self.immediates.borrow().is_empty()
            && self.next_ticks.borrow().is_empty()
            && self.rejections.borrow().is_empty()
    }

    fn check_panic(&self) {
        let panic = self.panic.borrow_mut().take();
        if let Some(panic) = panic {
            resume_unwind(panic);
        }
    }

    /// One turn of the loop, after what was left by the code that ran outside it.
    fn turn<T: Clone + 'static>(&self, root: &Task<T>, macrotask: bool) -> Option<T> {
        self.checkpoint(macrotask);
        if root.is_settled() {
            return root.peek();
        }
        let now = self.now_ms();
        loop {
            let due = self.timers.borrow_mut().due(now);
            let Some((after, list, wait)) = due else {
                break;
            };
            self.reach(&wait);
            self.timers.borrow_mut().fired(after, list);
            self.checkpoint(true);
            if root.is_settled() {
                return root.peek();
            }
        }
        // Only what already waits: what arrives during a phase waits for the next one.
        // Bound first: a lock taken in the range would be held over the loop.
        let outside = self.shared.queues().outside.len();
        for _ in 0..outside {
            self.run_next(OUTSIDE);
            self.checkpoint(true);
            if root.is_settled() {
                return root.peek();
            }
        }
        let immediates = self.immediates.borrow().len();
        for _ in 0..immediates {
            let job = self.immediates.borrow_mut().pop_front();
            if let Some(job) = job {
                self.run_job(job);
            }
            self.checkpoint(true);
            if root.is_settled() {
                return root.peek();
            }
        }
        None
    }
}

/// Runs until the task has a value.
async fn drive<T: Clone + 'static>(exec: Rc<Exec>, root: Task<T>) -> T {
    let mut alarm = std::pin::pin!(tokio::time::sleep(Duration::ZERO));
    // The first turn follows `main`, which ran as a microtask.
    let mut macrotask = false;
    poll_fn(move |cx| {
        let _driving = Driving::enter();
        exec.shared.queues().driver = Some(cx.waker().clone());
        loop {
            let value = exec.turn(&root, std::mem::replace(&mut macrotask, true));
            if let Some(value) = value {
                return Poll::Ready(value);
            }
            if !exec.quiet() {
                // Let tokio look at its sockets before the next turn.
                let _ = std::pin::pin!(tokio::task::yield_now()).poll(cx);
                return Poll::Pending;
            }
            if !exec.idle.borrow().is_empty() && !exec.timers.borrow().has_ref() {
                let idle = std::mem::take(&mut *exec.idle.borrow_mut());
                for task in idle {
                    task.settle(());
                }
                continue;
            }
            let next_timer = exec.timers.borrow().next_expiry();
            let Some(at) = next_timer else {
                return Poll::Pending;
            };
            if let Some(now) = exec.frozen.get() {
                exec.frozen.set(Some(now.max(at)));
                continue;
            }
            let at = sb_js::test_clock::unmoved(at);
            alarm.as_mut().reset(exec.epoch + Duration::from_millis(at));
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
    // Read before the runtime starts its clock, so that a timer's millisecond has begun on it
    // too when the alarm rings and the alarm is not a millisecond late.
    let epoch = Instant::now();
    note_process_start();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let exec = Rc::new(Exec {
        shared: Arc::default(),
        tasks: RefCell::default(),
        next: Cell::new(0),
        running: Cell::new(None),
        jobs: RefCell::default(),
        immediates: RefCell::default(),
        next_ticks: RefCell::default(),
        rejections: RefCell::default(),
        timers: RefCell::default(),
        epoch,
        wall: system_now(),
        frozen: Cell::default(),
        #[cfg(any(test, feature = "test-hooks"))]
        shift: Cell::default(),
        idle: RefCell::default(),
        panic: RefCell::default(),
        hooks,
    });
    #[cfg(any(test, feature = "test-hooks"))]
    drivers().push(Arc::downgrade(&exec.shared));
    let outer = CURRENT.replace(Some(exec.clone()));
    let chain = ambient::current();
    let value = catch_unwind(AssertUnwindSafe(|| {
        // The set is for libraries that call `spawn_local`; its tasks wake ours as sockets do.
        // Unconstrained: tokio's cooperative budget would answer `Pending` for something that
        // is ready, and the task would resume out of order.
        tokio::task::LocalSet::new().block_on(
            &runtime,
            tokio::task::unconstrained(async {
                let root = start(main);
                drive(exec.clone(), root).await
            }),
        )
    }));
    // Dropped while the kernel is still current, oldest first: a future may clear a timer as it
    // goes.
    let left = std::mem::take(&mut *exec.tasks.borrow_mut());
    for entry in left.values() {
        let work = entry.work.borrow_mut().take();
        drop(work);
    }
    let jobs = std::mem::take(&mut *exec.jobs.borrow_mut());
    let immediates = std::mem::take(&mut *exec.immediates.borrow_mut());
    let ticks = std::mem::take(&mut *exec.next_ticks.borrow_mut());
    let timers = std::mem::take(&mut *exec.timers.borrow_mut());
    drop((left, jobs, immediates, ticks, timers));
    drop(runtime);
    ambient::enter(chain);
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

/// [`start`] for work nobody awaits: a failure is reported as an unhandled rejection, once the
/// microtasks queued by then have run.
pub fn detach(name: &'static str, future: impl Future<Output = Result<(), Thrown>> + 'static) {
    exec().spawn(Box::pin(async move {
        if let Err(thrown) = future.await
            && let Some(exec) = current()
        {
            exec.reject(name, thrown);
        }
    }));
}

/// Reports what an event listener threw, as `process.nextTick` would.
pub fn uncaught(thrown: Thrown) {
    let Some(exec) = current() else { return };
    let chain = ambient::current();
    exec.next_tick(Box::new(move |exec| {
        let outer = ambient::enter(chain);
        (exec.hooks.uncaught)(&thrown);
        ambient::enter(outer);
    }));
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

/// The executors a moved clock has to wake, which may be on other threads.
#[cfg(any(test, feature = "test-hooks"))]
fn drivers() -> std::sync::MutexGuard<'static, Vec<std::sync::Weak<Shared>>> {
    static DRIVERS: std::sync::Mutex<Vec<std::sync::Weak<Shared>>> =
        std::sync::Mutex::new(Vec::new());
    DRIVERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// For the daemon comparison: moves the clock as `sb_js::test_clock::set` says and wakes every
/// executor, as a machine that slept does. May be called from any thread.
#[cfg(feature = "test-hooks")]
pub fn move_clock(wall_offset: i64, jumped: u64) {
    sb_js::test_clock::set(wall_offset, jumped);
    drivers().retain(|driver| {
        let Some(driver) = driver.upgrade() else {
            return false;
        };
        driver.wake_driver();
        true
    });
}

static PROCESS_START: OnceLock<std::time::Instant> = OnceLock::new();

fn note_process_start() -> std::time::Instant {
    *PROCESS_START.get_or_init(std::time::Instant::now)
}

/// `process.uptime()`, in seconds, counted from the first [`run`].
pub fn process_uptime() -> f64 {
    note_process_start().elapsed().as_secs_f64()
}

fn system_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

/// `Date.now()`, which follows the timers under [`use_virtual_time`].
pub fn date_now() -> f64 {
    let now = current()
        .and_then(|exec| {
            let frozen = exec.frozen.get()?;
            Some(exec.wall + frozen as f64)
        })
        .unwrap_or_else(|| sb_js::test_clock::wall(system_now()));
    #[cfg(any(test, feature = "test-hooks"))]
    let now = now + current().map_or(0.0, |exec| exec.shift.get());
    now
}

/// For tests: `vi.setSystemTime` with a clock that goes on. From here on [`date_now`] on this
/// executor reads `ms` later than it did; no timer moves.
#[cfg(any(test, feature = "test-hooks"))]
pub fn shift_wall_clock(ms: f64) {
    let exec = exec();
    exec.shift.set(exec.shift.get() + ms);
}

/// For tests: how many timers are armed, as `vi.getTimerCount()` counts them.
#[cfg(any(test, feature = "test-hooks"))]
pub fn pending_timer_count() -> usize {
    exec().timers.borrow().len()
}

/// For tests: from here on the time stands still while anything can run, and jumps to the next
/// timer when nothing can.
pub fn use_virtual_time() {
    let exec = exec();
    let now = exec.now_ms();
    exec.frozen.set(Some(now));
}

/// For tests, after [`use_virtual_time`]: work that takes `ms`.
pub fn pass_virtual_time(ms: u64) {
    let exec = exec();
    exec.frozen.set(exec.frozen.get().map(|now| now + ms));
}
