//! The global `fetch` as the skill registry takes it.

use sb_contracts::AppError;
use sb_extensions::skills::skill_registry_client::{FetchResponse as Registry, RegistryFetch};
use sb_net::net::{Body, Client, Fetch, RequestInit, Thrown};
use sb_rt::{AbortSignal, Task, start};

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
