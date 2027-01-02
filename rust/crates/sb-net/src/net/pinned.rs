//! `PinnedTransport` over sockets: an `Agent` whose connections go to the vetted addresses.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_rt::{Task, start};
use sb_security::security::browser_security::{
    DispatchAgent, FetchRequest, FetchResponse, PinnedLookup, PinnedTransport, ResponseBody,
    ResponseHeaders,
};

use crate::net::body::Body;
use crate::net::fetch::{Client, Fetch, RequestInit};
use crate::net::headers::Headers;
use crate::net::thrown::Thrown;
use crate::net::tls::TlsTrust;

struct Agent(Client);

fn done(outcome: Result<(), AppError>) -> Task<Result<(), AppError>> {
    let task = Task::pending();
    task.settle(outcome);
    task
}

impl DispatchAgent for Agent {
    fn close(&self) -> Task<Result<(), AppError>> {
        let drained = self.0.close();
        start(async move {
            drained.await;
            Ok(())
        })
    }

    fn destroy(&self) -> Task<Result<(), AppError>> {
        self.0.destroy();
        done(Ok(()))
    }
}

impl ResponseHeaders for Headers {
    fn get(&self, name: &str) -> Option<String> {
        Headers::get(self, name)
    }

    fn get_set_cookie(&self) -> Option<Vec<String>> {
        Some(
            self.all("set-cookie")
                .iter()
                .map(|v| (*v).to_owned())
                .collect(),
        )
    }
}

impl ResponseBody for Body {
    fn cancel(&self) -> Task<Result<(), AppError>> {
        let cancelled = Body::cancel(self);
        start(async move { cancelled.await.map_err(AppError::from) })
    }
}

fn record(headers: &Object) -> Vec<(String, String)> {
    let text = |value: &Value| match value {
        Value::String(s) => s.to_string_lossy(),
        other => Thrown::Value(other.clone()).to_string(),
    };
    headers
        .iter()
        .map(|(name, value)| (name.to_string_lossy(), text(value)))
        .collect()
}

/// `undici`'s `Agent` and `fetch`. The response's `source` is the [`crate::net::Response`].
#[derive(Default)]
pub struct SocketTransport {
    trust: TlsTrust,
    agents: RefCell<Vec<Weak<Agent>>>,
}

impl SocketTransport {
    pub fn new(trust: TlsTrust) -> Self {
        Self {
            trust,
            agents: RefCell::default(),
        }
    }
}

impl PinnedTransport for SocketTransport {
    fn agent(&self, lookup: PinnedLookup) -> Rc<dyn DispatchAgent> {
        let agent = Rc::new(Agent(Client::pinned(lookup, self.trust.clone())));
        let mut agents = self.agents.borrow_mut();
        agents.retain(|a| a.strong_count() > 0);
        agents.push(Rc::downgrade(&agent));
        agent
    }

    fn fetch(&self, url: &str, request: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
        // The request names its dispatcher: one of the agents made here.
        let named = Rc::as_ptr(&request.dispatcher).cast::<Agent>();
        let client = self
            .agents
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .find(|a| std::ptr::eq(Rc::as_ptr(a), named))
            .map(|a| a.0.clone());
        let init = RequestInit {
            method: Some(request.method),
            headers: record(&request.headers),
            body: request.body,
            signal: request.signal,
            manual_redirect: request.redirect == "manual",
        };
        let answered = client.map(|client| client.fetch(url, init));
        start(async move {
            let Some(answered) = answered else {
                return Err(AppError::new("fetch failed"));
            };
            let response = answered.await.map_err(AppError::from)?;
            let body = response.body.clone().map(|body| {
                let body: Rc<dyn ResponseBody> = Rc::new(body);
                body
            });
            Ok(FetchResponse {
                status: response.status,
                headers: Rc::new(response.headers.clone()),
                body,
                source: Some(Rc::new(response)),
            })
        })
    }
}
