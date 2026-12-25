//! A scripted server on this machine for the ported provider tests: it stands where the original
//! tests stub `fetch`, and `requests()` is what `fetch.mock.calls` held.
#![allow(dead_code, clippy::unwrap_used)]

use std::rc::Rc;

use sb_js::json::{self, Value};
use sb_net::net::{Client, Fetch, RequestInit, Response, Thrown};
use sb_providers::agents::providers::http::Http;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
pub use sb_replay::sink::{Body, Reply, Request, Sink};
use sb_rt::Task;

/// A server that answers each request with the next reply, and the last one again after that.
pub struct Server(pub Sink);

impl Server {
    pub fn new(mut replies: Vec<Reply>) -> Self {
        for reply in &mut replies {
            reply
                .headers
                .push(("connection".to_owned(), "close".to_owned()));
        }
        let mut served = 0;
        let sink = Sink::start(Box::new(move |_| {
            let reply = replies.get(served.min(replies.len().saturating_sub(1)));
            served += 1;
            reply.cloned()
        }))
        .unwrap();
        Server(sink)
    }

    /// `http://127.0.0.1:port`, a base URL.
    pub fn origin(&self) -> String {
        self.0.origin()
    }

    /// The requests since the last call.
    pub fn requests(&self) -> Vec<Request> {
        self.0.take()
    }

    /// The bodies of those requests, as JSON.
    pub fn bodies(&self) -> Vec<Value> {
        self.requests()
            .iter()
            .map(|r| json::parse(&String::from_utf8_lossy(&r.body)).unwrap())
            .collect()
    }

    /// `fetch`, with the hosts the clients name for themselves sent here too.
    pub fn http(&self) -> Http {
        Rc::new(Local(self.origin()))
    }

    pub fn deps(&self) -> ProviderDeps {
        ProviderDeps {
            http: self.http(),
            env: Default::default(),
            spawn_sync: Rc::new(Codex),
        }
    }
}

struct Local(String);

impl Fetch for Local {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let url = ["https://chatgpt.com", "https://auth.openai.com"]
            .iter()
            .find_map(|host| Some(format!("{}{}", self.0, url.strip_prefix(host)?)))
            .unwrap_or_else(|| url.to_owned());
        Client::global().fetch(&url, init)
    }
}

/// `codex --version`: no test starts the real one.
struct Codex;

impl SpawnSync for Codex {
    fn spawn_sync(
        &self,
        _: &str,
        _: &[&str],
        _: SyncOptions,
    ) -> Result<SyncResult, sb_contracts::AppError> {
        Ok(SyncResult {
            status: Some(0),
            stdout: Some("codex-cli 0.150.0\n".to_owned()),
            ..SyncResult::default()
        })
    }
}

/// `new Response(JSON.stringify(value), { status })`.
pub fn json_reply(status: u16, body: &str) -> Reply {
    Reply::json(status, body)
}

/// A reply with a header of its own, such as `retry-after`.
pub fn with_header(mut reply: Reply, name: &str, value: &str) -> Reply {
    reply.headers.push((name.to_owned(), value.to_owned()));
    reply
}

/// Server-sent events, each string a chunk.
pub fn sse(pieces: &[&str]) -> Reply {
    Reply {
        status: 200,
        headers: vec![("content-type".to_owned(), "text/event-stream".to_owned())],
        body: Body::Stream(pieces.iter().map(|p| p.as_bytes().to_vec()).collect()),
    }
}

/// `test` on a runtime of its own thread.
pub fn run<F: std::future::Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
    // The clients log through the process's logger, as `getLogger()` wants one.
    static LOG: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    let dir = LOG.get_or_init(|| sb_replay::TempDir::new().unwrap());
    sb_log::create_logger("debug", &dir.join("test.log")).unwrap();
    super::isolated_real(test);
}
