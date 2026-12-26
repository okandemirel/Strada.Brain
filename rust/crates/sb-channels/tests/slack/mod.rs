//! The stand-in for Bolt the replayed scenarios and the ported tests share: it logs what the
//! channel asks of it, answers from a plan and keeps the listeners so a test can call them.
#![allow(clippy::unwrap_used, clippy::string_slice, dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use sb_channels::channels::slack::app::{SlackConfig, SlackDeps};
use sb_channels::channels::slack::bolt::{
    ActionArgs, AppFactory, AppOptions, BoltApp, Call, CommandArgs, EventArgs, ListenOptions,
    Listener, MessageArgs, SlackError, Upload, WebApi,
};
use sb_js::json::Value;
use sb_net::utils::media_processor::DownloadedMedia;
use sb_rt::{Task, date_now, start};

use crate::common::*;

/// The clock a scenario's time is counted from.
#[derive(Clone, Copy)]
pub struct Clock(pub f64);

impl Clock {
    pub fn now() -> Self {
        Self(date_now())
    }

    pub fn since(self) -> f64 {
        ((date_now() - self.0) * 100.0).round() / 100.0
    }
}

fn number(n: f64) -> String {
    js(&sb_replay::number(n))
}

struct WorldState {
    plans: RefCell<HashMap<String, VecDeque<Value>>>,
    posted: Cell<u32>,
    gates: Gates,
    clock: Clock,
}

/// The Slack behind the stand-in.
#[derive(Clone)]
pub struct World(Rc<WorldState>);

fn thrown(spec: &Value) -> SlackError {
    SlackError {
        message: str_of(spec, "fail").unwrap(),
        code: str_of(spec, "code"),
        status_code: num_of(spec, "statusCode"),
        retry_after: num_of(spec, "retryAfter"),
    }
}

impl World {
    pub fn new(plans: Option<&Value>, gates: Gates, clock: Clock) -> Self {
        let plans = plans
            .and_then(Value::as_object)
            .map(|o| {
                o.iter()
                    .map(|(name, plan)| {
                        let plan = plan.as_array().unwrap().iter().cloned().collect();
                        (name.to_string_lossy(), plan)
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self(Rc::new(WorldState {
            plans: RefCell::new(plans),
            posted: Cell::new(0),
            gates,
            clock,
        }))
    }

    fn outcome(&self, name: &str, spec: &Value) -> Result<Value, SlackError> {
        if spec.get("fail").is_some() {
            return Err(thrown(spec));
        }
        if let Some(ok) = spec.get("ok") {
            return Ok(ok.clone());
        }
        let ok = ("ok", Value::Bool(true));
        Ok(match name {
            "chat.postMessage" => {
                self.0.posted.set(self.0.posted.get() + 1);
                let ts = format!("1700000000.{:06}", self.0.posted.get());
                obj([ok, ("ts", text(&ts))])
            }
            "auth.test" => obj([ok, ("user_id", text("UBOT")), ("bot_id", text("BBOT"))]),
            _ => obj([ok]),
        })
    }

    /// One call: logged now, answered as its plan says.
    pub fn call(&self, name: &str, shown: &str) -> Call {
        self.answer(name, shown, |value| value)
    }

    /// A call whose answer is nothing.
    pub fn done(&self, name: &str, shown: &str) -> Call<()> {
        self.answer(name, shown, drop)
    }

    fn answer<T: Clone + 'static>(
        &self,
        name: &str,
        shown: &str,
        map: impl FnOnce(Value) -> T + 'static,
    ) -> Call<T> {
        log(format!("{name} {} {shown}", number(self.0.clock.since())));
        let spec = self
            .0
            .plans
            .borrow_mut()
            .get_mut(name)
            .and_then(VecDeque::pop_front)
            .unwrap_or(Value::Null);
        match str_of(&spec, "hang") {
            Some(gate) => {
                let held = self.0.gates.wait(&gate);
                let (world, name) = (self.clone(), name.to_owned());
                start(async move {
                    held.await.map_err(SlackError::new)?;
                    let then = spec.get("then").cloned().unwrap_or(Value::Null);
                    world.outcome(&name, &then).map(map)
                })
            }
            None => {
                let done = Task::pending();
                done.settle(self.outcome(name, &spec).map(map));
                done
            }
        }
    }
}

fn shown(value: &Value) -> String {
    match value {
        Value::Undefined => "undefined".to_owned(),
        value => js(value),
    }
}

impl WebApi for World {
    fn call(&self, method: &str, args: Value) -> Call {
        World::call(self, method, &shown(&args))
    }

    fn upload(&self, upload: Upload) -> Call<()> {
        let optional = |v: Option<sb_js::JsString>| v.map_or(Value::Undefined, Value::String);
        let args = obj([
            ("channel_id", text(&upload.channel_id)),
            ("file", text(&base64(&upload.file))),
            ("filename", Value::String(upload.filename)),
            ("initial_comment", optional(upload.initial_comment)),
            ("title", optional(upload.title)),
            (
                "thread_ts",
                upload.thread_ts.map_or(Value::Undefined, |t| text(&t)),
            ),
        ]);
        self.done("files.uploadV2", &js(&args))
    }
}

#[derive(Default)]
pub struct Listeners {
    pub message: Option<Listener<MessageArgs>>,
    pub action: Option<Listener<ActionArgs>>,
    pub events: HashMap<String, Listener<EventArgs>>,
    pub commands: HashMap<String, Listener<CommandArgs>>,
    pub error: Option<Listener<SlackError>>,
}

pub struct FakeApp {
    pub world: World,
    pub listeners: Rc<RefCell<Listeners>>,
    no_stop: bool,
}

fn register(name: &str) {
    log(format!("register {name}"));
}

impl BoltApp for FakeApp {
    fn client(&self) -> Rc<dyn WebApi> {
        Rc::new(self.world.clone())
    }

    fn message(&self, listener: Listener<MessageArgs>) {
        register("message");
        self.listeners.borrow_mut().message = Some(listener);
    }

    fn action(&self, pattern: &str, listener: Listener<ActionArgs>) {
        register(&format!("action {pattern}"));
        self.listeners.borrow_mut().action = Some(listener);
    }

    fn event(&self, name: &str, listener: Listener<EventArgs>) {
        register(&format!("event {name}"));
        let mut listeners = self.listeners.borrow_mut();
        listeners.events.insert(name.to_owned(), listener);
    }

    fn command(&self, name: &str, listener: Listener<CommandArgs>) {
        register(&format!("command {name}"));
        let mut listeners = self.listeners.borrow_mut();
        listeners.commands.insert(name.to_owned(), listener);
    }

    fn error(&self, handler: Listener<SlackError>) {
        register("error");
        self.listeners.borrow_mut().error = Some(handler);
    }

    fn start(&self, listen: Option<ListenOptions>) -> Call<()> {
        let listen = listen.map_or(Value::Undefined, |l| {
            obj([("port", sb_replay::number(l.port)), ("host", text(&l.host))])
        });
        self.world.done("start", &shown(&listen))
    }

    fn stop_receiver(&self) -> Option<Call<()>> {
        (!self.no_stop).then(|| self.world.done("stop", ""))
    }
}

/// `new App(…)` of the stand-in; the listeners of the last one made.
pub fn factory(input: &Value, world: World) -> (AppFactory, Rc<RefCell<Listeners>>) {
    let listeners: Rc<RefCell<Listeners>> = Rc::default();
    let throws = str_of(input, "appThrows");
    let no_stop = flag(input, "noStop");
    let kept = listeners.clone();
    let factory: AppFactory = Rc::new(move |options: AppOptions| {
        let optional = |v: Option<&str>| v.map_or(Value::Undefined, text);
        let shown = obj([
            ("token", text(&options.token)),
            ("signingSecret", text(&options.signing_secret)),
            ("appToken", optional(options.app_token.as_deref())),
            ("socketMode", Value::Bool(options.socket_mode)),
            (
                "port",
                options.port.map_or(Value::Undefined, sb_replay::number),
            ),
        ]);
        log(format!("new App {}", js(&shown)));
        if let Some(message) = &throws {
            return Err(SlackError::new(message.clone()));
        }
        Ok(Rc::new(FakeApp {
            world: world.clone(),
            listeners: kept.clone(),
            no_stop,
        }) as Rc<dyn BoltApp>)
    });
    (factory, listeners)
}

/// What a scenario's channel reaches: the stand-in, its downloads and pinned ids.
pub fn deps(input: &Value, world: World, gates: Gates) -> (SlackDeps, Rc<RefCell<Listeners>>) {
    let (app, listeners) = factory(input, world);
    let downloads = input.get("downloads").cloned().unwrap_or(Value::Undefined);
    let env: HashMap<String, String> = input
        .get("env")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.to_string_lossy(), v.as_str().unwrap().to_string_lossy()))
                .collect()
        })
        .unwrap_or_default();
    let ids = Cell::new(0_u32);
    let deps = SlackDeps {
        app,
        download: Rc::new(move |url, headers| {
            let headers: Vec<(&str, Value)> =
                headers.iter().map(|(k, v)| (k.as_str(), text(v))).collect();
            let headers = Value::Object(headers.into_iter().collect());
            log(format!(
                "download {url} {}",
                js(&obj([("headers", headers)]))
            ));
            let spec = downloads.get(url.as_str()).cloned().unwrap_or(Value::Null);
            let held = str_of(&spec, "hang").map(|gate| gates.wait(&gate));
            Box::pin(async move {
                let spec = match held {
                    Some(held) => {
                        held.await.map_err(error)?;
                        spec.get("then").cloned().unwrap_or(Value::Null)
                    }
                    None => spec,
                };
                if let Some(message) = str_of(&spec, "fail") {
                    return Err(error(message));
                }
                Ok(str_of(&spec, "data").map(|data| {
                    let data = unbase64(&data);
                    DownloadedMedia {
                        size: data.len() as f64,
                        data,
                        mime_type: str_of(&spec, "mimeType")
                            .unwrap_or_else(|| "text/plain".to_owned()),
                    }
                }))
            })
        }),
        random_uuid: Rc::new(move || {
            ids.set(ids.get() + 1);
            format!("{:08}-0000-4000-8000-000000000000", ids.get())
        }),
        random: Rc::new(|| 0.5),
        env: Rc::new(env),
    };
    (deps, listeners)
}

/// The configuration a scenario gives, on top of the invented tokens.
pub fn config(input: &Value) -> SlackConfig {
    let value = input.get("config").cloned().unwrap_or(Value::Undefined);
    let strings = |key: &str| {
        value.get(key).and_then(Value::as_array).map(|a| {
            a.iter()
                .map(|s| s.as_str().unwrap().to_string_lossy())
                .collect()
        })
    };
    let app_token = match value.get("appToken") {
        None => Some(format!("{}{}", "xa", "pp-invented")),
        Some(token) => token.as_str().map(|t| t.to_string_lossy()),
    };
    SlackConfig {
        bot_token: format!("{}{}", "xo", "xb-invented"),
        signing_secret: "invented".to_owned(),
        app_token,
        socket_mode: value.get("socketMode").and_then(Value::as_bool),
        port: num_of(&value, "port"),
        host: str_of(&value, "host"),
        allowed_workspaces: strings("allowedWorkspaces"),
        allowed_user_ids: strings("allowedUserIds"),
    }
}
