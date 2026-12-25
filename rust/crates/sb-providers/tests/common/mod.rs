//! Stand-ins for the collaborators the ported tests mock.
#![allow(dead_code, clippy::unwrap_used)]

pub mod chain;
pub mod wire;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{self, Value};
use sb_providers::common::cli_process::*;
use sb_providers::common::openai_subscription_auth::{Fetch, FetchRequest, FetchResponse};
use sb_rt::{Task, run, use_virtual_time};

/// A CLI login in flight is the thread's: each test that starts one has its own thread, and a
/// clock that only moves when told to.
pub fn isolated<F: Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
    std::thread::spawn(move || {
        run(async move {
            use_virtual_time();
            test().await;
        })
        .unwrap();
    })
    .join()
    .unwrap();
}

/// `vi.fn().mockReturnValue(result)` for `spawnSync`.
pub struct Sync {
    result: Result<SyncResult, String>,
    pub calls: RefCell<Vec<(String, Vec<String>, SyncOptions)>>,
}

impl Sync {
    pub fn returning(result: SyncResult) -> Self {
        Self {
            result: Ok(result),
            calls: RefCell::default(),
        }
    }

    pub fn exiting(status: i32) -> Self {
        Self::returning(SyncResult {
            status: Some(status),
            ..SyncResult::default()
        })
    }

    pub fn throwing(message: &str) -> Self {
        Self {
            result: Err(message.to_owned()),
            calls: RefCell::default(),
        }
    }

    pub fn call(&self) -> (String, Vec<String>, SyncOptions) {
        self.calls.borrow()[0].clone()
    }
}

impl SpawnSync for Sync {
    fn spawn_sync(
        &self,
        command: &str,
        args: &[&str],
        options: SyncOptions,
    ) -> Result<SyncResult, AppError> {
        self.calls.borrow_mut().push((
            command.to_owned(),
            args.iter().map(|a| (*a).to_owned()).collect(),
            options,
        ));
        self.result.clone().map_err(AppError::new)
    }
}

#[derive(Default)]
pub struct Child {
    listener: RefCell<Option<LoginListener>>,
    pub unrefs: RefCell<usize>,
}

impl Child {
    fn emit(&self, event: LoginEvent) {
        let listener = self.listener.borrow().clone();
        (listener.unwrap())(event);
    }

    pub fn stdout(&self, text: &str) {
        self.emit(LoginEvent::Data(OutputStream::Stdout, text.into()));
    }

    pub fn stderr(&self, text: &str) {
        self.emit(LoginEvent::Data(OutputStream::Stderr, text.into()));
    }

    pub fn exit(&self, code: i32) {
        self.emit(LoginEvent::Exit(Some(code)));
    }
}

struct Handle(Rc<Child>);

impl LoginChild for Handle {
    fn remove_data_listeners(&self, _: OutputStream) {}
    fn unref(&self) {
        *self.0.unrefs.borrow_mut() += 1;
    }
}

/// `vi.fn().mockReturnValue(child)` for `spawn`.
#[derive(Default)]
pub struct Spawn {
    pub child: Rc<Child>,
    pub calls: RefCell<Vec<(String, Vec<String>, LoginSpawnOptions)>>,
}

impl LoginSpawn for Spawn {
    fn spawn(
        &self,
        command: &str,
        args: &[&str],
        options: LoginSpawnOptions,
        listener: LoginListener,
    ) -> Result<Rc<dyn LoginChild>, AppError> {
        self.calls.borrow_mut().push((
            command.to_owned(),
            args.iter().map(|a| (*a).to_owned()).collect(),
            options,
        ));
        *self.child.listener.borrow_mut() = Some(listener);
        Ok(Rc::new(Handle(self.child.clone())))
    }
}

/// A `fetch` that answers every call at once with one reply.
pub struct Reply {
    pub ok: bool,
    pub status: f64,
    pub json: String,
    pub calls: RefCell<VecDeque<(String, String)>>,
}

impl Reply {
    pub fn new(ok: bool, status: f64, json: &str) -> Rc<Self> {
        Rc::new(Self {
            ok,
            status,
            json: json.to_owned(),
            calls: RefCell::default(),
        })
    }
}

struct Answer(bool, f64, String);

impl FetchResponse for Answer {
    fn ok(&self) -> bool {
        self.0
    }
    fn status(&self) -> f64 {
        self.1
    }
    fn json(&self) -> Task<Result<Value, AppError>> {
        let task = Task::pending();
        task.settle(Ok(json::parse(&self.2).unwrap()));
        task
    }
}

impl Fetch for Reply {
    fn fetch(&self, request: FetchRequest) -> Task<Result<Rc<dyn FetchResponse>, AppError>> {
        self.calls
            .borrow_mut()
            .push_back((request.url.clone(), request.body.clone()));
        let task = Task::pending();
        task.settle(Ok(
            Rc::new(Answer(self.ok, self.status, self.json.clone())) as Rc<dyn FetchResponse>
        ));
        task
    }
}

fn base64url(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(char::from(DIGITS[(n >> (18 - 6 * i) & 63) as usize]));
        }
    }
    out
}

/// A token expiring `seconds` from now; `claims` are further members, `,"k":v` each.
pub fn jwt(seconds: i64, claims: &str) -> String {
    let exp = (sb_rt::date_now() / 1000.0).floor() as i64 + seconds;
    format!(
        "{}.{}.sig",
        base64url(br#"{"alg":"none","typ":"JWT"}"#),
        base64url(format!(r#"{{"exp":{exp}{claims}}}"#).as_bytes())
    )
}

/// As [`isolated`], with the real clock: for tests that talk to a server.
pub fn isolated_real<F: Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
    std::thread::spawn(move || {
        run(async move { test().await }).unwrap();
    })
    .join()
    .unwrap();
}
