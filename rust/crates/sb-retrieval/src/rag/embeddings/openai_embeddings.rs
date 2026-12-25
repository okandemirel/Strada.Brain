//! `rag/embeddings/openai-embeddings.ts`: the `/embeddings` endpoint of OpenAI and the hosts
//! that speak it, in batches, with `fetchWithRetry`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::MetaValue;
use sb_net::common::fetch_with_retry::{FetchWithRetryOptions, fetch_with_retry};
use sb_net::net::{Fetch, RequestInit};
use sb_rt::start;
use sb_security::security::browser_security::FetchBody;

use super::{logged, logger, numbers, response_json};
use crate::rag::error::meta;

const KNOWN_MODELS: [(&str, f64); 3] = [
    ("text-embedding-3-small", 1536.0),
    ("text-embedding-3-large", 3072.0),
    ("text-embedding-ada-002", 1536.0),
];

/// The native vector size of a model this provider knows.
pub fn known_embedding_dimensions(model: &str) -> Option<f64> {
    KNOWN_MODELS
        .iter()
        .find(|(name, _)| *name == model)
        .map(|(_, size)| *size)
}

const DEFAULT_BATCH_SIZE: f64 = 100.0;
const MAX_RETRIES: f64 = 3.0;

#[derive(Clone, Debug, Default)]
pub struct OpenAIEmbeddingOptions {
    pub api_key: String,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub dimensions: Option<f64>,
    /// Output dimensions to ask the API for (Matryoshka models).
    pub request_dimensions: Option<f64>,
    pub label: Option<String>,
    pub batch_size: Option<f64>,
}

struct Inner {
    fetch: Rc<dyn Fetch>,
    name: String,
    dimensions: f64,
    api_key: String,
    model: String,
    base_url: String,
    batch_size: f64,
    request_dimensions: Option<f64>,
}

/// A handle; clones are one provider.
#[derive(Clone)]
pub struct OpenAIEmbeddingProvider(Rc<Inner>);

fn member<'a>(value: &'a Value, key: &str) -> Result<Option<&'a Value>, AppError> {
    let of = match value {
        Value::Null => "null",
        Value::Undefined => "undefined",
        _ => return Ok(value.get(key)),
    };
    Err(AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(format!("Cannot read properties of {of} (reading '{key}')"))
    })
}

/// `data` put back into the order of the texts, by `index`.
fn in_order(response: &Value) -> Result<Vec<Vec<f64>>, AppError> {
    let undefined = Value::Undefined;
    let data = member(response, "data")?.unwrap_or(&undefined);
    let Value::Array(items) = data else {
        member(data, "slice")?;
        let what = if matches!(data, Value::String(_)) {
            "response.data.slice(...).sort"
        } else {
            "response.data.slice"
        };
        return Err(AppError {
            name: "TypeError".to_owned(),
            ..AppError::new(format!("{what} is not a function"))
        });
    };
    let mut sorted = Vec::with_capacity(items.len());
    for item in items {
        // A list of one is not compared.
        let index = if items.len() > 1 {
            member(item, "index")?.map_or(f64::NAN, super::number_of)
        } else {
            0.0
        };
        sorted.push((index, item));
    }
    sb_js::sort_by(&mut sorted, |a, b| a.0 - b.0);
    sorted
        .into_iter()
        .map(|(_, item)| Ok(numbers(member(item, "embedding")?)))
        .collect()
}

impl OpenAIEmbeddingProvider {
    pub fn new(options: OpenAIEmbeddingOptions, fetch: Rc<dyn Fetch>) -> Self {
        let model = options
            .model
            .unwrap_or_else(|| "text-embedding-3-small".to_owned());
        let dimensions = options
            .request_dimensions
            .or(options.dimensions)
            .or_else(|| known_embedding_dimensions(&model))
            .unwrap_or(1536.0);
        let label = options.label.unwrap_or_else(|| "OpenAI".to_owned());
        OpenAIEmbeddingProvider(Rc::new(Inner {
            fetch,
            name: format!("{label}:{model}"),
            dimensions,
            api_key: options.api_key,
            base_url: options
                .base_url
                .unwrap_or_else(|| "https://api.openai.com/v1".to_owned()),
            batch_size: options.batch_size.unwrap_or(DEFAULT_BATCH_SIZE),
            request_dimensions: options.request_dimensions,
            model,
        }))
    }

    /// The batches of `batch_size` texts.
    fn batches(&self, texts: &[JsString]) -> Vec<Vec<JsString>> {
        let size = self.0.batch_size;
        let mut batches = Vec::new();
        let mut from = 0.0;
        // `slice` cuts fractions off both ends. A size that does not advance ends the list here,
        // where the original never returns.
        while from < texts.len() as f64 {
            let to = from + size;
            let bounds = (from as usize, (to as usize).min(texts.len()));
            batches.push(texts.get(bounds.0..bounds.1).unwrap_or_default().to_vec());
            if to.partial_cmp(&from) != Some(std::cmp::Ordering::Greater) {
                break;
            }
            from = to;
        }
        batches
    }

    async fn embed_texts(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        let mut total = 0.0;
        let mut embeddings = Vec::new();
        if !texts.is_empty() {
            let logger = logger()?;
            let batches = self.batches(&texts);
            logged(logger.debug(
                "OpenAI embed: starting",
                meta([
                    ("texts", MetaValue::from(texts.len() as f64)),
                    ("batches", MetaValue::from(batches.len() as f64)),
                    ("model", self.0.model.as_str().into()),
                ]),
            ))?;

            for batch in batches {
                let provider = self.clone();
                let response =
                    start(async move { provider.embed_batch_with_retry(batch).await }).await?;
                embeddings.extend(in_order(&response)?);
                total += response
                    .get("usage")
                    .and_then(|usage| usage.get("total_tokens"))
                    .filter(|t| !matches!(t, Value::Null))
                    .map_or(0.0, super::number_of);
            }

            logged(logger.debug(
                "OpenAI embed: done",
                meta([("totalTokens", MetaValue::from(total))]),
            ))?;
        }
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: total,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }

    async fn embed_batch_with_retry(&self, texts: Vec<JsString>) -> Result<Value, AppError> {
        let url = format!("{}/embeddings", self.0.base_url);
        let mut body = Object::new();
        body.insert(
            "input",
            Value::Array(texts.into_iter().map(Value::String).collect()),
        );
        body.insert("model", Value::String(self.0.model.as_str().into()));
        if let Some(size) = self
            .0
            .request_dimensions
            .filter(|d| *d != 0.0 && !d.is_nan())
        {
            body.insert("dimensions", Value::Number(size));
        }
        let body =
            json::stringify(&Value::Object(body)).map_err(|error| AppError::new(error.message))?;
        let init = RequestInit {
            method: Some("POST".to_owned()),
            headers: vec![
                ("Content-Type".to_owned(), "application/json".to_owned()),
                (
                    "Authorization".to_owned(),
                    format!("Bearer {}", self.0.api_key),
                ),
            ],
            body: Some(FetchBody::Text(body)),
            ..RequestInit::default()
        };
        let options = FetchWithRetryOptions {
            max_retries: Some(MAX_RETRIES),
            caller_name: Some(self.0.name.clone()),
            ..FetchWithRetryOptions::default()
        };
        let fetch = self.0.fetch.clone();
        let response = start(async move { fetch_with_retry(fetch, url, init, options).await })
            .await
            .map_err(AppError::from)?;
        response_json(&response).await
    }
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for OpenAIEmbeddingProvider {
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
