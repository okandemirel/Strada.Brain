//! `skills/skill-registry-client.ts`: the remote skill index, cached for an hour and served
//! stale when the network fails.
//!
//! The registry is whatever the JSON says, as the original casts it without looking further.

use std::future::ready;
use std::time::UNIX_EPOCH;

use sb_js::json::{Object, Value, parse, stringify_pretty};
use sb_js::{ErrorKind, JsError, JsString, path, to_lower_case};
use sb_log::{Meta, get_logger_safe};
use sb_rt::{Task, start};

use super::skill_gating::truthy;
use super::{World, make_dirs, read_text, write_text};
use crate::error::SkillError;

const REGISTRY_URL: &str =
    "https://raw.githubusercontent.com/okandemirel/strada-skill-registry/main/registry.json";
const CACHE_TTL_MS: f64 = 60.0 * 60.0 * 1000.0;

/// What `fetch` answered.
#[derive(Clone, Debug)]
pub struct FetchResponse {
    pub status: u16,
    pub status_text: String,
    pub body: Vec<u8>,
}

/// `fetch(url, { signal: AbortSignal.timeout(timeoutMs) })`, failing with the error's message.
pub trait RegistryFetch {
    fn fetch(&self, url: &str, timeout_ms: f64) -> Task<Result<FetchResponse, String>>;
}

#[derive(Clone)]
struct Cached {
    data: Value,
    /// Milliseconds since the last write.
    age: f64,
}

fn cache_path(world: &World) -> String {
    world.strada_home_entry("skill-registry.json")
}

async fn read_cache(world: World) -> Option<Cached> {
    let path = cache_path(&world);
    let (content, stat) = ready((read_text(&path), std::fs::metadata(&path))).await;
    let modified = stat.ok()?.modified().ok()?;
    let data = parse(&content.ok()?).ok()?;
    let mtime_ms = match modified.duration_since(UNIX_EPOCH) {
        Ok(since) => since.as_secs_f64() * 1000.0,
        Err(before) => -before.duration().as_secs_f64() * 1000.0,
    };
    Some(Cached {
        data,
        age: sb_rt::date_now() - mtime_ms,
    })
}

/// A failed write of the cache is ignored.
async fn write_cache(world: World, data: Value) {
    let path = cache_path(&world);
    if ready(make_dirs(&path::dirname(&path))).await.is_err() {
        return;
    }
    let Ok(text) = stringify_pretty(&data, "  ") else {
        return;
    };
    let _ = ready(write_text(&path, &format!("{text}\n"))).await;
}

/// The registry: a cache younger than an hour unless `force_refresh`, else the network, else the
/// stale cache, else an empty one.
pub async fn fetch_registry(
    world: World,
    fetch: std::rc::Rc<dyn RegistryFetch>,
    force_refresh: bool,
) -> Value {
    let logger = get_logger_safe();
    let cached = start(read_cache(world.clone())).await;
    if !force_refresh
        && let Some(cached) = &cached
        && cached.age < CACHE_TTL_MS
    {
        return cached.data.clone();
    }
    match fetch_remote(world, fetch).await {
        Ok(data) => data,
        Err(error) => {
            let mut meta = Meta::new();
            meta.insert("error", error.as_str());
            let _ = logger.warn("Failed to fetch skill registry", Some(meta));
            if let Some(cached) = cached {
                let _ = logger.info("Using stale skill registry cache", None);
                return cached.data;
            }
            let mut empty = Object::new();
            empty.insert("version", 0.0);
            empty.insert("skills", Object::new());
            Value::Object(empty)
        }
    }
}

async fn fetch_remote(
    world: World,
    fetch: std::rc::Rc<dyn RegistryFetch>,
) -> Result<Value, String> {
    let response = fetch.fetch(REGISTRY_URL, 10_000.0).await?;
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "HTTP {}: {}",
            response.status, response.status_text
        ));
    }
    let body = response
        .body
        .strip_prefix(&[0xef, 0xbb, 0xbf])
        .unwrap_or(&response.body);
    let data = ready(parse(&String::from_utf8_lossy(body)))
        .await
        .map_err(|e| e.message)?;
    let versioned = matches!(data.get("version"), Some(Value::Number(_)));
    if !versioned || !data.get("skills").is_some_and(truthy) {
        return Err("Invalid registry format".to_owned());
    }
    start(write_cache(world, data.clone())).await;
    Ok(data)
}

fn type_error(message: String) -> SkillError {
    SkillError::Js(JsError {
        kind: ErrorKind::TypeError,
        message,
    })
}

/// `value.method`, where `value` has to be `wanted`: the errors V8 throws where it is not.
fn called<'a>(
    value: Option<&'a Value>,
    method: &str,
    spelled: &str,
) -> Result<&'a Value, SkillError> {
    match value {
        None | Some(Value::Undefined) => Err(type_error(format!(
            "Cannot read properties of undefined (reading '{method}')"
        ))),
        Some(Value::Null) => Err(type_error(format!(
            "Cannot read properties of null (reading '{method}')"
        ))),
        Some(value) => Ok(value),
    }
    .and_then(|value| match (method, value) {
        ("toLowerCase", Value::String(_)) | ("some", Value::Array(_)) => Ok(value),
        _ => Err(type_error(format!("{spelled}.{method} is not a function"))),
    })
}

fn lower(value: Option<&Value>, spelled: &str) -> Result<String, SkillError> {
    let text = called(value, "toLowerCase", spelled)?;
    Ok(to_lower_case(
        &text
            .as_str()
            .map(JsString::to_string_lossy)
            .unwrap_or_default(),
    ))
}

/// The entries whose name, description or a tag holds `query`, whatever the case.
pub fn search_registry(registry: &Value, query: &str) -> Result<Vec<(String, Value)>, SkillError> {
    let q = to_lower_case(query);
    let skills = match registry {
        Value::Null => {
            return Err(type_error(
                "Cannot read properties of null (reading 'skills')".to_owned(),
            ));
        }
        Value::Undefined => {
            return Err(type_error(
                "Cannot read properties of undefined (reading 'skills')".to_owned(),
            ));
        }
        other => other.get("skills"),
    };
    let entries: Vec<(String, Value)> = match skills {
        None | Some(Value::Null | Value::Undefined) => {
            return Err(type_error(
                "Cannot convert undefined or null to object".to_owned(),
            ));
        }
        Some(Value::Object(o)) => o
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.clone()))
            .collect(),
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect(),
        Some(Value::String(s)) => s
            .units()
            .iter()
            .enumerate()
            .map(|(i, u)| (i.to_string(), Value::String(JsString::from_units(vec![*u]))))
            .collect(),
        Some(_) => Vec::new(),
    };
    let mut results = Vec::new();
    for (name, entry) in entries {
        let name_match = to_lower_case(&name).contains(&q);
        if matches!(entry, Value::Null | Value::Undefined) {
            return Err(type_error(
                "Cannot read properties of null (reading 'description')".to_owned(),
            ));
        }
        let description = lower(entry.get("description"), "entry.description")?.contains(&q);
        let tags = called(entry.get("tags"), "some", "entry.tags")?;
        let mut tag_match = false;
        for tag in tags.as_array().unwrap_or_default() {
            if lower(Some(tag), "tag")?.contains(&q) {
                tag_match = true;
                break;
            }
        }
        if name_match || description || tag_match {
            results.push((name, entry));
        }
    }
    Ok(results)
}
