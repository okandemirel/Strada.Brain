//! The network of the world: agents, answers and their bodies.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::Value;
use sb_net::net::{BodyStream, Response, Thrown};
use sb_replay::object;
use sb_rt::{AbortSignal, Task, sleep, start, yield_now};
use sb_security::security::browser_security::{
    DispatchAgent, FetchBody, FetchRequest, FetchResponse, LookupOptions, PinnedLookup,
    PinnedTransport, ResponseBody, ResponseHeaders,
};

use super::{World, done, items, number, string, text};

/// `value` after `ms`, or the error of a signal that is aborted before: `lag` microtasks after the
/// abort, which are the ones of the recorded world's own promises.
fn later<T: Clone + 'static, E: Clone + From<Thrown> + 'static>(
    ms: f64,
    signal: Option<&AbortSignal>,
    lag: u32,
    value: impl FnOnce() -> Result<T, E> + 'static,
) -> Task<Result<T, E>> {
    let task: Task<Result<T, E>> = Task::pending();
    if let Some(signal) = signal {
        let task = task.clone();
        signal.add_listener(move |_| {
            start(async move {
                for _ in 0..lag {
                    yield_now().await;
                }
                if !task.is_settled() {
                    task.settle(Err(Thrown::abort_error().into()));
                }
            });
            Ok(())
        });
    }
    let held = task.clone();
    start(async move {
        sleep(ms).await;
        if held.peek().is_none() {
            held.settle(value());
        }
    });
    task
}

pub struct Transport(pub Rc<World>);

struct FakeAgent(Rc<World>);

impl DispatchAgent for FakeAgent {
    fn close(&self) -> Task<Result<(), AppError>> {
        self.0.trace.note("agent.close", []);
        done(Ok(()))
    }

    fn destroy(&self) -> Task<Result<(), AppError>> {
        self.0.trace.note("agent.destroy", []);
        done(Ok(()))
    }
}

struct Stream {
    world: Rc<World>,
    url: String,
    chunks: RefCell<VecDeque<Vec<u8>>>,
    closed: Cell<bool>,
    slow: Option<f64>,
    signal: Option<AbortSignal>,
}

impl Stream {
    fn next(&self) -> Option<Vec<u8>> {
        let next = self.chunks.borrow_mut().pop_front();
        if next.is_none() {
            self.closed.set(true);
        }
        next
    }

    fn cancel_once(&self) {
        if !self.closed.replace(true) {
            self.world
                .trace
                .note("body.cancel", [text(self.url.as_str())]);
        }
    }
}

struct Shared(Rc<Stream>);

impl BodyStream for Shared {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        if let Some(ms) = self.0.slow {
            // An aborted read breaks the stream, and a broken one is not cancelled.
            let stream = self.0.clone();
            if let Some(signal) = &self.0.signal {
                let broken = stream.clone();
                signal.add_listener(move |_| {
                    broken.closed.set(true);
                    let url = text(broken.url.as_str());
                    broken.world.trace.note("body.broken", [url]);
                    Ok(())
                });
            }
            return later(ms, self.0.signal.as_ref(), 2, move || Ok(stream.next()));
        }
        let next = self.0.next();
        let task = Task::pending();
        task.settle(Ok(next));
        task
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.0.cancel_once();
        let task = Task::pending();
        task.settle(Ok(()));
        task
    }
}

impl ResponseBody for Shared {
    fn cancel(&self) -> Task<Result<(), AppError>> {
        if self.0.closed.get() {
            return done(Ok(()));
        }
        self.0.cancel_once();
        // The promise of a stream's `cancel` is one derived from its source's.
        start(async {
            yield_now().await;
            Ok(())
        })
    }
}

struct FakeHeaders(Vec<(String, String)>);

impl ResponseHeaders for FakeHeaders {
    fn get(&self, name: &str) -> Option<String> {
        let found: Vec<&str> = self
            .0
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect();
        (!found.is_empty()).then(|| found.join(", "))
    }

    fn get_set_cookie(&self) -> Option<Vec<String>> {
        Some(
            self.0
                .iter()
                .filter(|(n, _)| n == "set-cookie")
                .map(|(_, v)| v.clone())
                .collect(),
        )
    }
}

impl PinnedTransport for Transport {
    fn agent(&self, lookup: PinnedLookup) -> Rc<dyn DispatchAgent> {
        self.0.trace.note("agent", []);
        let agent: Rc<dyn DispatchAgent> = Rc::new(FakeAgent(self.0.clone()));
        let key = Rc::as_ptr(&agent).cast::<()>() as usize;
        self.0.lookups.borrow_mut().insert(key, lookup);
        agent
    }

    fn fetch(&self, url: &str, request: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
        let world = self.0.clone();
        let key = Rc::as_ptr(&request.dispatcher).cast::<()>() as usize;
        let hostname = sb_js::whatwg_url::parse_url(url, None)
            .map(|u| u.hostname)
            .unwrap_or_default();
        let pinned = world.lookups.borrow().get(&key).and_then(|lookup| {
            let options = LookupOptions {
                family: None,
                all: true,
            };
            match lookup.lookup(&hostname, options) {
                Ok(sb_security::security::browser_security::LookupAnswer::All(a)) => Some(a),
                _ => None,
            }
        });
        let pinned = pinned.map_or(Value::Null, |list| {
            Value::Array(
                list.into_iter()
                    .map(|a| {
                        object([
                            ("address", text(a.address)),
                            ("family", Value::Number(f64::from(a.family))),
                        ])
                    })
                    .collect(),
            )
        });
        let body = match &request.body {
            None => Value::Null,
            Some(FetchBody::Bytes(b)) => text(String::from_utf8_lossy(b).into_owned()),
            Some(FetchBody::Text(t)) => text(t.as_str()),
        };
        world.trace.note(
            "fetch",
            [
                text(url),
                text(request.method.as_str()),
                Value::Object(request.headers.clone()),
                body,
                text(request.redirect),
                pinned,
            ],
        );
        let replies = match world.at("net").and_then(|n| n.get(url)) {
            Some(list) => items(Some(list)),
            None => vec![object([
                ("status", Value::Number(404.0)),
                ("body", text("no such page")),
            ])],
        };
        let at = {
            let mut hits = world.hits.borrow_mut();
            let hit = hits.entry(url.to_owned()).or_default();
            *hit += 1;
            *hit - 1
        };
        let reply = replies
            .get(at.min(replies.len().saturating_sub(1)))
            .cloned()
            .unwrap_or_default();
        let failure = string(reply.get("fail"));
        let after = number(reply.get("after"));
        if let (Some(message), None) = (&failure, after) {
            return done(Err(AppError::new(message.clone())));
        }
        let mut headers: Vec<(String, String)> = Vec::new();
        for pair in items(reply.get("headers")) {
            let pair = items(Some(&pair));
            let name = string(pair.first()).unwrap_or_default();
            headers.push((
                sb_js::to_lower_case(&name),
                string(pair.get(1)).unwrap_or_default(),
            ));
        }
        for cookie in items(reply.get("setCookie")) {
            headers.push((
                "set-cookie".to_owned(),
                string(Some(&cookie)).unwrap_or_default(),
            ));
        }
        let status = number(reply.get("status")).unwrap_or(200.0);
        let repeat = number(reply.get("repeat")).unwrap_or(1.0) as usize;
        let bytes = string(reply.get("body")).unwrap_or_default().repeat(repeat);
        let chunks: VecDeque<Vec<u8>> = if bytes.is_empty() {
            VecDeque::new()
        } else {
            VecDeque::from([bytes.into_bytes()])
        };
        let stream = (![204.0, 205.0, 304.0].contains(&status)).then(|| {
            Rc::new(Stream {
                world: world.clone(),
                url: url.to_owned(),
                chunks: RefCell::new(chunks),
                closed: Cell::new(false),
                slow: number(reply.get("slow")),
                signal: request.signal.clone(),
            })
        });
        let mut own = sb_net::net::Headers::new();
        for (name, value) in &headers {
            own.push(name.clone(), value.clone());
        }
        let source = Response::new(
            status,
            own,
            stream
                .clone()
                .map(|s| Rc::new(Shared(s)) as Rc<dyn BodyStream>),
        );
        let answer = FetchResponse {
            status,
            headers: Rc::new(FakeHeaders(headers)),
            body: stream.map(|s| Rc::new(Shared(s)) as Rc<dyn ResponseBody>),
            source: Some(Rc::new(source)),
        };
        let answer = match failure {
            Some(message) => Err(AppError::new(message)),
            None => Ok(answer),
        };
        match after {
            None => done(answer),
            Some(ms) => later(ms, request.signal.as_ref(), 1, move || answer),
        }
    }
}
