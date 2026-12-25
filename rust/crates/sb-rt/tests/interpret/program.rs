use std::cell::RefCell;
use std::collections::HashMap;
use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::rc::Rc;

use sb_js::json::Value;
use sb_rt::{
    AbortController, AbortReason, Hooks, Task, Thrown, Won, abortable, detach, race, set_immediate,
    set_timeout, sleep, start, yield_now,
};

use super::{Trace, arg, drain, items, number, say, text, whole};

/// A race and the names that run in it.
type Raced = (Task<Won<usize>>, Vec<String>);

struct World {
    out: Trace,
    tasks: Value,
    promises: RefCell<HashMap<String, Task<()>>>,
    controllers: RefCell<HashMap<String, AbortController>>,
    races: RefCell<HashMap<String, Raced>>,
    /// Await `inline` calls as plain futures.
    inline: bool,
    clock: Clock,
}

impl World {
    fn promise(&self, name: &str) -> Option<Task<()>> {
        self.promises.borrow().get(name).cloned()
    }

    fn keep(&self, name: String, task: Task<()>) {
        self.promises.borrow_mut().insert(name, task);
    }

    fn controller(&self, name: String) -> AbortController {
        self.controllers
            .borrow_mut()
            .entry(name)
            .or_default()
            .clone()
    }

    /// `Promise.race` of `p.then(() => name)` for each name there is: a promise a tick behind.
    fn race(&self, names: &Value) -> Option<Raced> {
        let (names, tasks): (Vec<String>, Vec<Task<()>>) = items(names)
            .iter()
            .filter_map(|name| Some((text(name), self.promise(&text(name))?)))
            .unzip();
        if names.is_empty() {
            return None;
        }
        let named = tasks
            .into_iter()
            .enumerate()
            .map(|(at, task)| {
                let then: Task<usize> = Task::pending();
                let settle = then.clone();
                start(async move {
                    task.await;
                    settle.settle(at);
                });
                then
            })
            .collect();
        Some((race(named), names))
    }
}

/// Work that takes `ms` of the program's clock.
fn busy(clock: Clock, ms: f64) {
    if clock == Clock::Virtual {
        return sb_rt::pass_virtual_time(ms as u64);
    }
    let from = std::time::Instant::now();
    while from.elapsed().as_secs_f64() * 1000.0 < ms {}
}

/// The steps that do not wait. True if the step was one of them.
fn now(world: &Rc<World>, who: &str, step: &Value) -> bool {
    let (first, second) = (arg(step, 1), arg(step, 2));
    match text(arg(step, 0)).as_str() {
        "log" => say(&world.out, format!("{who} {}", text(first))),
        "defer" => world.keep(text(first), Task::pending()),
        "resolve" => {
            if let Some(promise) = world.promise(&text(first)) {
                promise.settle(());
            }
        }
        "start" => {
            let task = start(body(world.clone(), text(first)));
            world.keep(text(second), task);
        }
        "detach" => {
            start(body(world.clone(), text(first)));
        }
        "immediateDo" => {
            let (label, steps, inner) = (text(first), second.clone(), world.clone());
            // A `setImmediate` callback: what it does is done as it runs.
            start(async move {
                set_immediate().await;
                say(&inner.out, format!("{label} ran"));
                for step in items(&steps) {
                    now(&inner, &label, step);
                }
            });
        }
        "busy" => busy(world.clock, number(first)),
        "abort" => world.controller(text(first)).abort(AbortReason::Aborted),
        "fail" => {
            let message = text(first);
            detach("program", async move { Err(Thrown(message)) });
        }
        "boom" => {
            let label = text(first);
            let made = AbortController::new();
            made.signal()
                .add_listener(move |_| Err(Thrown(format!("{label} threw"))));
            made.abort(AbortReason::Aborted);
        }
        "outside" => {
            // Settled by a task a library spawned on tokio, as a library settles one.
            let promise = world.promise(&text(first));
            #[allow(clippy::disallowed_methods)]
            tokio::task::spawn_local(async move {
                if let Some(promise) = promise {
                    promise.settle(());
                }
            });
        }
        "raceNow" => {
            if let Some(made) = world.race(second) {
                world.races.borrow_mut().insert(text(first), made);
            }
        }
        "timer" => {
            let (label, steps, inner) = (text(second), arg(step, 3).clone(), world.clone());
            set_timeout(number(first), move || {
                say(&inner.out, format!("{label} fired"));
                for step in items(&steps) {
                    now(&inner, &label, step);
                }
            });
        }
        _ => return false,
    }
    true
}

fn body(world: Rc<World>, name: String) -> Pin<Box<dyn Future<Output = ()>>> {
    Box::pin(async move {
        let steps = world
            .tasks
            .get(name.as_str())
            .map(items)
            .unwrap_or_default();
        for step in steps {
            // `await wait(..)`: a call, so `start` and await, by the porting rule.
            start(wait(world.clone(), name.clone(), step.clone())).await;
        }
        say(&world.out, format!("{name} done"));
    })
}

async fn wait(world: Rc<World>, who: String, step: Value) {
    if now(&world, &who, &step) {
        return;
    }
    let op = text(arg(&step, 0));
    let first = arg(&step, 1);
    let line = match op.as_str() {
        "await" => {
            let Some(promise) = world.promise(&text(first)) else {
                return;
            };
            promise.await;
            format!("{who} got {}", text(first))
        }
        "call" | "inline" => {
            let call = body(world.clone(), text(first));
            if world.inline && op == "inline" {
                call.await;
            } else {
                start(call).await;
            }
            format!("{who} back from {}", text(first))
        }
        "yield" => {
            yield_now().await;
            format!("{who} yielded")
        }
        "immediate" => {
            set_immediate().await;
            format!("{who} immediate")
        }
        "sleep" => {
            sleep(number(first)).await;
            format!("{who} slept {}", whole(first))
        }
        "race" | "awaitRace" => {
            let made = if op == "race" {
                world.race(first)
            } else {
                world.races.borrow().get(&text(first)).cloned()
            };
            let Some((raced, names)) = made else {
                return;
            };
            let won = raced.await;
            format!("{who} raced {}", names[won.value])
        }
        "abortable" => {
            let Some(promise) = world.promise(&text(first)) else {
                return;
            };
            let controller = world.controller(text(arg(&step, 2)));
            match abortable(promise.into_future(), controller.signal()).await {
                Ok(()) => format!("{who} got {}", text(first)),
                Err(_) => format!("{who} gave up on {}", text(first)),
            }
        }
        "giveUpThen" => {
            // One function: the wait that is given up and the next one share a task.
            let (first, next) = (text(first), arg(&step, 3).clone());
            let Some(promise) = world.promise(&first) else {
                return;
            };
            let controller = world.controller(text(arg(&step, 2)));
            if abortable(promise.into_future(), controller.signal())
                .await
                .is_err()
            {
                say(&world.out, format!("{who} gave up on {first}"));
            }
            match world.promise(&text(&next)) {
                Some(next) => next.await,
                None => set_immediate().await,
            }
            format!("{who} went on")
        }
        other => panic!("no such step: {other}"),
    };
    say(&world.out, line);
}

/// Whose milliseconds a program counts. On the machine's, a run that is held up may pass a deadline
/// that the recording did not.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    Machine,
    Virtual,
}

pub fn program(input: &Value, inline: bool, clock: Clock) -> Vec<String> {
    let world = Rc::new(World {
        out: Trace::default(),
        tasks: input.get("tasks").cloned().unwrap_or(Value::Null),
        promises: RefCell::default(),
        controllers: RefCell::default(),
        races: RefCell::default(),
        inline,
        clock,
    });
    let out = world.out.clone();
    let main = input.get("main").map(items).unwrap_or_default().to_vec();
    let (failed, thrown_at) = (out.clone(), out.clone());
    let hooks = Hooks {
        rejection: Box::new(move |_, thrown| say(&failed, format!("unhandled {}", thrown.0))),
        uncaught: Box::new(move |thrown| say(&thrown_at, format!("uncaught {}", thrown.0))),
    };
    sb_rt::run_with(hooks, async move {
        if clock == Clock::Virtual {
            sb_rt::use_virtual_time();
        }
        start(async move {
            for step in &main {
                start(wait(world.clone(), "main".to_owned(), step.clone())).await;
            }
            say(&world.out, "main done");
        });
        drain().await;
    })
    .unwrap();
    out.take()
}
