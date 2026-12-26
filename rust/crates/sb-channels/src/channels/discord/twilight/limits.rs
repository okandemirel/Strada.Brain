//! The waits of `@discordjs/rest`: `SequentialHandler`, which sends the requests of a route one after
//! another and keeps its limits, and what its handlers share.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use sb_js::Regex;
use sb_js::number::to_number;
use sb_net::net::Headers;
use sb_rt::{Task, date_now, sleep, start};

/// `offset`: what is waited beyond the time an answer names.
const OFFSET_MS: f64 = 50.0;
/// `globalRequestsPerSecond`.
const PER_SECOND: f64 = 50.0;

/// `generateRouteData`, for the requests the channel makes.
pub(super) struct Route {
    /// The method and `bucketRoute`.
    key: String,
    /// The channel, the guild or the webhook the route is of; `None` for an interaction's
    /// callback, whose handler keeps no limits.
    major: Option<String>,
    /// `hasSublimit`: a channel's own route has one only for a new name or topic, which the
    /// channel never asks for.
    sublimit: bool,
}

fn regex(source: &str, flags: &str) -> Option<Regex> {
    Regex::new(source, flags).ok()
}

fn replaced(text: String, source: &str, flags: &str, by: &str) -> String {
    let found = regex(source, flags).and_then(|mut r| r.replace(&text, by).ok());
    found.unwrap_or(text)
}

impl Route {
    pub(super) fn of(method: &str, path: &str) -> Self {
        if path.starts_with("/interactions/") && path.ends_with("/callback") {
            return Self {
                key: format!("{method}:/interactions/:id/:token/callback"),
                major: None,
                sublimit: true,
            };
        }
        let source = r"(?:^\/webhooks\/(\d{17,19}\/[^/?]+))|(?:^\/(?:channels|guilds|webhooks)\/(\d{17,19}))";
        let found = regex(source, "").and_then(|mut r| r.exec(path).ok().flatten());
        let major = found.and_then(|c| c.groups.into_iter().skip(1).flatten().next());
        let route = replaced(path.to_owned(), r"\d{17,19}", "g", ":id");
        let route = replaced(route, r"\/reactions\/(.*)", "", "/reactions/:reaction");
        let route = replaced(
            route,
            r"\/webhooks\/:id\/[^/?]+",
            "",
            "/webhooks/:id/:token",
        );
        Self {
            key: format!("{method}:{route}"),
            major: Some(major.unwrap_or_else(|| "global".to_owned())),
            sublimit: route != "/channels/:id",
        }
    }

    /// Whether its requests go one after another.
    pub(super) fn queued(&self) -> bool {
        self.major.is_some()
    }
}

/// What an answer tells of its limits.
pub(super) struct Told {
    bucket: Option<String>,
    remaining: f64,
    /// When the bucket is reset.
    reset: f64,
    retry_after: f64,
    global: bool,
}

impl Told {
    pub(super) fn of(headers: &Headers) -> Self {
        let named = |name: &str| headers.get(name).filter(|value| !value.is_empty());
        let after = |name: &str| named(name).map(|v| to_number(&v) * 1000.0 + OFFSET_MS);
        let now = date_now();
        Self {
            bucket: named("x-ratelimit-bucket"),
            remaining: named("x-ratelimit-remaining").map_or(1.0, |v| to_number(&v)),
            reset: after("x-ratelimit-reset-after").map_or(now, |after| after + now),
            retry_after: after("retry-after").unwrap_or_default(),
            global: headers.has("x-ratelimit-global"),
        }
    }

    /// What `BurstHandler` waits after a 429.
    pub(super) async fn wait(&self) {
        sleep(self.retry_after).await;
    }
}

/// `AsyncQueue`.
#[derive(Default)]
pub(super) struct Queue(RefCell<VecDeque<Task<()>>>);

impl Queue {
    /// Takes a place at once; settled when it is at the head.
    fn wait(&self) -> Task<()> {
        let turn = Task::pending();
        let mut places = self.0.borrow_mut();
        if places.is_empty() {
            turn.settle(());
        }
        places.push_back(turn.clone());
        turn
    }

    fn shift(&self) {
        let next = {
            let mut places = self.0.borrow_mut();
            places.pop_front();
            places.front().cloned()
        };
        if let Some(next) = next {
            next.settle(());
        }
    }

    fn is_empty(&self) -> bool {
        self.0.borrow().is_empty()
    }
}

/// `SequentialHandler`.
pub(super) struct Handler {
    hash: String,
    remaining: Cell<f64>,
    reset: Cell<f64>,
    queue: Queue,
    /// Requests of a limit below the bucket's own, while one waits for it.
    sublimited: RefCell<Option<Rc<Queue>>>,
    sublimit_over: RefCell<Option<Task<()>>>,
    shift_sublimit: Cell<bool>,
}

impl Handler {
    fn new(hash: String) -> Self {
        Self {
            hash,
            remaining: Cell::new(1.0),
            reset: Cell::new(-1.0),
            queue: Queue::default(),
            sublimited: RefCell::default(),
            sublimit_over: RefCell::default(),
            shift_sublimit: Cell::new(false),
        }
    }

    fn limited(&self) -> bool {
        self.remaining.get() <= 0.0 && date_now() < self.reset.get()
    }

    fn inactive(&self) -> bool {
        let sublimited = self.sublimited.borrow();
        self.queue.is_empty()
            && sublimited.as_ref().is_none_or(|queue| queue.is_empty())
            && !self.limited()
    }

    fn sublimited(&self, route: &Route) -> Option<Rc<Queue>> {
        self.sublimited.borrow().clone().filter(|_| route.sublimit)
    }

    /// The start of `queueRequest`: waits for the request's turn. What it gives is for `done`:
    /// the sublimit's queue where that is the one the request is in.
    pub(super) async fn turn(&self, route: &Route) -> Option<Rc<Queue>> {
        if let Some(queue) = self.sublimited(route) {
            queue.wait().await;
            return Some(queue);
        }
        self.queue.wait().await;
        if let Some(queue) = self.sublimited(route) {
            let turn = queue.wait();
            self.queue.shift();
            turn.await;
            return Some(queue);
        }
        let over = self.sublimit_over.borrow().clone();
        if let Some(over) = over {
            over.await;
        }
        None
    }

    /// The end of `queueRequest`.
    pub(super) fn done(&self, turn: Option<Rc<Queue>>) {
        match turn {
            Some(queue) => queue.shift(),
            None => self.queue.shift(),
        }
        let sublimited = self.sublimited.borrow().clone();
        let Some(sublimited) = sublimited else {
            self.shift_sublimit.set(false);
            return;
        };
        if self.shift_sublimit.replace(false) {
            sublimited.shift();
        }
        if sublimited.is_empty() {
            self.end_sublimit();
            self.sublimited.take();
        }
    }

    fn end_sublimit(&self) {
        let over = self.sublimit_over.borrow().clone();
        if let Some(over) = over {
            over.settle(());
        }
    }
}

/// What a `REST` keeps for all its handlers.
pub(super) struct Limits {
    remaining: Cell<f64>,
    reset: Cell<f64>,
    /// The wait for `reset`, which all requests share.
    delay: RefCell<Option<Task<()>>>,
    /// The bucket of each route an answer named one for.
    buckets: RefCell<HashMap<String, String>>,
    /// By bucket and major parameter.
    handlers: RefCell<HashMap<(String, String), Rc<Handler>>>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            remaining: Cell::new(PER_SECOND),
            reset: Cell::new(-1.0),
            delay: RefCell::default(),
            buckets: RefCell::default(),
            handlers: RefCell::default(),
        }
    }
}

impl Limits {
    pub(super) fn handler(&self, route: &Route) -> Rc<Handler> {
        let hash = self.buckets.borrow().get(&route.key).cloned();
        let hash = hash.unwrap_or_else(|| format!("Global({})", route.key));
        let key = (hash.clone(), route.major.clone().unwrap_or_default());
        let mut handlers = self.handlers.borrow_mut();
        let handler = handlers
            .entry(key)
            .or_insert_with(|| Rc::new(Handler::new(hash)));
        handler.clone()
    }

    /// Lets go of the handlers that hold nothing back: a new one would do as they do.
    pub(super) fn sweep(&self) {
        let held = |handler: &Rc<Handler>| Rc::strong_count(handler) > 1 || !handler.inactive();
        self.handlers
            .borrow_mut()
            .retain(|_, handler| held(handler));
    }

    fn limited(&self) -> bool {
        self.remaining.get() <= 0.0 && date_now() < self.reset.get()
    }

    /// The start of `runRequest`: waits while a limit is spent, then counts the request.
    pub(super) async fn pass(self: &Rc<Self>, handler: &Handler) {
        loop {
            if self.limited() {
                let delay = self.delay.borrow().clone();
                let delay = delay.unwrap_or_else(|| self.wait_for_reset());
                delay.await;
            } else if handler.limited() {
                sleep(handler.reset.get() + OFFSET_MS - date_now()).await;
            } else {
                break;
            }
        }
        if self.reset.get() < date_now() {
            self.reset.set(date_now() + 1000.0);
            self.remaining.set(PER_SECOND);
        }
        self.remaining.set(self.remaining.get() - 1.0);
    }

    fn wait_for_reset(self: &Rc<Self>) -> Task<()> {
        let limits = self.clone();
        let ms = self.reset.get() + OFFSET_MS - date_now();
        let delay = start(async move {
            sleep(ms).await;
            limits.delay.take();
        });
        self.delay.replace(Some(delay.clone()));
        delay
    }

    /// Takes in what an answer told.
    pub(super) fn learn(&self, handler: &Handler, route: &Route, told: &Told) {
        handler.remaining.set(told.remaining);
        handler.reset.set(told.reset);
        if let Some(bucket) = told.bucket.as_ref().filter(|b| **b != handler.hash) {
            let mut buckets = self.buckets.borrow_mut();
            buckets.insert(route.key.clone(), bucket.clone());
        }
        if told.retry_after > 0.0 && told.global {
            self.remaining.set(0.0);
            self.reset.set(date_now() + told.retry_after);
        }
    }

    /// What `SequentialHandler` waits after a 429, beyond what `pass` waits for.
    pub(super) async fn told_to_wait(&self, handler: &Handler, told: &Told) {
        if told.retry_after.is_nan() || told.retry_after <= 0.0 || told.global || handler.limited()
        {
            return;
        }
        // A limit below the bucket's: other requests of the bucket may go on.
        let first = handler.sublimited.borrow().is_none();
        if first {
            let queue = Rc::new(Queue::default());
            queue.wait();
            handler.sublimited.replace(Some(queue));
            handler.queue.shift();
        }
        handler.end_sublimit();
        handler.sublimit_over.take();
        sleep(told.retry_after).await;
        handler.sublimit_over.replace(Some(Task::pending()));
        if first {
            handler.queue.wait().await;
            handler.shift_sublimit.set(true);
        }
    }
}
