use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_js::json::Value;
use sb_replay::Outcome;
use sb_rt::{
    AbortController, AbortReason, AbortSignal, CancelReason, CancelToken, Hooks, ScopeLevel,
    Thrown, TokenResource, VerdictCause,
};

use super::{Trace, arg, drain, items, number, say, text};

fn parse(value: &Value) -> CancelReason {
    let field = |name: &str| value.get(name).map(text).unwrap_or_default();
    let scope = || match field("scope").as_str() {
        "task" => ScopeLevel::Task,
        _ => ScopeLevel::Call,
    };
    match field("kind").as_str() {
        "user-cancel" => CancelReason::UserCancel,
        "task-winddown" => CancelReason::TaskWinddown,
        "first-success-satisfied" => CancelReason::FirstSuccessSatisfied,
        "parent-cancelled" => CancelReason::ParentCancelled {
            root_cause: Rc::new(parse(value.get("rootCause").unwrap_or(&Value::Null))),
        },
        "provider-stall" => CancelReason::ProviderStall { scope: scope() },
        "hard-timeout" => CancelReason::HardTimeout { scope: scope() },
        "task-inactivity" => CancelReason::TaskInactivity,
        "budget-exhausted" => CancelReason::BudgetExhausted {
            resource: match field("resource").as_str() {
                "tokens" => TokenResource::Tokens,
                _ => TokenResource::Cost,
            },
        },
        "verdict-stop" => CancelReason::VerdictStop {
            cause: match field("cause").as_str() {
                "health" => VerdictCause::Health,
                _ => VerdictCause::LoopDetected,
            },
        },
        other => panic!("no such reason: {other}"),
    }
}

pub fn reason(input: &Value) -> Outcome {
    let reason = parse(input);
    Outcome::ok(Value::Array(vec![
        reason.describe().as_str().into(),
        Value::Bool(reason.is_benign()),
    ]))
}

fn why(reason: Option<AbortReason>) -> String {
    match reason {
        None => "-".to_owned(),
        Some(AbortReason::Aborted) => "AbortError".to_owned(),
        Some(AbortReason::TimedOut) => "TimeoutError".to_owned(),
        Some(AbortReason::Cancelled(reason)) => reason.describe(),
        Some(AbortReason::Other(other)) => other.to_string(),
    }
}

#[derive(Default)]
struct World {
    out: Trace,
    // Lists, for the order in which every state is printed.
    tokens: RefCell<Vec<(String, CancelToken)>>,
    signals: RefCell<Vec<(String, AbortSignal)>>,
    /// Apart from the signals: `forget` drops the signal, and `abort` still reaches it.
    controllers: RefCell<HashMap<String, AbortController>>,
    undo: RefCell<HashMap<String, Rc<dyn Fn()>>>,
}

/// `Map.set`: a name that is taken keeps its place.
fn put<T>(list: &RefCell<Vec<(String, T)>>, name: String, value: T) {
    let mut list = list.borrow_mut();
    match list.iter_mut().find(|(have, _)| *have == name) {
        Some(entry) => entry.1 = value,
        None => list.push((name, value)),
    }
}

fn get<T: Clone>(list: &RefCell<Vec<(String, T)>>, name: &str) -> Option<T> {
    let list = list.borrow();
    list.iter()
        .find(|(have, _)| have == name)
        .map(|(_, value)| value.clone())
}

impl World {
    fn token(&self, value: &Value) -> Option<CancelToken> {
        get(&self.tokens, &text(value))
    }

    /// A signal, and the reason it would hand a listener.
    fn signal_of(&self, name: &str) -> Option<AbortSignal> {
        get(&self.tokens, name)
            .map(|token| token.signal().clone())
            .or_else(|| get(&self.signals, name))
    }

    fn every_state(&self) -> String {
        let tokens = self.tokens.borrow().clone();
        let signals = self.signals.borrow().clone();
        let token_states = tokens.iter().map(|(name, token)| {
            let reason = token.reason().map_or("-".to_owned(), |r| r.describe());
            format!(
                "{name}={reason},{},{},{}",
                token.aborted(),
                why(token.signal().reason()),
                token.is_benign()
            )
        });
        let signal_states = signals
            .iter()
            .map(|(name, signal)| format!("{name}={},{}", signal.aborted(), why(signal.reason())));
        token_states
            .chain(signal_states)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// What a callback does when it fires: says what it sees, runs its steps, maybe throws.
fn fire(world: &Rc<World>, label: &str, body: &Value, reason: &str) -> Result<(), Thrown> {
    say(
        &world.out,
        format!("fire {label} {reason} | {}", world.every_state()),
    );
    for action in items(arg(body, 0)) {
        step(world, action);
    }
    match arg(body, 1).as_bool() {
        Some(true) => Err(Thrown(format!("{label} threw"))),
        _ => Ok(()),
    }
}

fn step(world: &Rc<World>, step_value: &Value) {
    let op = text(arg(step_value, 0));
    let first = arg(step_value, 1);
    let second = arg(step_value, 2);
    match op.as_str() {
        "new" => put(&world.tokens, text(first), CancelToken::new()),
        "child" => {
            if let Some(parent) = world.token(first) {
                let child = parent.child();
                put(&world.tokens, text(second), child);
            }
        }
        "cancel" => {
            if let Some(token) = world.token(first) {
                token.cancel(parse(second));
            }
        }
        "detach" => {
            if let Some(token) = world.token(first) {
                token.detach();
            }
        }
        "register" | "onAbort" => register(world, &op, first, text(second), arg(step_value, 3)),
        "listen" => listen(world, &text(first), text(second), arg(step_value, 3)),
        "undo" => {
            let undo = world.undo.borrow().get(&text(first)).cloned();
            if let Some(undo) = undo {
                undo();
            }
        }
        "controller" => {
            let controller = AbortController::new();
            put(&world.signals, text(first), controller.signal().clone());
            world
                .controllers
                .borrow_mut()
                .insert(text(first), controller);
        }
        "any" => {
            let from: Vec<AbortSignal> = items(second)
                .iter()
                .filter_map(|name| world.signal_of(&text(name)))
                .collect();
            put(&world.signals, text(first), AbortSignal::any(&from));
        }
        "abort" => {
            let controller = world.controllers.borrow().get(&text(first)).cloned();
            if let Some(controller) = controller {
                controller.abort(match items(step_value).len() {
                    2 => AbortReason::Aborted,
                    _ => AbortReason::Cancelled(Rc::new(parse(second))),
                });
            }
        }
        "timeout" => {
            // What JSON cannot hold is written as a string.
            let delay = match text(second).as_str() {
                "NaN" => f64::NAN,
                "Infinity" => f64::INFINITY,
                _ => number(second),
            };
            match AbortSignal::timeout(delay) {
                Ok(signal) => put(&world.signals, text(first), signal),
                Err(error) => say(
                    &world.out,
                    format!("threw {:?} {}", error.kind, error.message),
                ),
            }
        }
        "forget" => {
            world
                .signals
                .borrow_mut()
                .retain(|(name, _)| *name != text(first));
        }
        "state" => say(&world.out, format!("state {}", world.every_state())),
        other => panic!("no such step: {other}"),
    }
}

fn register(world: &Rc<World>, op: &str, owner: &Value, label: String, body: &Value) {
    let Some(token) = world.token(owner) else {
        return;
    };
    let (inner, name, body) = (Rc::downgrade(world), label.clone(), body.clone());
    let callback = move |reason: &CancelReason| match inner.upgrade() {
        Some(world) => fire(&world, &name, &body, &reason.describe()),
        None => Ok(()),
    };
    let made = if op == "register" {
        token.register_in_flight(callback)
    } else {
        token.on_abort(callback)
    };
    match made {
        Ok(registration) => {
            let undo = Rc::new(move || registration.dispose());
            world.undo.borrow_mut().insert(label, undo);
        }
        Err(thrown) => say(&world.out, format!("threw {}", thrown.0)),
    }
}

fn listen(world: &Rc<World>, owner: &str, label: String, body: &Value) {
    let Some(signal) = world.signal_of(owner) else {
        return;
    };
    let (inner, name, body) = (Rc::downgrade(world), label.clone(), body.clone());
    let id = signal.add_listener(move |reason| match inner.upgrade() {
        Some(world) => fire(&world, &name, &body, &why(Some(reason.clone()))),
        None => Ok(()),
    });
    let undo = Rc::new(move || signal.remove_listener(id));
    world.undo.borrow_mut().insert(label, undo);
}

pub fn cancel(input: &Value) -> Vec<String> {
    let world = Rc::new(World::default());
    let out = world.out.clone();
    let uncaught = out.clone();
    let hooks = Hooks {
        uncaught: Box::new(move |thrown| say(&uncaught, format!("uncaught {}", thrown.0))),
        ..Hooks::default()
    };
    let steps = items(input).to_vec();
    sb_rt::run_with(hooks, async move {
        for one in &steps {
            step(&world, one);
        }
        say(&world.out, "returned");
        drain().await;
        say(&world.out, format!("end {}", world.every_state()));
    })
    .unwrap();
    out.take()
}
