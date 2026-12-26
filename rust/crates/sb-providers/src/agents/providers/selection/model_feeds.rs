//! `agents/providers/selection/model-feeds.ts`: the two public model feeds (LiteLLM,
//! models.dev), fetched under a size limit, validated row by row, and merged. A feed is data:
//! nothing here ever uses a feed's endpoint or package field to reach a provider.

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_js::json::{self, Object, Value};
use sb_js::number::{round, to_number};
use sb_js::zod::{self, Schema};
use sb_js::{Regex, to_lower_case, trim};
use sb_log::{Meta, get_logger};
use sb_net::net::{RequestInit, Response};
use sb_rt::{AbortSignal, date_now, start, yield_now};

use super::model_facts::{ModelFactRow, ModelFacts, evidenced_price};
use crate::agents::providers::http::{self, Http};
use crate::agents::providers::model_intelligence::ModelInfo;
use crate::agents::providers::provider_identity::provider_record_key;

// ─── Provider name inference ─────────────────────────────────────────────────

/// Best-effort mapping from a model id to a canonical provider name.
fn infer_provider(model_id: &str, original_key: Option<&str>) -> &'static str {
    let id = to_lower_case(model_id);
    let has = |needles: &[&str]| needles.iter().any(|needle| id.contains(needle));
    if has(&["claude"]) {
        "claude"
    } else if has(&["gpt", "o1", "o3", "o4"]) {
        "openai"
    } else if has(&["gemini"]) {
        "gemini"
    } else if has(&["deepseek"]) {
        "deepseek"
    } else if has(&["qwen"]) {
        "qwen"
    } else if has(&["kimi", "moonshot"]) {
        "kimi"
    } else if has(&["mistral", "codestral", "pixtral"]) {
        "mistral"
    } else if original_key.is_some_and(|key| to_lower_case(key).starts_with("ollama/")) {
        "ollama"
    } else if has(&["llama"]) {
        "meta"
    } else if has(&["minimax"]) {
        "minimax"
    } else if has(&["groq"]) {
        "groq"
    } else {
        "unknown"
    }
}

// ─── Fetch limits ────────────────────────────────────────────────────────────

pub const FETCH_TIMEOUT_MS: f64 = 10_000.0;
/// Maximum response body size (10 MB).
const MAX_RESPONSE_BYTES: usize = 10 * 1024 * 1024;

/// `AbortSignal.timeout(FETCH_TIMEOUT_MS)`.
pub(crate) fn fetch_signal() -> Result<AbortSignal, AppError> {
    AbortSignal::timeout(FETCH_TIMEOUT_MS).map_err(|e| AppError::new(e.message))
}

/// The whole body, or `None` when the response has none. Both size limits are applied.
async fn body_text(
    response: &Response,
    signal: Option<&AbortSignal>,
    label: &str,
) -> Result<Option<String>, AppError> {
    // Check the `content-length` header first (fast reject).
    if let Some(stated) = response.headers.get("content-length")
        && !stated.is_empty()
        && to_number(&stated) > MAX_RESPONSE_BYTES as f64
    {
        return Err(AppError::new(format!(
            "{label} response too large: {stated} bytes (limit: {MAX_RESPONSE_BYTES})"
        )));
    }
    let Some(body) = &response.body else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    let read = loop {
        match http::read(body, signal).await {
            Ok(Some(chunk)) => {
                if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                    drop(body.cancel());
                    break Err(AppError::new(format!(
                        "{label} response too large: >{MAX_RESPONSE_BYTES} bytes"
                    )));
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break Ok(()),
            Err(error) => break Err(http::net_error(error)),
        }
    };
    http::release(body);
    read?;
    // `TextDecoder`: a byte order mark is cut, what is not UTF-8 reads as U+FFFD.
    let text = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    Ok(Some(String::from_utf8_lossy(text).into_owned()))
}

fn parse_json(text: &str) -> Result<Value, AppError> {
    json::parse(text).map_err(|e| {
        let mut error = AppError::new(e.message);
        error.name = "SyntaxError".to_owned();
        error
    })
}

/// Parses a response as JSON with a size limit.
async fn safe_json_parse(
    response: &Response,
    signal: Option<&AbortSignal>,
    label: &str,
) -> Result<Value, AppError> {
    match body_text(response, signal, label).await? {
        Some(text) => parse_json(&text),
        // `return response.json()`: the promise is adopted.
        None => {
            let body = response.text();
            let json = start(async move { parse_json(&body.await.map_err(http::net_error)?) });
            yield_now().await;
            json.await
        }
    }
}

pub async fn safe_text_parse(
    response: &Response,
    signal: Option<&AbortSignal>,
    label: &str,
) -> Result<String, AppError> {
    match body_text(response, signal, label).await? {
        Some(text) => Ok(text),
        // `return response.text()`: the promise is adopted.
        None => {
            let body = response.text();
            yield_now().await;
            body.await.map_err(http::net_error)
        }
    }
}

// ─── Feed provider names ─────────────────────────────────────────────────────

/// Feed spellings of providers Strada knows under another name.
const FEED_PROVIDER_ALIASES: [(&str, &str); 12] = [
    ("anthropic", "claude"),
    ("together_ai", "together"),
    ("togetherai", "together"),
    ("fireworks_ai", "fireworks"),
    ("fireworks-ai", "fireworks"),
    ("moonshot", "kimi"),
    ("moonshotai", "kimi"),
    ("moonshotai-cn", "kimi"),
    ("dashscope", "qwen"),
    ("alibaba", "qwen"),
    ("google", "gemini"),
    ("ollama_chat", "ollama"),
];

/// A feed's provider name as the key Strada stores and looks provider rows up by.
///
/// The original's alias table is a plain object, so the two lower-case names it inherits make
/// it throw.
pub fn feed_provider_key(raw: &str) -> Result<String, AppError> {
    let lower = to_lower_case(trim(raw));
    if lower == "constructor" || lower == "__proto__" {
        let mut error = AppError::new("name.trim is not a function");
        error.name = "TypeError".to_owned();
        return Err(error);
    }
    let alias = FEED_PROVIDER_ALIASES
        .iter()
        .find(|(from, _)| *from == lower);
    Ok(provider_record_key(alias.map_or(lower.as_str(), |a| a.1)))
}

/// Whether `candidate` should take an id slot `existing` already holds: the row from the
/// model's own maker wins, otherwise the first row seen keeps the slot.
fn prefer_feed_row(existing: Option<&str>, candidate: &str, id: &str) -> bool {
    let Some(existing) = existing else {
        return true;
    };
    let maker = infer_provider(id, None);
    existing != maker && candidate == maker
}

/// The price fields a row states or implies; an unknown one is left out.
fn price_fields(
    input: Option<f64>,
    output: Option<f64>,
    provider: &str,
    id: &str,
) -> (Option<f64>, Option<f64>) {
    (
        evidenced_price(input, provider, id),
        evidenced_price(output, provider, id),
    )
}

/// LiteLLM prices are per token. Six decimals.
fn per_million(per_token: Option<f64>) -> Option<f64> {
    per_token.map(|price| round(price * 1_000_000.0 * 1_000_000.0) / 1_000_000.0)
}

/// Finite and not negative: a feed's limit or price, or nothing.
fn feed_number() -> Schema {
    zod::number().nonnegative().nullish()
}

// ─── LiteLLM ─────────────────────────────────────────────────────────────────

const LITELLM_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";

/// One LiteLLM row, validated per row.
fn litellm_entry_schema() -> Schema {
    zod::object([
        ("max_tokens", feed_number()),
        ("max_input_tokens", feed_number()),
        ("max_output_tokens", feed_number()),
        ("input_cost_per_token", feed_number()),
        ("output_cost_per_token", feed_number()),
        ("supports_vision", zod::boolean().nullish()),
        ("supports_function_calling", zod::boolean().nullish()),
        ("supports_tool_choice", zod::boolean().nullish()),
        ("mode", zod::string().nullish()),
        ("litellm_provider", zod::string().min(1).nullish()),
    ])
}

/// One fetched feed: a row per model id for the registry, and a fact row per (provider, model).
#[derive(Clone, Debug)]
pub struct Feed<Row> {
    pub models: LinkedHashMap<String, Row>,
    pub facts: Vec<ModelFactRow>,
}

impl<Row> Default for Feed<Row> {
    fn default() -> Self {
        Self {
            models: LinkedHashMap::new(),
            facts: Vec::new(),
        }
    }
}

fn number(row: &Value, name: &str) -> Option<f64> {
    row.get(name).and_then(Value::as_number)
}

fn flag(row: &Value, name: &str) -> Option<bool> {
    row.get(name).and_then(Value::as_bool)
}

fn text(row: &Value, name: &str) -> Option<String> {
    row.get(name)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

/// `x || undefined` of a number.
fn non_zero(value: Option<f64>) -> Option<f64> {
    value.filter(|v| *v != 0.0)
}

fn parse_litellm_feed(data: &Value, now: f64) -> Result<Feed<ModelInfo>, AppError> {
    let mut feed = Feed::<ModelInfo>::default();
    let Some(rows) = data.as_object() else {
        return Ok(feed);
    };
    let schema = litellm_entry_schema();
    let mut thinking = Regex::new(
        r"claude-(opus|sonnet)|deepseek|kimi-k2|o[34]-|qwen.*thinking",
        "i",
    )
    .map_err(|e| AppError::new(e.message))?;

    for (key, raw) in rows.iter() {
        let Ok(entry) = schema.safe_parse(raw.clone()) else {
            continue;
        };
        let max_tokens = number(&entry, "max_tokens");
        let max_input = number(&entry, "max_input_tokens");
        let max_output = number(&entry, "max_output_tokens");
        if [max_tokens, max_input, max_output]
            .iter()
            .all(|v| non_zero(*v).is_none())
        {
            continue;
        }
        let mode = text(&entry, "mode").unwrap_or_default();
        if !mode.is_empty() && mode != "chat" && mode != "responses" {
            continue;
        }
        let max_output_tokens = max_output.or(max_tokens).unwrap_or(0.0);
        // Entries without context metadata are still selectable: a conservative fallback.
        let context_window = max_input
            .or(max_tokens)
            .unwrap_or(if max_output_tokens > 0.0 {
                max_output_tokens
            } else {
                8000.0
            });

        // Strip the route prefix.
        let key = key.to_string_lossy();
        let id = key.split_once('/').map_or(key.as_str(), |(_, rest)| rest);
        if id.is_empty() {
            continue;
        }
        let litellm_provider = text(&entry, "litellm_provider");
        let provider = match &litellm_provider {
            Some(name) => feed_provider_key(name)?,
            None => infer_provider(id, Some(&key)).to_owned(),
        };
        let prices = || {
            price_fields(
                per_million(number(&entry, "input_cost_per_token")),
                per_million(number(&entry, "output_cost_per_token")),
                &provider,
                id,
            )
        };
        let vision = flag(&entry, "supports_vision");
        let tools = flag(&entry, "supports_function_calling")
            .or_else(|| flag(&entry, "supports_tool_choice"));

        if litellm_provider.is_some() {
            let (input, output) = prices();
            feed.facts.push(ModelFactRow {
                feed_provider: provider.clone(),
                model: id.to_owned(),
                facts: ModelFacts {
                    context_window: non_zero(max_input),
                    max_output_tokens: non_zero(max_output),
                    input_price_per_million: input,
                    output_price_per_million: output,
                    supports_vision: vision,
                    supports_tool_calling: tools,
                    ..ModelFacts::default()
                },
            });
        }

        let existing = feed.models.get(id).map(|row| row.provider.as_str());
        if !prefer_feed_row(existing, &provider, id) {
            continue;
        }
        let (input, output) = prices();
        let row = ModelInfo {
            id: id.to_owned(),
            context_window,
            max_output_tokens,
            input_price_per_million: input,
            output_price_per_million: output,
            supports_vision: vision.unwrap_or(false),
            supports_thinking: thinking.test(id).map_err(|e| AppError::new(e.message))?,
            supports_tool_calling: tools.unwrap_or(false),
            supports_streaming: true,
            last_updated: now,
            provider,
        };
        feed.models.replace(id.to_owned(), row);
    }
    Ok(feed)
}

fn warn(message: &str, key: &str, value: Value) -> Result<(), AppError> {
    let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
    let mut meta = Meta::new();
    meta.insert(key, value);
    let _ = logger.warn(message, Some(meta));
    Ok(())
}

fn info_count(message: &str, count: usize) -> Result<(), AppError> {
    let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
    let mut meta = Meta::new();
    meta.insert("modelCount", count as f64);
    let _ = logger.info(message, Some(meta));
    Ok(())
}

/// The fetch of one feed: a failure is logged and leaves the feed empty.
async fn fetch_feed<Row>(
    http: &Http,
    url: &str,
    label: &str,
    parse: fn(&Value, f64) -> Result<Feed<Row>, AppError>,
) -> Result<Feed<Row>, AppError> {
    get_logger().map_err(|e| AppError::new(e.to_string()))?;
    let attempt = async {
        let signal = fetch_signal()?;
        let init = RequestInit {
            signal: Some(signal.clone()),
            ..RequestInit::default()
        };
        let response = http::fetch(http, url, init).await?;
        if !response.ok() {
            warn(
                &format!("{label} fetch failed"),
                "status",
                Value::Number(response.status),
            )?;
            return Ok(None);
        }
        let data = start_json(response, signal, label).await?;
        let feed = parse(&data, date_now())?;
        info_count(&format!("{label} fetch complete"), feed.models.len())?;
        Ok::<_, AppError>(Some(feed))
    };
    match attempt.await {
        Ok(feed) => Ok(feed.unwrap_or_default()),
        Err(error) => {
            warn(
                &format!("{label} fetch error"),
                "error",
                Value::from(error.message.as_str()),
            )?;
            Ok(Feed::default())
        }
    }
}

/// `await safeJsonParse(...)`: the call of an `async` function.
async fn start_json(
    response: Response,
    signal: AbortSignal,
    label: &str,
) -> Result<Value, AppError> {
    let label = label.to_owned();
    start(async move { safe_json_parse(&response, Some(&signal), &label).await }).await
}

pub async fn fetch_litellm(http: &Http) -> Result<Feed<ModelInfo>, AppError> {
    fetch_feed(http, LITELLM_URL, "LiteLLM", parse_litellm_feed).await
}

// ─── models.dev ──────────────────────────────────────────────────────────────

const MODELS_DEV_URL: &str = "https://models.dev/api.json";

/// models.dev is keyed by provider, and each provider holds its models.
fn models_dev_provider_schema() -> Schema {
    zod::object([("models", zod::record(zod::string(), zod::unknown()))])
}

fn models_dev_model_schema() -> Schema {
    zod::object([
        ("id", zod::string().min(1).nullish()),
        ("reasoning", zod::boolean().nullish()),
        ("tool_call", zod::boolean().nullish()),
        ("attachment", zod::boolean().nullish()),
        (
            "modalities",
            zod::object([("input", zod::array(zod::string()).nullish())]).nullish(),
        ),
        // Already per million tokens, unlike LiteLLM's per-token prices.
        (
            "cost",
            zod::object([("input", feed_number()), ("output", feed_number())]).nullish(),
        ),
        (
            "limit",
            zod::object([("context", feed_number()), ("output", feed_number())]).nullish(),
        ),
        (
            "reasoning_options",
            zod::array(zod::object([
                ("type", zod::string()),
                ("values", zod::array(zod::unknown()).nullish()),
            ]))
            .nullish(),
        ),
        ("release_date", zod::string().nullish()),
        ("status", zod::string().nullish()),
    ])
}

/// `Partial<ModelInfo>`, as models.dev gives it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartialModelInfo {
    pub id: Option<String>,
    pub provider: Option<String>,
    pub context_window: Option<f64>,
    pub max_output_tokens: Option<f64>,
    pub input_price_per_million: Option<f64>,
    pub output_price_per_million: Option<f64>,
    pub supports_vision: Option<bool>,
    pub supports_thinking: Option<bool>,
    pub supports_tool_calling: Option<bool>,
    pub last_updated: Option<f64>,
}

/// The values of the "effort" option; a listing without one does not say.
fn reasoning_efforts(model: &Value) -> Option<Value> {
    let options = model.get("reasoning_options")?.as_array()?;
    let effort = options
        .iter()
        .find(|option| text(option, "type").as_deref() == Some("effort"))?;
    let values = effort.get("values")?.as_array()?;
    let strings = values.iter().filter(|v| v.as_str().is_some());
    Some(Value::Array(strings.cloned().collect()))
}

/// `model.modalities?.input`, and whether it names images.
fn sees_images(model: &Value) -> Option<bool> {
    let inputs = model.get("modalities")?.get("input")?.as_array()?;
    Some(inputs.iter().any(|v| *v == Value::from("image")))
}

fn models_dev_facts(model: &Value, feed_provider: &str, id: &str) -> ModelFactRow {
    let limit = |name| non_zero(model.get("limit").and_then(|l| number(l, name)));
    let cost = |name| model.get("cost").and_then(|c| number(c, name));
    let (input, output) = price_fields(cost("input"), cost("output"), feed_provider, id);
    ModelFactRow {
        feed_provider: feed_provider.to_owned(),
        model: id.to_owned(),
        facts: ModelFacts {
            context_window: limit("context"),
            max_output_tokens: limit("output"),
            input_price_per_million: input,
            output_price_per_million: output,
            supports_vision: sees_images(model),
            supports_tool_calling: flag(model, "tool_call"),
            supports_thinking: flag(model, "reasoning"),
            reasoning_efforts: reasoning_efforts(model),
            release_date: text(model, "release_date"),
            status: text(model, "status"),
        },
    }
}

fn parse_models_dev_feed(data: &Value, now: f64) -> Result<Feed<PartialModelInfo>, AppError> {
    let mut feed = Feed::<PartialModelInfo>::default();
    let Some(entries) = data.as_object() else {
        return Ok(feed);
    };
    // A vendor's "-cn" twin shares its key here: read it last, so it only fills gaps.
    let mut providers: Vec<(String, &Value)> = entries
        .iter()
        .map(|(id, value)| (id.to_string_lossy(), value))
        .collect();
    providers.sort_by_key(|(id, _)| id.ends_with("-cn"));
    let provider_schema = models_dev_provider_schema();
    let model_schema = models_dev_model_schema();

    for (provider_id, raw_provider) in providers {
        let Ok(entry) = provider_schema.safe_parse(raw_provider.clone()) else {
            continue;
        };
        let provider = feed_provider_key(&provider_id)?;
        let empty = Object::new();
        let models = entry
            .get("models")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        for (model_key, raw_model) in models.iter() {
            let Ok(model) = model_schema.safe_parse(raw_model.clone()) else {
                continue;
            };
            let id = text(&model, "id").unwrap_or_else(|| model_key.to_string_lossy());
            if id.is_empty() {
                continue;
            }
            feed.facts.push(models_dev_facts(&model, &provider, &id));
            // Every row of this map has a provider.
            let existing = feed.models.get(&id).and_then(|row| row.provider.as_deref());
            if !prefer_feed_row(existing, &provider, &id) {
                continue;
            }
            let limit = |name| non_zero(model.get("limit").and_then(|l| number(l, name)));
            let cost = |name| model.get("cost").and_then(|c| number(c, name));
            let (input, output) = price_fields(cost("input"), cost("output"), &provider, &id);
            let row = PartialModelInfo {
                id: Some(id.clone()),
                provider: Some(provider.clone()),
                last_updated: Some(now),
                context_window: limit("context"),
                max_output_tokens: limit("output"),
                input_price_per_million: input,
                output_price_per_million: output,
                supports_vision: sees_images(&model),
                supports_tool_calling: flag(&model, "tool_call"),
                supports_thinking: flag(&model, "reasoning"),
            };
            feed.models.replace(id, row);
        }
    }
    Ok(feed)
}

pub async fn fetch_models_dev(http: &Http) -> Result<Feed<PartialModelInfo>, AppError> {
    fetch_feed(http, MODELS_DEV_URL, "models.dev", parse_models_dev_feed).await
}

// ─── Merge ───────────────────────────────────────────────────────────────────

/// Merges models.dev's partial data into the full map: it enriches the boolean capabilities,
/// its price wins for a row of the same provider, and the limits stay LiteLLM's.
pub fn merge_enrichment(
    primary: &mut LinkedHashMap<String, ModelInfo>,
    enrichment: &LinkedHashMap<String, PartialModelInfo>,
) {
    for (id, partial) in enrichment {
        if let Some(existing) = primary.get_mut(id) {
            if partial.provider.as_deref() == Some(existing.provider.as_str()) {
                existing.input_price_per_million = partial
                    .input_price_per_million
                    .or(existing.input_price_per_million);
                existing.output_price_per_million = partial
                    .output_price_per_million
                    .or(existing.output_price_per_million);
            }
            existing.supports_vision |= partial.supports_vision.unwrap_or(false);
            existing.supports_tool_calling |= partial.supports_tool_calling.unwrap_or(false);
        } else if let Some(context_window) = non_zero(partial.context_window) {
            // A new model from enrichment only with a real context window.
            let model = ModelInfo {
                id: partial.id.clone().unwrap_or_else(|| id.clone()),
                provider: partial
                    .provider
                    .clone()
                    .unwrap_or_else(|| infer_provider(id, None).to_owned()),
                context_window,
                max_output_tokens: partial.max_output_tokens.unwrap_or(0.0),
                input_price_per_million: partial.input_price_per_million,
                output_price_per_million: partial.output_price_per_million,
                supports_vision: partial.supports_vision.unwrap_or(false),
                supports_thinking: partial.supports_thinking.unwrap_or(false),
                supports_tool_calling: partial.supports_tool_calling.unwrap_or(false),
                supports_streaming: true,
                last_updated: partial.last_updated.unwrap_or_else(date_now),
            };
            primary.insert(id.clone(), model);
        }
    }
}
