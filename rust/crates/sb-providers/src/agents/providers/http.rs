//! The HTTP seam of the providers: `fetch` is sb-net's, the retry loop too. This module adds
//! what the vendor files share around them.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::Value;
use sb_net::common::fetch_with_retry::{FetchWithRetryOptions, fetch_with_retry};
use sb_net::net::{Body, Client, Fetch, RequestInit, Response, Thrown};
use sb_rt::{AbortSignal, Task, start, yield_now};
use sb_security::security::browser_security::FetchBody;

use super::jsv::json_parse;
use crate::common::openai_subscription_auth as auth;

/// `fetch` as the providers call it.
pub type Http = Rc<dyn Fetch>;

/// Node's `fetch`: what the providers use when the caller passes nothing else.
pub fn default_http() -> Http {
    Rc::new(Client::global())
}

pub(crate) fn post(
    headers: Vec<(String, String)>,
    body: String,
    signal: Option<AbortSignal>,
) -> RequestInit {
    RequestInit {
        method: Some("POST".to_owned()),
        headers,
        body: Some(FetchBody::Text(body)),
        signal,
        manual_redirect: false,
    }
}

pub(crate) fn get(headers: Vec<(String, String)>, signal: Option<AbortSignal>) -> RequestInit {
    RequestInit {
        method: Some("GET".to_owned()),
        headers,
        body: None,
        signal,
        manual_redirect: false,
    }
}

pub(crate) fn headers<const N: usize>(entries: [(&str, &str); N]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

pub(crate) fn net_error(thrown: Thrown) -> AppError {
    AppError::from(thrown)
}

/// `await fetch(url, init)`.
pub(crate) async fn fetch(http: &Http, url: &str, init: RequestInit) -> Result<Response, AppError> {
    http.fetch(url, init).await.map_err(net_error)
}

/// The providers' `fetchWithRetry` call, as a promise.
pub(crate) fn with_retry(
    http: &Http,
    url: String,
    init: RequestInit,
    options: FetchWithRetryOptions,
) -> Task<Result<Response, AppError>> {
    let http = http.clone();
    start(async move {
        fetch_with_retry(http, url, init, options)
            .await
            .map_err(net_error)
    })
}

/// `await response.text()`.
pub(crate) async fn text(response: &Response) -> Result<String, AppError> {
    response.text().await.map_err(net_error)
}

/// `await response.json()`.
pub(crate) async fn json(response: &Response) -> Result<Value, AppError> {
    let text = text(response).await?;
    json_parse(&text)
}

/// `await response.body?.cancel()`.
pub(crate) async fn cancel_body(response: &Response) -> Result<(), AppError> {
    match &response.body {
        Some(body) => body.cancel().await.map_err(net_error),
        // `await undefined` is a tick too.
        None => {
            yield_now().await;
            Ok(())
        }
    }
}

/// `await reader.read()` of a body fetched with `signal`. Node's `fetch` fails a read made after
/// an abort even when the whole body has arrived; sb-net's body follows the signal only until
/// then.
pub(crate) async fn read(
    body: &Body,
    signal: Option<&AbortSignal>,
) -> Result<Option<Vec<u8>>, Thrown> {
    let read = body.read().await;
    match signal.and_then(AbortSignal::reason) {
        Some(reason) => Err(Thrown::from_reason(&reason)),
        None => read,
    }
}

/// `releaseStreamReader`: the body is let go, whatever cancelling it says.
pub(crate) fn release(body: &Body) {
    drop(body.cancel());
}

/// `new TextDecoder()` fed with `{ stream: true }`: UTF-8 across chunk boundaries, the byte order
/// mark cut once, U+FFFD for what is not UTF-8. It is never flushed.
#[derive(Default)]
pub(crate) struct Utf8Stream {
    held: Vec<u8>,
    started: bool,
}

impl Utf8Stream {
    pub(crate) fn decode(&mut self, chunk: &[u8], into: &mut String) {
        let mut bytes = std::mem::take(&mut self.held);
        bytes.extend_from_slice(chunk);
        let mut rest = bytes.as_slice();
        if !self.started {
            const BOM: &[u8] = b"\xef\xbb\xbf";
            if rest.len() < BOM.len() && BOM.starts_with(rest) {
                self.held = rest.to_vec();
                return;
            }
            rest = rest.strip_prefix(BOM).unwrap_or(rest);
            self.started = true;
        }
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    into.push_str(text);
                    return;
                }
                Err(error) => {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    into.push_str(&String::from_utf8_lossy(valid));
                    match error.error_len() {
                        Some(n) => {
                            into.push('\u{fffd}');
                            rest = &after[n..];
                        }
                        None => {
                            self.held = after.to_vec();
                            return;
                        }
                    }
                }
            }
        }
    }
}

/// The global `fetch` as the credential refresh of this crate takes it.
pub struct AuthFetch(pub Http);

struct AuthResponse(Response);

impl auth::FetchResponse for AuthResponse {
    fn ok(&self) -> bool {
        self.0.ok()
    }

    fn status(&self) -> f64 {
        self.0.status
    }

    fn json(&self) -> Task<Result<Value, AppError>> {
        let body = self.0.text();
        start(async move { json_parse(&body.await.map_err(net_error)?) })
    }
}

impl auth::Fetch for AuthFetch {
    fn fetch(
        &self,
        request: auth::FetchRequest,
    ) -> Task<Result<Rc<dyn auth::FetchResponse>, AppError>> {
        let init = RequestInit {
            method: Some(request.method.to_owned()),
            headers: request
                .headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            body: Some(FetchBody::Text(request.body)),
            signal: None,
            manual_redirect: false,
        };
        let pending = self.0.fetch(&request.url, init);
        start(async move {
            let response = pending.await.map_err(net_error)?;
            Ok(Rc::new(AuthResponse(response)) as Rc<dyn auth::FetchResponse>)
        })
    }
}
