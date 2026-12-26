//! `rag/embeddings/ollama-embeddings.ts`: a local Ollama, by its batch endpoint `/api/embed`, or
//! one text at a time by `/api/embeddings` where that fails.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::MetaValue;
use sb_net::net::{Fetch, RequestInit, Response};
use sb_rt::{start, yield_now};
use sb_security::security::browser_security::FetchBody;

use super::{logged, logger, numbers, response_json};
use crate::rag::error::meta;

const KNOWN_MODELS: [(&str, f64); 8] = [
    ("nomic-embed-text", 768.0),
    ("mxbai-embed-large", 1024.0),
    ("all-minilm", 384.0),
    ("bge-m3", 1024.0),
    ("bge-large", 1024.0),
    ("snowflake-arctic-embed", 1024.0),
    ("snowflake-arctic-embed2", 1024.0),
    ("granite-embedding", 384.0),
];

#[derive(Clone, Debug, Default)]
pub struct OllamaEmbeddingOptions {
    pub model: Option<String>,
    pub base_url: Option<String>,
}

struct Inner {
    fetch: Rc<dyn Fetch>,
    name: String,
    dimensions: f64,
    model: String,
    base_url: String,
}

/// A handle; clones are one provider.
#[derive(Clone)]
pub struct OllamaEmbeddingProvider(Rc<Inner>);

fn cannot_read(value: &Value, key: &str) -> Result<(), AppError> {
    if !matches!(value, Value::Null) {
        return Ok(());
    }
    Err(AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(format!("Cannot read properties of null (reading '{key}')"))
    })
}

impl OllamaEmbeddingProvider {
    pub fn new(options: OllamaEmbeddingOptions, fetch: Rc<dyn Fetch>) -> Self {
        let model = options
            .model
            .unwrap_or_else(|| "nomic-embed-text".to_owned());
        // A tag such as `:latest` does not change the size.
        let base_name = model.split(':').next().unwrap_or(&model);
        let known = |name: &str| {
            KNOWN_MODELS
                .iter()
                .find(|(of, _)| *of == name)
                .map(|(_, size)| *size)
        };
        let dimensions = known(&model).or_else(|| known(base_name)).unwrap_or(768.0);
        OllamaEmbeddingProvider(Rc::new(Inner {
            fetch,
            name: format!("ollama:{model}"),
            dimensions,
            base_url: options
                .base_url
                .unwrap_or_else(|| "http://localhost:11434".to_owned()),
            model,
        }))
    }

    async fn embed_texts(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        if texts.is_empty() {
            return Ok(batch(Vec::new(), 0.0));
        }
        let logger = logger()?;
        logged(logger.debug(
            "Ollama embed: starting",
            meta([
                ("texts", MetaValue::from(texts.len() as f64)),
                ("model", self.0.model.as_str().into()),
            ]),
        ))?;

        let provider = self.clone();
        let wanted = texts.clone();
        let tried = start(async move { provider.embed_via_batch_endpoint(wanted).await }).await;
        let tried = tried.and_then(|result| {
            logged(logger.debug(
                "Ollama embed: completed via /api/embed",
                meta([("texts", MetaValue::from(texts.len() as f64))]),
            ))?;
            Ok(result)
        });
        match tried {
            Ok(result) => Ok(result),
            Err(error) => {
                logged(logger.debug(
                    "Ollama embed: /api/embed failed, falling back to /api/embeddings",
                    meta([("error", error.message.as_str().into())]),
                ))?;
                let provider = self.clone();
                let sequential =
                    start(async move { provider.embed_via_sequential_endpoint(texts).await });
                yield_now().await;
                sequential.await
            }
        }
    }

    async fn post(&self, url: &str, key: &str, value: Value) -> Result<Response, AppError> {
        let mut body = Object::new();
        body.insert("model", Value::String(self.0.model.as_str().into()));
        body.insert(key, value);
        let body =
            json::stringify(&Value::Object(body)).map_err(|error| AppError::new(error.message))?;
        let init = RequestInit {
            method: Some("POST".to_owned()),
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: Some(FetchBody::Text(body)),
            ..RequestInit::default()
        };
        self.0.fetch.fetch(url, init).await.map_err(AppError::from)
    }

    async fn embed_via_batch_endpoint(
        &self,
        texts: Vec<JsString>,
    ) -> Result<EmbeddingBatch, AppError> {
        let url = format!("{}/api/embed", self.0.base_url);
        let input = Value::Array(texts.into_iter().map(Value::String).collect());
        let response = self.post(&url, "input", input).await?;

        if !response.ok() {
            let body = body_text(&response).await;
            return Err(AppError::new(format!(
                "Ollama /api/embed failed: HTTP {} — {body}",
                sb_js::number::number_to_string(response.status)
            )));
        }

        let data = response_json(&response).await?;
        cannot_read(&data, "prompt_eval_count")?;
        let total = data
            .get("prompt_eval_count")
            .filter(|c| !matches!(c, Value::Null))
            .map_or(0.0, super::number_of);
        let embeddings = match data.get("embeddings") {
            Some(Value::Array(items)) => items.iter().map(|v| numbers(Some(v))).collect(),
            _ => Vec::new(),
        };
        Ok(batch(embeddings, total))
    }

    async fn embed_via_sequential_endpoint(
        &self,
        texts: Vec<JsString>,
    ) -> Result<EmbeddingBatch, AppError> {
        let logger = logger()?;
        let url = format!("{}/api/embeddings", self.0.base_url);
        let total = texts.len() as f64;
        let mut embeddings = Vec::new();

        for (i, text) in texts.into_iter().enumerate() {
            logged(logger.debug(
                "Ollama embed: sequential request",
                meta([
                    ("index", MetaValue::from(i as f64)),
                    ("total", MetaValue::from(total)),
                ]),
            ))?;
            let response = self.post(&url, "prompt", Value::String(text)).await?;
            if !response.ok() {
                let body = body_text(&response).await;
                return Err(AppError::new(format!(
                    "Ollama /api/embeddings failed for text[{i}]: HTTP {} — {body}",
                    sb_js::number::number_to_string(response.status)
                )));
            }
            let data = response_json(&response).await?;
            cannot_read(&data, "embedding")?;
            embeddings.push(numbers(data.get("embedding")));
        }

        // This endpoint counts no tokens.
        Ok(batch(embeddings, 0.0))
    }
}

/// `await response.text().catch(() => "(unreadable)")`.
async fn body_text(response: &Response) -> String {
    response
        .text()
        .await
        .unwrap_or_else(|_| "(unreadable)".to_owned())
}

fn batch(embeddings: Vec<Vec<f64>>, total_tokens: f64) -> EmbeddingBatch {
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
impl IEmbeddingProvider for OllamaEmbeddingProvider {
    fn name(&self) -> String {
        self.0.name.clone()
    }

    fn dimensions(&self) -> f64 {
        self.0.dimensions
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.embed_texts(texts).await
    }
}
