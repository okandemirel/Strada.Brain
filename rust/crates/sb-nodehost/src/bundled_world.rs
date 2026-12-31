//! What the shipped `web-search` skill reaches the network through on a machine: undici's
//! `Agent` and `fetch`, and the global `fetch`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_extensions::skills::bundled::web_search::{
    BodyReader, PlainFetch, PlainResponse, ResponseReading, WebWorld,
};
use sb_js::json::{Object, Value};
use sb_net::net::{Body, Client, Fetch, RequestInit, Response, SocketTransport};
use sb_rt::{AbortSignal, Task, start};
use sb_security::security::browser_security::FetchResponse;

struct Reader(Body);

impl BodyReader for Reader {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, AppError>> {
        let chunk = self.0.read();
        start(async move { chunk.await.map_err(AppError::from) })
    }

    fn cancel(&self) -> Task<Result<(), AppError>> {
        let cancelled = self.0.cancel();
        start(async move { cancelled.await.map_err(AppError::from) })
    }
}

struct Reading;

/// The transport's own response, which [`SocketTransport`] puts in `source`.
fn own(response: &FetchResponse) -> Option<&Response> {
    response.source.as_ref()?.downcast_ref::<Response>()
}

impl ResponseReading for Reading {
    fn status_text(&self, response: &FetchResponse) -> String {
        own(response).map_or_else(String::new, |r| r.status_text.clone())
    }

    fn reader(&self, response: &FetchResponse) -> Option<Rc<dyn BodyReader>> {
        let body = own(response)?.body.clone()?;
        Some(Rc::new(Reader(body)))
    }
}

struct Answered(Response);

impl PlainResponse for Answered {
    fn status(&self) -> f64 {
        self.0.status
    }

    fn bytes(&self) -> Task<Result<Vec<u8>, AppError>> {
        let bytes = self.0.array_buffer();
        start(async move { bytes.await.map_err(AppError::from) })
    }
}

struct Global(Client);

impl PlainFetch for Global {
    fn fetch(
        &self,
        url: &str,
        headers: Object,
        signal: AbortSignal,
    ) -> Task<Result<Rc<dyn PlainResponse>, AppError>> {
        let headers = headers
            .iter()
            .filter_map(|(name, value)| match value {
                Value::String(value) => Some((name.to_string_lossy(), value.to_string_lossy())),
                _ => None,
            })
            .collect();
        let init = RequestInit {
            headers,
            signal: Some(signal),
            ..RequestInit::default()
        };
        let answered = self.0.fetch(url, init);
        start(async move {
            let response = answered.await.map_err(AppError::from)?;
            Ok(Rc::new(Answered(response)) as Rc<dyn PlainResponse>)
        })
    }
}

pub(crate) fn system_web() -> WebWorld {
    WebWorld {
        transport: Rc::new(SocketTransport::default()),
        reading: Rc::new(Reading),
        fetch: Rc::new(Global(Client::global())),
        resolver: None,
    }
}
