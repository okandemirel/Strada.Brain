//! `rag/embeddings/embedding-cache.ts`: an LRU cache of up to 10 000 vectors in front of a
//! provider, keyed by SHA-256 of provider name, dimensions and text. It is persisted on shutdown
//! to `embedding-cache.bin`; the older `embedding-cache.json` is still read once, and left in
//! place.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::future::ready;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::MetaValue;
use sb_rt::common::lru_cache::LruCache;
use sb_rt::start;
use sha2::{Digest, Sha256};

use super::embedding_cache_codec::{
    EmbeddingCacheEntry, EmbeddingCachePayload, decode_embedding_cache, encode_embedding_cache,
};
use super::{cannot_read, logged, logger, number_of};
use crate::rag::error::{StoreError, meta};
use crate::rag::fsx;

const DEFAULT_MAX_CACHE_SIZE: f64 = 10_000.0;
const CACHE_FILENAME: &str = "embedding-cache.bin";
/// The file of before the binary form.
const LEGACY_CACHE_FILENAME: &str = "embedding-cache.json";

#[derive(Clone, Debug, Default)]
pub struct CachedEmbeddingProviderOptions {
    pub max_cache_size: Option<f64>,
    pub persist_path: Option<String>,
}

/// A cached value; nothing is the `undefined` of a legacy entry or an answer without a vector.
type Held = Option<Vec<f64>>;

/// A key a legacy file held that is no text. It never matches a hash, and the save refuses it.
const NOT_TEXT: char = '\u{0}';

/// The key of a legacy entry that had none.
const NO_KEY: &str = "\u{0}undefined";

enum Persisted {
    Binary(EmbeddingCachePayload),
    /// Whatever the JSON file held, unchecked.
    Legacy(Value),
}

struct State {
    /// Bounded by [`CachedEmbeddingProvider::set`].
    cache: LruCache<String, Held>,
    /// The keys whose value is `undefined`: a miss that does not count as a use.
    holes: HashSet<String>,
}

pub struct CachedEmbeddingProvider {
    inner: Rc<dyn IEmbeddingProvider>,
    /// Set when real vectors disagree with the declared size.
    measured_dimensions: Cell<Option<f64>>,
    max_cache_size: f64,
    persist_path: Option<String>,
    state: RefCell<State>,
    dirty: Cell<bool>,
}

fn type_error(message: impl Into<String>) -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(message)
    }
}

impl CachedEmbeddingProvider {
    pub fn new(inner: Rc<dyn IEmbeddingProvider>, options: CachedEmbeddingProviderOptions) -> Self {
        let max_cache_size = options.max_cache_size.unwrap_or(DEFAULT_MAX_CACHE_SIZE);
        Self {
            inner,
            measured_dimensions: Cell::new(None),
            max_cache_size,
            persist_path: options.persist_path,
            state: RefCell::new(State {
                cache: LruCache::new(f64::INFINITY),
                holes: HashSet::new(),
            }),
            dirty: Cell::new(false),
        }
    }

    /// Reports the size the vectors were measured at in place of the declared one. The persisted
    /// cache stays keyed by the declared size.
    pub fn adopt_measured_dimensions(&self, dimensions: f64) {
        if dimensions.is_finite() && dimensions.fract() == 0.0 && dimensions > 0.0 {
            self.measured_dimensions.set(Some(dimensions));
        }
    }

    fn persist_path(&self) -> Option<&str> {
        self.persist_path.as_deref().filter(|p| !p.is_empty())
    }

    fn set(&self, key: String, value: Held) {
        let mut state = self.state.borrow_mut();
        if value.is_some() {
            state.holes.remove(&key);
        } else {
            state.holes.insert(key.clone());
        }
        // The least recently used key makes room. A legacy entry without a key is not found by it.
        if state.cache.get(&key).is_none() && state.cache.size() as f64 >= self.max_cache_size {
            let first = state.cache.entries().next().map(|(first, _)| first.clone());
            if let Some(first) = first.filter(|first| first != NO_KEY) {
                state.cache.delete(&first);
            }
        }
        state.cache.set(key, value);
    }

    fn get(&self, key: &String) -> Held {
        let mut state = self.state.borrow_mut();
        if state.holes.contains(key) {
            return None;
        }
        state.cache.get(key).cloned().flatten()
    }

    fn size(&self) -> f64 {
        self.state.borrow().cache.size() as f64
    }

    pub async fn initialize(&self) -> Result<(), AppError> {
        let Some(persist_path) = self.persist_path() else {
            return Ok(());
        };
        let logger = logger()?;
        let Some(persisted) = ready(self.read_persisted(persist_path)).await? else {
            return Ok(());
        };

        let name = self.inner.name();
        let dimensions = self.inner.dimensions();
        let (cached_name, cached_dimensions) = match &persisted {
            Persisted::Binary(payload) => (
                Value::String(payload.provider_name.as_str().into()),
                Value::Number(payload.dimensions),
            ),
            Persisted::Legacy(value) => (
                value
                    .get("providerName")
                    .cloned()
                    .unwrap_or(Value::Undefined),
                value.get("dimensions").cloned().unwrap_or(Value::Undefined),
            ),
        };
        let same_name = cached_name.as_str().is_some_and(|n| *n == *name.as_str());
        let same_size = cached_dimensions.as_number() == Some(dimensions);
        if !same_name || !same_size {
            logged(logger.info(
                "EmbeddingCache: provider/dimensions mismatch, discarding stale cache",
                meta([
                    ("cachedProvider", MetaValue::Data(cached_name)),
                    ("currentProvider", name.as_str().into()),
                    ("cachedDimensions", MetaValue::Data(cached_dimensions)),
                    ("currentDimensions", MetaValue::from(dimensions)),
                ]),
            ))?;
            return Ok(());
        }

        match persisted {
            Persisted::Binary(payload) => {
                for EmbeddingCacheEntry { key, embedding } in payload.entries {
                    if self.size() >= self.max_cache_size {
                        break;
                    }
                    self.set(key, Some(embedding));
                }
            }
            Persisted::Legacy(value) => self.take_legacy(value.get("entries"))?,
        }
        logged(logger.debug(
            "EmbeddingCache: loaded from disk",
            meta([
                ("entries", MetaValue::from(self.size())),
                ("path", persist_path.into()),
            ]),
        ))
    }

    /// `for (const { key, embedding } of persisted.entries)`.
    fn take_legacy(&self, entries: Option<&Value>) -> Result<(), AppError> {
        let characters;
        let items: &[Value] = match entries {
            Some(Value::Array(items)) => items,
            // A string is iterable; its characters have neither member.
            Some(Value::String(text)) => {
                characters = vec![Value::Bool(true); text.to_string_lossy().chars().count()];
                &characters
            }
            _ => return Err(type_error("persisted.entries is not iterable")),
        };
        for item in items {
            if let Value::Null = item {
                return Err(type_error(
                    "Cannot destructure property 'key' of '.for' as it is null.",
                ));
            }
            if self.size() >= self.max_cache_size {
                break;
            }
            let key = match item.get("key") {
                Some(Value::String(key)) => key.to_string_lossy(),
                other => format!("{NOT_TEXT}{}", received(other)),
            };
            let embedding = match item.get("embedding") {
                None => None,
                Some(Value::Array(values)) => Some(values.iter().map(number_of).collect()),
                Some(_) => Some(Vec::new()),
            };
            self.set(key, embedding);
        }
        Ok(())
    }

    /// The binary cache, or the JSON one of before it. Nothing when neither is there or usable.
    fn read_persisted(&self, persist_path: &str) -> Result<Option<Persisted>, AppError> {
        let logger = logger()?;
        let binary_path = fsx::join(&[persist_path, CACHE_FILENAME]);
        match fsx::read(&binary_path) {
            Ok(bytes) => {
                if let Some(decoded) = decode_embedding_cache(&bytes) {
                    return Ok(Some(Persisted::Binary(decoded)));
                }
                logged(logger.debug(
                    "EmbeddingCache: cache file failed to decode, ignoring",
                    meta([("path", binary_path.as_str().into())]),
                ))?;
                return Ok(None);
            }
            Err(error) if error.code() == Some("ENOENT") => {}
            Err(error) => {
                logged(logger.debug(
                    "EmbeddingCache: could not load cache file",
                    meta([
                        ("path", binary_path.as_str().into()),
                        ("error", error.to_string().as_str().into()),
                    ]),
                ))?;
                return Ok(None);
            }
        }

        let legacy_path = fsx::join(&[persist_path, LEGACY_CACHE_FILENAME]);
        let parsed = fsx::read_text(&legacy_path)
            .and_then(|text| json::parse(&text).map_err(StoreError::from));
        match parsed {
            Ok(value) => {
                // The next shutdown writes the binary form.
                self.dirty.set(true);
                Ok(Some(value).filter(truthy).map(Persisted::Legacy))
            }
            Err(error) => {
                if error.code() != Some("ENOENT") {
                    logged(logger.debug(
                        "EmbeddingCache: could not load legacy cache file",
                        meta([
                            ("path", legacy_path.as_str().into()),
                            ("error", error.to_string().as_str().into()),
                        ]),
                    ))?;
                }
                Ok(None)
            }
        }
    }

    pub async fn shutdown(&self) -> Result<(), AppError> {
        let Some(persist_path) = self.persist_path() else {
            return Ok(());
        };
        if !self.dirty.get() {
            return Ok(());
        }
        let logger = logger()?;
        let file = fsx::join(&[persist_path, CACHE_FILENAME]);

        let saved = async {
            ready(fsx::make_dirs(persist_path)).await?;
            let (payload, hole) = self.payload()?;
            let count = payload.entries.len() as f64;
            let encoded = encode_embedding_cache(&payload)
                .map_err(|error| AppError::new(error.to_string()))?;
            if hole {
                return Err(cannot_read("undefined", "length"));
            }
            ready(fsx::write(&file, &encoded)).await?;
            self.dirty.set(false);
            logged(logger.debug(
                "EmbeddingCache: persisted to disk",
                meta([
                    ("entries", MetaValue::from(count)),
                    ("path", file.as_str().into()),
                ]),
            ))
        };
        if let Err(error) = saved.await {
            let error: AppError = error;
            logged(logger.debug(
                "EmbeddingCache: failed to persist cache",
                meta([
                    ("path", file.as_str().into()),
                    ("error", error.message.as_str().into()),
                ]),
            ))?;
        }
        Ok(())
    }

    /// What is held, least recently used first, up to the first `undefined`, and whether there is
    /// one: the original meets it after the entries before it.
    fn payload(&self) -> Result<(EmbeddingCachePayload, bool), AppError> {
        let state = self.state.borrow();
        if let Some(received) = state
            .cache
            .entries()
            .find_map(|(key, _)| key.strip_prefix(NOT_TEXT))
        {
            return Err(type_error(format!(
                "The first argument must be of type string or an instance of Buffer, ArrayBuffer, or Array or an Array-like Object. Received {received}"
            )));
        }
        let entries: Vec<EmbeddingCacheEntry> = state
            .cache
            .entries()
            .map_while(|(key, held)| {
                Some(EmbeddingCacheEntry {
                    key: key.clone(),
                    embedding: held.clone()?,
                })
            })
            .collect();
        let hole = entries.len() < state.cache.size();
        let payload = EmbeddingCachePayload {
            provider_name: self.inner.name(),
            dimensions: self.inner.dimensions(),
            entries,
        };
        Ok((payload, hole))
    }

    /// `inner.name`, `\0`, `inner.dimensions`, `\0`, the text.
    fn cache_key(&self, text: &JsString) -> String {
        let mut hash = Sha256::new();
        hash.update(self.inner.name().as_bytes());
        hash.update([0]);
        hash.update(sb_js::number::number_to_string(self.inner.dimensions()).as_bytes());
        hash.update([0]);
        hash.update(text.to_string_lossy().as_bytes());
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    async fn embed_cached(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        let mut usage = EmbeddingUsage {
            total_tokens: 0.0,
            prompt_tokens: None,
        };
        if texts.is_empty() {
            return Ok(EmbeddingBatch {
                embeddings: Vec::new(),
                usage,
                model: None,
                dimensions: None,
            });
        }
        let logger = logger()?;

        // The hits are held here: a `set` of this call can evict what it has not yet read.
        let keys: Vec<String> = texts.iter().map(|t| self.cache_key(t)).collect();
        let mut uncached = Vec::new();
        let mut assembled: Vec<Option<Vec<f64>>> = Vec::with_capacity(keys.len());
        for (i, key) in keys.iter().enumerate() {
            let cached = self.get(key);
            if cached.is_none() {
                uncached.push(i);
            }
            assembled.push(cached);
        }

        logged(logger.debug(
            "EmbeddingCache: embed called",
            meta([
                ("total", MetaValue::from(texts.len() as f64)),
                (
                    "cached",
                    MetaValue::from((texts.len() - uncached.len()) as f64),
                ),
                ("uncached", MetaValue::from(uncached.len() as f64)),
            ]),
        ))?;

        if !uncached.is_empty() {
            let wanted: Vec<JsString> = uncached
                .iter()
                .filter_map(|&i| texts.get(i).cloned())
                .collect();
            let count = wanted.len();
            let inner = self.inner.clone();
            let result = start(async move { inner.embed_reply(wanted).await }).await?;
            let found = result.embeddings?;
            // A short batch must not poison the cache.
            if found.len() != count {
                return Err(AppError::new(format!(
                    "EmbeddingCache: provider returned {} embeddings for {count} texts",
                    found.len()
                )));
            }
            usage.total_tokens = result.usage.total_tokens;
            for (&original, embedding) in uncached.iter().zip(found) {
                if let Some(key) = keys.get(original) {
                    self.set(key.clone(), embedding.clone());
                }
                if let Some(slot) = assembled.get_mut(original) {
                    *slot = embedding;
                }
            }
            self.dirty.set(true);
        }

        let mut embeddings = Vec::with_capacity(assembled.len());
        for (i, vector) in assembled.into_iter().enumerate() {
            let vector = vector.ok_or_else(|| {
                AppError::new(format!(
                    "EmbeddingCache: no vector assembled for text index {i} of {}",
                    keys.len()
                ))
            })?;
            embeddings.push(vector);
        }
        Ok(EmbeddingBatch {
            embeddings,
            usage,
            model: None,
            dimensions: None,
        })
    }
}

/// How `Buffer.from` names what it was given.
fn received(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(Value::Null) => "null".to_owned(),
        Some(Value::Number(n)) => format!("type number ({})", sb_js::number::number_to_string(*n)),
        Some(Value::Bool(b)) => format!("type boolean ({b})"),
        Some(_) => "an instance of Object".to_owned(),
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null | Value::Bool(false) => false,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for CachedEmbeddingProvider {
    fn name(&self) -> String {
        self.inner.name()
    }

    fn dimensions(&self) -> f64 {
        self.measured_dimensions
            .get()
            .unwrap_or_else(|| self.inner.dimensions())
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.embed_cached(texts).await
    }
}
