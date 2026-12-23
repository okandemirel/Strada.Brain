use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_js::json::Value;
use sb_rt::{Bus, BusListener, Event, Handled, NodeEmitter, Task, Thrown, set_immediate, start};

use super::{Trace, arg, drain, items, number, say, text, whole};

struct Number {
    name: &'static str,
    value: String,
}

impl Event for Number {
    fn name(&self) -> &'static str {
        self.name
    }
}

fn name(value: &Value) -> &'static str {
    match text(value).as_str() {
        "a" => "a",
        "b" => "b",
        "c" => "c",
        _ => "none",
    }
}

#[derive(Default)]
struct Emitting {
    out: Trace,
    emitter: NodeEmitter<Number>,
    listeners: RefCell<HashMap<String, (&'static str, u64)>>,
}

fn emit_step(world: &Rc<Emitting>, step: &Value) -> Result<(), Thrown> {
    let (first, second) = (arg(step, 1), arg(step, 2));
    match text(arg(step, 0)).as_str() {
        op @ ("on" | "once") => {
            let (event, label, actions) = (name(first), text(second), arg(step, 3).clone());
            let (inner, said) = (Rc::downgrade(world), label.clone());
            let listener = move |number: &Number| {
                let Some(world) = inner.upgrade() else {
                    return Ok(());
                };
                say(&world.out, format!("{said} got {event} {}", number.value));
                items(&actions)
                    .iter()
                    .try_for_each(|action| emit_step(&world, action))
            };
            let id = if op == "on" {
                world.emitter.on(event, listener)
            } else {
                world.emitter.once(event, listener)
            };
            world.listeners.borrow_mut().insert(label, (event, id));
        }
        "off" => {
            let found = world.listeners.borrow().get(&text(first)).copied();
            if let Some((event, id)) = found {
                world.emitter.off(event, id);
            }
        }
        "emit" => {
            let number = Number {
                name: name(first),
                value: whole(second),
            };
            let had = world.emitter.emit(&number)?;
            say(
                &world.out,
                format!("emitted {} {} {had}", number.name, number.value),
            );
        }
        "count" => {
            let count = world.emitter.listener_count(name(first));
            say(&world.out, format!("count {} {count}", name(first)));
        }
        "throw" => return Err(Thrown(text(first))),
        other => panic!("no such step: {other}"),
    }
    Ok(())
}

pub fn emitter(input: &Value) -> Vec<String> {
    let world = Rc::new(Emitting::default());
    for step in items(input) {
        if let Err(thrown) = emit_step(&world, step) {
            say(&world.out, format!("caught {}", thrown.0));
        }
    }
    world.out.take()
}

struct Busy {
    out: Trace,
    bus: Bus<Number>,
    listeners: RefCell<HashMap<String, (&'static str, BusListener<Number>)>>,
    promises: RefCell<HashMap<String, Task<()>>>,
}

fn bus_step(world: &Rc<Busy>, step: &Value) {
    let (first, second) = (arg(step, 1), arg(step, 2));
    match text(arg(step, 0)).as_str() {
        "defer" => {
            let mut promises = world.promises.borrow_mut();
            promises.insert(text(first), Task::pending());
        }
        "resolve" => {
            let promise = world.promises.borrow().get(&text(first)).cloned();
            if let Some(promise) = promise {
                promise.settle(());
            }
        }
        "on" => subscribe(world, step),
        "off" => {
            let found = world.listeners.borrow().get(&text(first)).cloned();
            if let Some((event, listener)) = found {
                world.bus.off(event, &listener);
            }
        }
        "again" => {
            let found = world.listeners.borrow().get(&text(first)).cloned();
            if let Some((event, listener)) = found {
                world.bus.on(event, &listener);
            }
        }
        "emit" => {
            let number = Number {
                name: name(first),
                value: whole(second),
            };
            world.bus.emit(&number);
            say(
                &world.out,
                format!("emitted {} {}", number.name, number.value),
            );
        }
        "count" => {
            let count = world.bus.listener_count(name(first));
            say(&world.out, format!("count {} {count}", name(first)));
        }
        "shutdown" => {
            let (bus, out) = (world.bus.clone(), world.out.clone());
            let done = start(async move { bus.shutdown().await });
            start(async move {
                done.await;
                say(&out, "shut down");
            });
            say(&world.out, "shutting down");
        }
        other => panic!("no such step: {other}"),
    }
}

fn subscribe(world: &Rc<Busy>, step: &Value) {
    let (event, label) = (name(arg(step, 1)), text(arg(step, 2)));
    let actions = arg(step, 3).clone();
    let waits = arg(step, 4).as_str().map(|s| s.to_string_lossy());
    let throws = arg(step, 5).as_bool() == Some(true);
    let (inner, said) = (Rc::downgrade(world), label.clone());
    let listener: BusListener<Number> = Rc::new(move |number: &Number| {
        let Some(world) = inner.upgrade() else {
            return Handled::Done(Ok(()));
        };
        let got = format!("{said} got {event} {}", number.value);
        let (said, actions) = (said.clone(), actions.clone());
        let Some(waits) = waits.clone() else {
            say(&world.out, got);
            for action in items(&actions) {
                bus_step(&world, action);
            }
            return Handled::Done(match throws {
                true => Err(Thrown(format!("{said} threw"))),
                false => Ok(()),
            });
        };
        Handled::Pending(Box::pin(async move {
            say(&world.out, got);
            for action in items(&actions) {
                bus_step(&world, action);
            }
            let promise = world.promises.borrow().get(&waits).cloned();
            if let Some(promise) = promise {
                promise.await;
            }
            say(&world.out, format!("{said} finished"));
            match throws {
                true => Err(Thrown(format!("{said} rejected"))),
                false => Ok(()),
            }
        }))
    });
    world.bus.on(event, &listener);
    world
        .listeners
        .borrow_mut()
        .insert(label, (event, listener));
}

/// The bus with a clock the case sets: which failures are warnings.
pub fn window(input: &Value) -> Vec<String> {
    let out = Trace::default();
    let report = out.clone();
    let clock = Rc::new(Cell::new(0.0));
    let read = clock.clone();
    let steps = items(input).to_vec();
    sb_rt::run(async move {
        let bus: Bus<Number> = Bus::new(
            move |error| {
                let level = if error.warn { "warn" } else { "debug" };
                say(
                    &report,
                    format!("{level} {} {}", error.event, error.message),
                );
            },
            move || read.get(),
        );
        let fails: BusListener<Number> =
            Rc::new(|_: &Number| Handled::Done(Err(Thrown("failed".to_owned()))));
        bus.on("a", &fails);
        bus.on("b", &fails);
        for step in &steps {
            clock.set(number(arg(step, 0)));
            bus.emit(&Number {
                name: name(arg(step, 1)),
                value: "0".to_owned(),
            });
        }
    })
    .unwrap();
    out.take()
}

pub fn bus(input: &Value) -> Vec<String> {
    let out = Trace::default();
    let (report, kept) = (out.clone(), out.clone());
    let steps = items(input).to_vec();
    sb_rt::run(async move {
        let world = Rc::new(Busy {
            out: kept,
            bus: Bus::new(
                move |error| say(&report, format!("error {} {}", error.event, error.message)),
                || 0.0,
            ),
            listeners: RefCell::default(),
            promises: RefCell::default(),
        });
        for step in &steps {
            bus_step(&world, step);
            set_immediate().await;
        }
        drain().await;
    })
    .unwrap();
    out.take()
}
