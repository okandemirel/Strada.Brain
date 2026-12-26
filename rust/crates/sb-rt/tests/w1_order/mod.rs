//! The programs of the ordering cases: queues, locks and timers.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_rt::agent_core::control::clock::{Clock, FakeClock, SystemClock};
use sb_rt::agents::multi::project_mutation_queue::with_project_mutation;
use sb_rt::channels::single_flight_cache::SingleFlightCache;
use sb_rt::common::asking_a_person::{Deadline, start_deadline, while_asking_a_person};
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::vault::async_lock::AsyncLock;
use sb_rt::{Task, TimerHandle, set_immediate, set_interval, set_timeout, sleep, start, yield_now};

use crate::w1::{
    Trace, arg, busy, counter, drain, get, immediates, items, number, say, text, tick, whole,
};

/// Runs a program on the kernel and hands back what it said.
fn traced<F: Future<Output = ()> + 'static>(
    program: impl FnOnce(Trace) -> F + 'static,
) -> Vec<String> {
    let out = Trace::default();
    let trace = out.clone();
    sb_rt::run(async move { program(trace).await }).unwrap();
    out.borrow().clone()
}

// setInterval.

struct Timers {
    out: Trace,
    handles: RefCell<HashMap<String, TimerHandle>>,
    /// Every time of the case is this many times as long: the order stays what it is.
    slower: f64,
}

impl Timers {
    fn clear(&self, name: &str) {
        let handle = self.handles.borrow().get(name).cloned();
        if let Some(handle) = handle {
            handle.clear();
        }
    }
}

fn timer_step(world: &Rc<Timers>, who: &str, step: &Value) {
    let (a, b, c) = (
        arg(step, 1).clone(),
        arg(step, 2).clone(),
        arg(step, 3).clone(),
    );
    let who = who.to_owned();
    match text(arg(step, 0)).as_str() {
        "log" => say(&world.out, format!("{who} {}", text(&a))),
        "interval" => {
            let (name, inner) = (text(&a), world.clone());
            let own = name.clone();
            let mut fired = 0;
            let handle = set_interval(number(&b) * world.slower, move || {
                fired += 1;
                say(&inner.out, format!("{own} fire {fired}"));
                for step in items(get(&c, &fired.to_string())) {
                    timer_step(&inner, &own, step);
                }
            });
            world.handles.borrow_mut().insert(name, handle);
        }
        "timeout" => {
            let (name, inner) = (text(&a), world.clone());
            let own = name.clone();
            let handle = set_timeout(number(&b) * world.slower, move || {
                say(&inner.out, format!("{own} timeout"));
                for step in items(&c) {
                    timer_step(&inner, &own, step);
                }
            });
            world.handles.borrow_mut().insert(name, handle);
        }
        "clear" => world.clear(&text(&a)),
        "unref" => world.handles.borrow()[&text(&a)].unref(),
        "micro" => {
            let out = world.out.clone();
            start(async move {
                yield_now().await;
                say(&out, format!("{who} micro"));
            });
        }
        "immediate" => {
            let out = world.out.clone();
            start(async move {
                set_immediate().await;
                say(&out, format!("{who} immediate"));
            });
        }
        "busy" => busy(number(&a) * world.slower),
        other => panic!("no such step: {other}"),
    }
}

pub fn interval(spec: &Value, slower: f64) -> Vec<String> {
    let spec = spec.clone();
    traced(move |out| async move {
        let world = Rc::new(Timers {
            out,
            handles: RefCell::default(),
            slower,
        });
        for step in items(get(&spec, "steps")) {
            timer_step(&world, "main", step);
        }
        sleep(number(get(&spec, "wait")) * slower).await;
        let handles: Vec<TimerHandle> = world.handles.borrow().values().cloned().collect();
        for handle in handles {
            handle.clear();
        }
        immediates(4).await;
    })
}

// Promise.all.

pub fn all_of(spec: &Value) -> Vec<String> {
    let spec = spec.clone();
    traced(move |out| async move {
        let mut tasks = Vec::new();
        for (i, item) in items(get(&spec, "items")).iter().enumerate() {
            let task: Task<Result<usize, String>> = Task::pending();
            let (settle, trace) = (task.clone(), out.clone());
            let fail = get(item, "fail").as_bool().unwrap_or(false);
            let finish = move || {
                say(&trace, format!("p{i} settles"));
                settle.settle(if fail {
                    Err(format!("boom {i}"))
                } else {
                    Ok(i)
                });
            };
            let (at, n) = (text(get(item, "at")), whole(get(item, "n")));
            if at == "now" {
                finish();
            } else {
                start(async move {
                    if at == "tick" {
                        start(tick(n)).await;
                    } else {
                        for _ in 0..n {
                            set_immediate().await;
                        }
                    }
                    finish();
                });
            }
            tasks.push(task);
        }
        let all = sb_rt::try_all(tasks);
        say(&out, "made");
        counter(out.clone(), 14);
        match all.await {
            Ok(values) => {
                let values: Vec<String> = values.iter().map(usize::to_string).collect();
                say(&out, format!("all ok {}", values.join(",")));
            }
            Err(error) => say(&out, format!("all err {error}")),
        }
        start(drain()).await;
    })
}

// The three FIFO locks.

enum Lock {
    Async(Rc<AsyncLock>),
    Hnsw(Rc<HnswWriteMutex>),
    Project(String),
}

struct Locks {
    out: Trace,
    locks: Vec<Lock>,
}

type Boxed = Pin<Box<dyn Future<Output = ()>>>;

async fn work(world: Rc<Locks>, name: String, body: Value) -> Result<String, String> {
    say(&world.out, format!("{name} in"));
    for step in items(&body) {
        let (op, a, b, c) = (text(arg(step, 0)), arg(step, 1), arg(step, 2), arg(step, 3));
        match op.as_str() {
            "tick" => start(tick(whole(a))).await,
            "immediate" => set_immediate().await,
            "sleep" => sleep(number(a)).await,
            "throw" => {
                say(&world.out, format!("{name} throws"));
                return Err(text(a));
            }
            "nested" => start(take(world.clone(), text(a), whole(b), c.clone())).await,
            "detach" => {
                start(take(world.clone(), text(a), whole(b), c.clone()));
            }
            other => panic!("no such step: {other}"),
        }
        say(&world.out, format!("{name} {op}"));
    }
    say(&world.out, format!("{name} out"));
    Ok(name)
}

fn take(world: Rc<Locks>, name: String, lock: u32, body: Value) -> Boxed {
    Box::pin(async move {
        say(&world.out, format!("{name} call"));
        let (inner, own) = (world.clone(), name.clone());
        let run = move || work(inner, own, body);
        let result = match &world.locks[lock as usize] {
            Lock::Async(lock) => {
                let lock = lock.clone();
                start(async move { lock.run(run).await })
                    .await
                    .unwrap_or_else(|reentrancy| Err(reentrancy.to_string()))
            }
            Lock::Hnsw(mutex) => {
                let mutex = mutex.clone();
                start(async move { mutex.with_lock(run).await }).await
            }
            Lock::Project(root) => {
                let root = root.clone();
                start(async move { with_project_mutation(&root, run).await }).await
            }
        };
        match result {
            Ok(value) => say(&world.out, format!("{name} ok {value}")),
            Err(error) => say(&world.out, format!("{name} err {error}")),
        }
    })
}

pub fn locks(spec: &Value) -> Vec<String> {
    let spec = spec.clone();
    traced(move |out| async move {
        let locks = items(get(&spec, "locks"))
            .iter()
            .map(|kind| match text(kind).as_str() {
                "async" => Lock::Async(Rc::new(AsyncLock::new())),
                "hnsw" => Lock::Hnsw(Rc::new(HnswWriteMutex::new())),
                project => Lock::Project(project.strip_prefix("project ").unwrap().to_owned()),
            })
            .collect();
        let world = Rc::new(Locks {
            out: out.clone(),
            locks,
        });
        counter(out, whole(get(&spec, "ticks")));
        for actor in items(get(&spec, "actors")) {
            let (world, actor) = (world.clone(), actor.clone());
            start(async move {
                start(tick(whole(get(&actor, "ticks")))).await;
                for _ in 0..whole(get(&actor, "immediates")) {
                    set_immediate().await;
                }
                if whole(get(&actor, "ms")) > 0 {
                    sleep(number(get(&actor, "ms"))).await;
                }
                start(take(
                    world,
                    text(get(&actor, "name")),
                    whole(get(&actor, "lock")),
                    get(&actor, "body").clone(),
                ))
                .await;
            });
        }
        start(drain()).await;
    })
}

// The single-flight cache.

struct Flight {
    out: Trace,
    now: Rc<Cell<f64>>,
    produced: Cell<u32>,
    cache: SingleFlightCache<String, String>,
}

fn call(world: &Rc<Flight>, name: String, how: Value) {
    say(&world.out, format!("{name} call"));
    let (inner, own) = (world.clone(), name.clone());
    let result = world.cache.run(move || {
        let n = inner.produced.get() + 1;
        inner.produced.set(n);
        say(&inner.out, format!("{own} produce {n}"));
        if *get(&how, "reenter") != Value::Undefined {
            call(&inner, format!("{own}'"), get(&how, "reenter").clone());
        }
        let outcome = text(get(&how, "outcome"));
        if outcome == "throw" {
            return Err(format!("thrown {n}"));
        }
        let (ticks, waits) = (whole(get(&how, "ticks")), whole(get(&how, "immediates")));
        let out = inner.out.clone();
        Ok(start(async move {
            for _ in 0..ticks {
                yield_now().await;
            }
            for _ in 0..waits {
                set_immediate().await;
            }
            say(&out, format!("{own} produced {n}"));
            if outcome == "err" {
                return Err(format!("failed {n}"));
            }
            Ok(format!("v{n}"))
        }))
    });
    match result {
        Err(error) => say(&world.out, format!("{name} threw {error}")),
        Ok(task) => {
            let out = world.out.clone();
            start(async move {
                match task.await {
                    Ok(value) => say(&out, format!("{name} ok {value}")),
                    Err(error) => say(&out, format!("{name} err {error}")),
                }
            });
        }
    }
}

pub fn flight(spec: &Value) -> Vec<String> {
    let spec = spec.clone();
    traced(move |out| async move {
        let now = Rc::new(Cell::new(0.0));
        let (clock, trace) = (now.clone(), out.clone());
        let cache = SingleFlightCache::with_clock(number(get(&spec, "ttl")), move || {
            say(&trace, format!("now {}", number_to_string(clock.get())));
            clock.get()
        });
        let world = Rc::new(Flight {
            out: out.clone(),
            now,
            produced: Cell::new(0),
            cache,
        });
        for event in items(get(&spec, "events")) {
            let a = arg(event, 1);
            match text(arg(event, 0)).as_str() {
                "call" => call(&world, text(a), arg(event, 2).clone()),
                "now" => world.now.set(number(a)),
                "clear" => world.cache.clear(),
                "tick" => start(tick(whole(a))).await,
                "immediate" => set_immediate().await,
                "count" => counter(out.clone(), whole(a)),
                other => panic!("no such event: {other}"),
            }
        }
        start(drain()).await;
    })
}

// Deadlines.

struct Asking {
    out: Trace,
    from: f64,
    deadlines: RefCell<HashMap<String, Rc<Deadline>>>,
}

impl Asking {
    fn at(&self) -> String {
        number_to_string(sb_rt::date_now() - self.from)
    }

    fn deadline(self: &Rc<Self>, name: String, ms: f64) -> Rc<Deadline> {
        let (world, own) = (self.clone(), name.clone());
        let deadline = Rc::new(start_deadline(ms, move || {
            say(&world.out, format!("{own} expired at {}", world.at()));
        }));
        self.deadlines.borrow_mut().insert(name, deadline.clone());
        deadline
    }
}

type Body = Pin<Box<dyn Future<Output = Result<(), String>>>>;

fn body(world: Rc<Asking>, steps: Value) -> Body {
    Box::pin(async move {
        for step in items(&steps) {
            let (a, b, c) = (arg(step, 1), arg(step, 2), arg(step, 3));
            match text(arg(step, 0)).as_str() {
                "sleep" => sleep(number(a)).await,
                "deadline" => {
                    let deadline = world.deadline(text(a), number(b));
                    let (inner, steps) = (world.clone(), c.clone());
                    deadline.run(|| start(body(inner, steps))).await?;
                }
                "arm" => {
                    world.deadline(text(a), number(b));
                }
                "ask" => {
                    say(&world.out, format!("ask at {}", world.at()));
                    let (inner, steps) = (world.clone(), a.clone());
                    let asked = start(while_asking_a_person(move || body(inner, steps))).await;
                    if let Err(error) = asked {
                        say(&world.out, format!("ask failed {error}"));
                    }
                    say(&world.out, format!("answered at {}", world.at()));
                }
                "clear" => {
                    let deadline = world.deadlines.borrow().get(&text(a)).cloned();
                    if let Some(deadline) = deadline {
                        deadline.clear();
                    }
                }
                "par" => {
                    let all = items(a)
                        .iter()
                        .map(|steps| start(body(world.clone(), steps.clone())))
                        .collect();
                    sb_rt::try_all(all).await?;
                }
                "detach" => {
                    let task = start(body(world.clone(), a.clone()));
                    let world = world.clone();
                    start(async move {
                        if let Err(error) = task.await {
                            let at = world.at();
                            say(&world.out, format!("detached failed {error} at {at}"));
                        }
                    });
                }
                "throw" => return Err(text(a)),
                other => panic!("no such step: {other}"),
            }
        }
        Ok(())
    })
}

pub fn deadline(spec: &Value) -> Vec<String> {
    let spec = spec.clone();
    traced(move |out| async move {
        sb_rt::use_virtual_time();
        let world = Rc::new(Asking {
            out,
            from: sb_rt::date_now(),
            deadlines: RefCell::default(),
        });
        let task = start(body(world.clone(), get(&spec, "steps").clone()));
        start(async move {
            match task.await {
                Ok(()) => say(&world.out, format!("done at {}", world.at())),
                Err(error) => say(&world.out, format!("failed {error} at {}", world.at())),
            }
        });
        sleep(20_000.0).await;
    })
}

// Clocks.

struct Clocks<C> {
    out: Trace,
    clock: C,
    handles: RefCell<Vec<Option<sb_rt::agent_core::control::clock::TimerHandle>>>,
}

fn clock_step<C: Clock + 'static>(world: &Rc<Clocks<C>>, step: &Value, fake: Option<&FakeClock>) {
    let (a, b) = (arg(step, 1), arg(step, 2).clone());
    match text(arg(step, 0)).as_str() {
        "set" => {
            let index = world.handles.borrow().len();
            world.handles.borrow_mut().push(None);
            let (inner, shown) = (world.clone(), fake.cloned());
            let handle = world.clock.set_timer(
                number(a),
                Box::new(move || {
                    let at = shown.as_ref().map_or_else(String::new, |clock| {
                        format!(" at {}", number_to_string(clock.now()))
                    });
                    say(&inner.out, format!("fire {index}{at}"));
                    for step in items(&b) {
                        clock_step(&inner, step, shown.as_ref());
                    }
                }),
            );
            world.handles.borrow_mut()[index] = Some(handle);
            say(&world.out, format!("set {index} id {}", handle.id));
        }
        "clear" => {
            let handle = world.handles.borrow().get(whole(a) as usize).copied();
            if let Some(handle) = handle.flatten() {
                world.clock.clear_timer(handle);
            }
        }
        "busy" => busy(number(a)),
        op => {
            let fake = fake.unwrap();
            let shown = |clock: &FakeClock| number_to_string(clock.now());
            match op {
                "advance" => {
                    fake.advance(number(a));
                    say(&world.out, format!("advanced to {}", shown(fake)));
                }
                "now" => say(&world.out, format!("now {}", shown(fake))),
                _ => say(&world.out, format!("pending {}", fake.pending_timers())),
            }
        }
    }
}

pub fn fake_clock(spec: &Value) -> Vec<String> {
    let start_at = get(spec, "start");
    let clock = FakeClock::new(if *start_at == Value::Undefined {
        0.0
    } else {
        number(start_at)
    });
    let world = Rc::new(Clocks {
        out: Trace::default(),
        clock: clock.clone(),
        handles: RefCell::default(),
    });
    for step in items(get(spec, "steps")) {
        clock_step(&world, step, Some(&clock));
    }
    say(
        &world.out,
        format!(
            "end {} {}",
            number_to_string(clock.now()),
            clock.pending_timers()
        ),
    );
    world.out.borrow().clone()
}

pub fn system_clock(spec: &Value) -> Vec<String> {
    let spec = spec.clone();
    traced(move |out| async move {
        let world = Rc::new(Clocks {
            out,
            clock: SystemClock::new(),
            handles: RefCell::default(),
        });
        for step in items(get(&spec, "steps")) {
            clock_step(&world, step, None);
        }
        sleep(150.0).await;
    })
}
