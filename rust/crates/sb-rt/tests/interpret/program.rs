use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use sb_js::json::Value;
use sb_rt::{Task, race, set_immediate, set_timeout, sleep, start, yield_now};

use super::{Trace, arg, drain, items, number, say, text, whole};

struct World {
    out: Trace,
    tasks: Value,
    promises: RefCell<HashMap<String, Task<()>>>,
    /// Await `inline` calls as plain futures.
    inline: bool,
}

impl World {
    fn promise(&self, name: &str) -> Option<Task<()>> {
        self.promises.borrow().get(name).cloned()
    }

    fn keep(&self, name: String, task: Task<()>) {
        self.promises.borrow_mut().insert(name, task);
    }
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
        "race" => {
            let (names, tasks): (Vec<String>, Vec<Task<()>>) = items(first)
                .iter()
                .filter_map(|name| Some((text(name), world.promise(&text(name))?)))
                .unzip();
            if names.is_empty() {
                return;
            }
            // `p.then(() => name)` for each, as the recording does: a promise a tick behind.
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
            let won = race(named).await;
            format!("{who} raced {}", names[won.value])
        }
        other => panic!("no such step: {other}"),
    };
    say(&world.out, line);
}

pub fn program(input: &Value, inline: bool) -> Vec<String> {
    let world = Rc::new(World {
        out: Trace::default(),
        tasks: input.get("tasks").cloned().unwrap_or(Value::Null),
        promises: RefCell::default(),
        inline,
    });
    let out = world.out.clone();
    let main = input.get("main").map(items).unwrap_or_default().to_vec();
    sb_rt::run(async move {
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
