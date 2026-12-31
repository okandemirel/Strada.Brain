//! The global `fetch` as the skill registry and the web-search skill take it.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_extensions::skills::bundled::web_search::{
    BodyReader, PlainFetch, PlainResponse, ResponseReading,
};
use sb_extensions::skills::skill_registry_client::{FetchResponse as Registry, RegistryFetch};
use sb_js::json::Object;
use sb_net::net::{Body, Client, Fetch, RequestInit, Response, Thrown};
use sb_rt::{AbortSignal, Task, start};
use sb_security::security::browser_security::FetchResponse;

fn headers(given: &Object) -> Vec<(String, String)> {
    given
        .iter()
        .filter_map(|(name, value)| {
            let value = value.as_str()?;
            Some((name.to_string_lossy(), value.to_string_lossy()))
        })
        .collect()
}

/// `response.arrayBuffer()`.
async fn whole(body: Option<Body>) -> Result<Vec<u8>, Thrown> {
    let mut bytes = Vec::new();
    if let Some(body) = body {
        while let Some(chunk) = body.read().await? {
            bytes.extend_from_slice(&chunk);
        }
    }
    Ok(bytes)
}

pub struct ProductRegistryFetch(pub Client);

impl RegistryFetch for ProductRegistryFetch {
    fn fetch(&self, url: &str, timeout_ms: f64) -> Task<Result<Registry, String>> {
        let answered = AbortSignal::timeout(timeout_ms)
            .map_err(|e| e.to_string())
            .map(|signal| {
                let init = RequestInit {
                    signal: Some(signal),
                    ..Default::default()
                };
                self.0.fetch(url, init)
            });
        start(async move {
            let response = answered?.await.map_err(message)?;
            Ok(Registry {
                status: response.status as u16,
                status_text: response.status_text.clone(),
                body: whole(response.body).await.map_err(message)?,
            })
        })
    }
}

fn message(thrown: Thrown) -> String {
    AppError::from(thrown).message
}

struct Reader(Body);

impl BodyReader for Reader {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, AppError>> {
        let read = self.0.read();
        start(async move { read.await.map_err(AppError::from) })
    }

    fn cancel(&self) -> Task<Result<(), AppError>> {
        let cancelled = self.0.cancel();
        start(async move { cancelled.await.map_err(AppError::from) })
    }
}

/// What the pinned transport's responses carry as their source.
pub struct ProductResponseReading;

fn source(response: &FetchResponse) -> Option<&Response> {
    response.source.as_ref()?.downcast_ref::<Response>()
}

impl ResponseReading for ProductResponseReading {
    fn status_text(&self, response: &FetchResponse) -> String {
        source(response).map_or_else(String::new, |response| response.status_text.clone())
    }

    fn reader(&self, response: &FetchResponse) -> Option<Rc<dyn BodyReader>> {
        let body = source(response)?.body.clone()?;
        Some(Rc::new(Reader(body)))
    }
}

struct Plain {
    status: f64,
    body: Option<Body>,
}

impl PlainResponse for Plain {
    fn status(&self) -> f64 {
        self.status
    }

    fn bytes(&self) -> Task<Result<Vec<u8>, AppError>> {
        let body = self.body.clone();
        start(async move { whole(body).await.map_err(AppError::from) })
    }
}

pub struct ProductPlainFetch(pub Client);

impl PlainFetch for ProductPlainFetch {
    fn fetch(
        &self,
        url: &str,
        given: Object,
        signal: AbortSignal,
    ) -> Task<Result<Rc<dyn PlainResponse>, AppError>> {
        let answered = self.0.fetch(
            url,
            RequestInit {
                headers: headers(&given),
                signal: Some(signal),
                ..Default::default()
            },
        );
        start(async move {
            let response = answered.await.map_err(AppError::from)?;
            Ok(Rc::new(Plain {
                status: response.status,
                body: response.body,
            }) as Rc<dyn PlainResponse>)
        })
    }
}
