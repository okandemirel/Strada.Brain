//! What the mesh, audio, asset store, scene, link and prerender tests share.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_js::json::Object;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_rt::{Task, start};

pub fn ready<T: Clone + 'static>(value: T) -> Task<T> {
    start(async move { value })
}

pub fn block<T: Clone + 'static>(future: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(async move { start(future).await }).unwrap()
}

pub fn object(json: &str) -> Object {
    sb_js::json::parse(json)
        .unwrap()
        .as_object()
        .cloned()
        .unwrap()
}

/// `tool.execute(input, context)`; `input` is JSON.
pub fn execute(
    tool: impl IToolBase + 'static,
    input: &str,
    context: ToolContext,
) -> ToolExecutionResult {
    let input = object(input);
    let tool = Rc::new(tool);
    let out = block(async move { Rc::new(tool.execute(input, context).await) });
    out.as_ref().as_ref().unwrap().clone()
}

struct Chunk(RefCell<Option<Vec<u8>>>);

impl BodyStream for Chunk {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        ready(Ok(self.0.borrow_mut().take()))
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        ready(Ok(()))
    }
}

pub fn response(status: u16, body: &[u8]) -> Response {
    Response::new(
        f64::from(status),
        Headers::default(),
        Some(Rc::new(Chunk(RefCell::new(Some(body.to_vec()))))),
    )
}

#[derive(Clone)]
pub struct Seen {
    pub url: String,
    pub authorization: Option<String>,
    pub body: String,
}

type Answer = Box<dyn Fn(&str) -> (u16, Vec<u8>)>;

/// A fetch answered by the test, which keeps what it was asked.
pub struct Net {
    pub seen: RefCell<Vec<Seen>>,
    answer: Answer,
}

impl Net {
    pub fn new(answer: impl Fn(&str) -> (u16, Vec<u8>) + 'static) -> Rc<Self> {
        Rc::new(Net {
            seen: RefCell::default(),
            answer: Box::new(answer),
        })
    }
}

impl Fetch for Net {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match &init.body {
            Some(sb_security::security::browser_security::FetchBody::Text(text)) => text.clone(),
            _ => String::new(),
        };
        self.seen.borrow_mut().push(Seen {
            url: url.to_owned(),
            authorization: init
                .headers
                .iter()
                .find(|(key, _)| key.as_str() == "Authorization")
                .map(|(_, value)| value.clone()),
            body,
        });
        let (status, bytes) = (self.answer)(url);
        ready(Ok(response(status, &bytes)))
    }
}
