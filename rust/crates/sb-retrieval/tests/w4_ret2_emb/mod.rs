//! What the ported `rag/embeddings/*.test.ts` files share: the logger, a scripted `fetch` and a
//! scripted inner provider.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::rc::Rc;
use std::sync::OnceLock;

use sb_contracts::AppError;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_js::JsString;
use sb_js::json::{Value, parse, stringify};
use sb_log::create_logger;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_replay::TempDir;
use sb_rt::{Task, start};
use sb_security::security::browser_security::FetchBody;

/// The body of a test: the process has one logger, and `run` one thread.
pub fn run(test: impl Future<Output = ()> + 'static) {
    static LOG: OnceLock<TempDir> = OnceLock::new();
    LOG.get_or_init(|| {
        let dir = TempDir::new().unwrap();
        create_logger("error", &format!("{}/test.log", dir.path())).unwrap();
        dir
    });
    sb_rt::run(test).unwrap();
}

/// `provider.embed(texts)`.
pub async fn embed<P>(provider: &Rc<P>, texts: &[&str]) -> Result<EmbeddingBatch, AppError>
where
    P: IEmbeddingProvider + ?Sized + 'static,
{
    let provider = provider.clone();
    let texts: Vec<JsString> = texts.iter().map(|t| JsString::from(*t)).collect();
    start(async move { provider.embed(texts).await }).await
}

// ─── JSON ────────────────────────────────────────────────────────────────────

pub fn num(n: f64) -> Value {
    Value::Number(n)
}

pub fn text(s: &str) -> Value {
    Value::String(s.into())
}

pub fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

pub fn vector(v: &[f64]) -> Value {
    list(v.iter().copied().map(num))
}

// ─── fetch ───────────────────────────────────────────────────────────────────

#[derive(Clone)]
pub enum Reply {
    Answer(f64, Value),
    Throws(&'static str),
}

pub fn ok(body: Value) -> Reply {
    Reply::Answer(200.0, body)
}

pub fn status(status: f64, error: &str) -> Reply {
    Reply::Answer(status, sb_replay::object([("error", text(error))]))
}

pub struct Call {
    pub url: String,
    pub method: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Call {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(of, _)| of == name)
            .map(|(_, value)| value.as_str())
    }

    /// A member of the JSON body.
    pub fn member(&self, key: &str) -> Value {
        parse(&self.body).unwrap().get(key).unwrap().clone()
    }
}

/// `once` answers one call each, then `always`; a call past both fails the test.
#[derive(Default)]
pub struct Scripted {
    once: RefCell<VecDeque<Reply>>,
    always: Option<Reply>,
    pub calls: RefCell<Vec<Call>>,
}

impl Scripted {
    pub fn once(replies: impl IntoIterator<Item = Reply>) -> Rc<Self> {
        Rc::new(Self {
            once: RefCell::new(replies.into_iter().collect()),
            ..Self::default()
        })
    }

    pub fn always(reply: Reply) -> Rc<Self> {
        Rc::new(Self {
            always: Some(reply),
            ..Self::default()
        })
    }

    pub fn count(&self) -> usize {
        self.calls.borrow().len()
    }

    pub fn url(&self, call: usize) -> String {
        self.calls.borrow()[call].url.clone()
    }
}

fn done<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

struct Bytes(RefCell<Option<Vec<u8>>>);

impl BodyStream for Bytes {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        done(Ok(self.0.borrow_mut().take()))
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        done(Ok(()))
    }
}

impl Fetch for Scripted {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match &init.body {
            Some(FetchBody::Text(body)) => body.to_string(),
            Some(FetchBody::Bytes(body)) => String::from_utf8_lossy(body).into_owned(),
            None => String::new(),
        };
        self.calls.borrow_mut().push(Call {
            url: url.to_owned(),
            method: init.method,
            headers: init.headers,
            body,
        });
        let next = self.once.borrow_mut().pop_front();
        match next
            .or_else(|| self.always.clone())
            .expect("an unscripted fetch")
        {
            Reply::Throws(message) => done(Err(Thrown::error(message))),
            Reply::Answer(status, body) => {
                let bytes = stringify(&body).unwrap().into_bytes();
                let stream: Rc<dyn BodyStream> = Rc::new(Bytes(RefCell::new(Some(bytes))));
                done(Ok(Response::new(status, Headers::new(), Some(stream))))
            }
        }
    }

    fn random(&self) -> f64 {
        0.5
    }
}

// ─── the inner provider of the cache ─────────────────────────────────────────

pub struct Inner {
    name: &'static str,
    dimensions: f64,
    once: RefCell<VecDeque<EmbeddingBatch>>,
    pub always: RefCell<Option<EmbeddingBatch>>,
    /// The texts of each call.
    pub calls: RefCell<Vec<Vec<String>>>,
}

impl Inner {
    pub fn new(name: &'static str, dimensions: f64) -> Rc<Self> {
        Rc::new(Self {
            name,
            dimensions,
            once: RefCell::default(),
            always: RefCell::default(),
            calls: RefCell::default(),
        })
    }

    pub fn answer(&self, embeddings: Vec<Vec<f64>>, total_tokens: f64) {
        self.once
            .borrow_mut()
            .push_back(answer(embeddings, total_tokens));
    }

    pub fn count(&self) -> usize {
        self.calls.borrow().len()
    }
}

pub fn answer(embeddings: Vec<Vec<f64>>, total_tokens: f64) -> EmbeddingBatch {
    EmbeddingBatch {
        embeddings,
        usage: EmbeddingUsage {
            total_tokens,
            prompt_tokens: None,
        },
        model: None,
        dimensions: None,
    }
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Inner {
    fn name(&self) -> String {
        self.name.to_owned()
    }

    fn dimensions(&self) -> f64 {
        self.dimensions
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.calls
            .borrow_mut()
            .push(texts.iter().map(JsString::to_string_lossy).collect());
        let next = self.once.borrow_mut().pop_front();
        Ok(next
            .or_else(|| self.always.borrow().clone())
            .expect("an unscripted embed"))
    }
}
