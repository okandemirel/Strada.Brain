//! Stand-ins for what the ported tests mock: `fetch`, the logger, a response body.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

pub mod servers;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::rc::Rc;
use std::sync::OnceLock;

use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_replay::TempDir;
use sb_rt::{Task, run, use_virtual_time};

/// The process's logger, made once: the original mocks it away.
pub fn logger() -> &'static sb_log::Logger {
    static DIR: OnceLock<TempDir> = OnceLock::new();
    let dir = DIR.get_or_init(|| TempDir::new().unwrap());
    sb_log::create_logger("error", &format!("{}/test.log", dir.path())).unwrap()
}

/// `vi.useFakeTimers()`: a run whose clock jumps to the next timer.
pub fn on_fake_timers<F: Future<Output = ()> + 'static>(test: F) {
    logger();
    run(async move {
        use_virtual_time();
        test.await;
    })
    .unwrap();
}

/// A run on the real clock.
pub fn on_real_timers<F: Future<Output = ()> + 'static>(test: F) {
    logger();
    run(test).unwrap();
}

pub fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

// ── Bodies ─────────────────────────────────────────────────────────────────

/// `new ReadableStream(..)` with chunks ready, one repeated for ever, or held back until
/// [`Stream::release`].
#[derive(Default)]
pub struct Stream {
    ready: RefCell<VecDeque<Vec<u8>>>,
    endless: Option<Vec<u8>>,
    open: Cell<bool>,
    waiting: RefCell<Option<Read>>,
}

impl Stream {
    pub fn of(chunks: &[&[u8]]) -> Rc<Self> {
        Rc::new(Self {
            ready: RefCell::new(chunks.iter().map(|c| c.to_vec()).collect()),
            ..Self::default()
        })
    }

    /// Never closes on its own.
    pub fn open() -> Rc<Self> {
        Rc::new(Self {
            open: Cell::new(true),
            ..Self::default()
        })
    }

    pub fn endless(chunk: &[u8]) -> Rc<Self> {
        Rc::new(Self {
            endless: Some(chunk.to_vec()),
            ..Self::default()
        })
    }

    /// `controller.enqueue(chunk); controller.close()`.
    pub fn release(&self, chunk: &[u8]) {
        self.open.set(false);
        match self.waiting.borrow_mut().take() {
            Some(waiting) => waiting.settle(Ok(Some(chunk.to_vec()))),
            None => self.ready.borrow_mut().push_back(chunk.to_vec()),
        }
    }
}

impl BodyStream for Stream {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        if let Some(chunk) = self.ready.borrow_mut().pop_front() {
            return settled(Ok(Some(chunk)));
        }
        if let Some(chunk) = &self.endless {
            return settled(Ok(Some(chunk.clone())));
        }
        if !self.open.get() {
            return settled(Ok(None));
        }
        let task = Task::pending();
        *self.waiting.borrow_mut() = Some(task.clone());
        task
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.open.set(false);
        self.ready.borrow_mut().clear();
        if let Some(waiting) = self.waiting.borrow_mut().take() {
            waiting.settle(Ok(None));
        }
        settled(Ok(()))
    }
}

/// `new Response(body, { status, headers })`.
pub fn response(status: u16, headers: &[(&str, &str)], body: &str) -> Response {
    let mut init = Vec::new();
    for (name, value) in headers {
        init.push(((*name).to_owned(), (*value).to_owned()));
    }
    Response::new(
        f64::from(status),
        Headers::from_init(&init).unwrap(),
        Some(Stream::of(&[body.as_bytes()])),
    )
}

pub fn streaming(body: Rc<Stream>) -> Response {
    Response::new(200.0, Headers::from_init(&[]).unwrap(), Some(body))
}

// ── `fetch` ────────────────────────────────────────────────────────────────

pub type Answer = Result<Response, Thrown>;
type Reply = Box<dyn Fn(&str) -> Answer>;
type Read = Task<Result<Option<Vec<u8>>, Thrown>>;

/// `vi.fn()` standing for `fetch`: the answers queued once, then the standing one.
#[derive(Default)]
pub struct Spy {
    once: RefCell<VecDeque<Answer>>,
    always: RefCell<Option<Reply>>,
    pub calls: RefCell<Vec<String>>,
}

impl Spy {
    pub fn new() -> Rc<Self> {
        Rc::default()
    }

    pub fn once(&self, answer: Answer) -> &Self {
        self.once.borrow_mut().push_back(answer);
        self
    }

    pub fn always(&self, answer: impl Fn(&str) -> Answer + 'static) -> &Self {
        *self.always.borrow_mut() = Some(Box::new(answer));
        self
    }

    pub fn times(&self) -> usize {
        self.calls.borrow().len()
    }
}

impl Fetch for Spy {
    fn fetch(&self, url: &str, _init: RequestInit) -> Task<Answer> {
        self.calls.borrow_mut().push(url.to_owned());
        let queued = self.once.borrow_mut().pop_front();
        let answer = queued.unwrap_or_else(|| {
            let always = self.always.borrow();
            always.as_ref().expect("an answer for this call")(url)
        });
        settled(answer)
    }

    /// The jitter, held at its middle.
    fn random(&self) -> f64 {
        0.5
    }
}
