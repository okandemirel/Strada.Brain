//! The official-source snapshots: read from the registry's pages, kept as the objects they are
//! persisted as.

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_source_registry::{
    ProviderOfficialSignal, ProviderOfficialSnapshot, ProviderSignalKind,
};
use sb_js::json::{Object, Value};
use sb_log::{Meta, get_logger};
use sb_rt::{date_now, start};

use super::fetch::{label_of, official_source_content};
use crate::agents::providers::http::Http;
use crate::agents::providers::js_value::{to_number, to_text};
use crate::agents::providers::provider_source_registry::{
    DEFAULT_PROVIDER_SOURCE_REGISTRY_PATH, load_provider_source_registry, signals_of,
};

/// By provider: `{provider, lastUpdated, sourceUrls, signals, featureTags}`. A row read from
/// the database is not checked, so these are values.
pub(super) type Snapshots = LinkedHashMap<String, Value>;

pub(super) fn snapshot_value(
    provider: Value,
    last_updated: Value,
    source_urls: Value,
    signals: Value,
    feature_tags: Value,
) -> Value {
    let mut object = Object::new();
    object.insert("provider", provider);
    object.insert("lastUpdated", last_updated);
    object.insert("sourceUrls", source_urls);
    object.insert("signals", signals);
    object.insert("featureTags", feature_tags);
    Value::Object(object)
}

fn text(value: Option<&Value>) -> String {
    value.map_or_else(String::new, |v| to_text(v).to_string_lossy())
}

fn texts(value: Option<&Value>) -> Vec<String> {
    let items = value.and_then(Value::as_array).unwrap_or_default();
    items.iter().map(|v| text(Some(v))).collect()
}

fn signal(value: &Value) -> Option<ProviderOfficialSignal> {
    let kind = match text(value.get("kind")).as_str() {
        "command" => ProviderSignalKind::Command,
        "feature" => ProviderSignalKind::Feature,
        "model" => ProviderSignalKind::Model,
        _ => return None,
    };
    Some(ProviderOfficialSignal {
        kind,
        title: text(value.get("title")),
        value: text(value.get("value")),
        url: text(value.get("url")),
        source_label: text(value.get("sourceLabel")),
        tags: texts(value.get("tags")),
    })
}

/// The typed reading of a snapshot: what is not of the declared shape is left out.
pub(super) fn typed(snapshot: &Value) -> ProviderOfficialSnapshot {
    let signals = snapshot.get("signals").and_then(Value::as_array);
    ProviderOfficialSnapshot {
        provider: text(snapshot.get("provider")),
        last_updated: last_updated(snapshot),
        source_urls: texts(snapshot.get("sourceUrls")),
        signals: signals
            .unwrap_or_default()
            .iter()
            .filter_map(signal)
            .collect(),
        feature_tags: texts(snapshot.get("featureTags")),
    }
}

pub(super) fn last_updated(snapshot: &Value) -> f64 {
    snapshot.get("lastUpdated").map_or(f64::NAN, to_number)
}

/// What one refresh read.
pub(super) struct Refreshed {
    pub(super) errors: Vec<String>,
    /// `None`: nothing was fetched and nothing kept, so the held snapshots stand.
    pub(super) next: Option<Snapshots>,
}

/// Reads every source of the registry, one after the other. `cached` is asked for the held
/// snapshot of a provider whose sources all failed.
pub(super) async fn read_official_sources(
    http: Http,
    registry_path: Option<String>,
    cached: impl Fn(&str) -> Option<Value>,
) -> Result<Refreshed, AppError> {
    get_logger().map_err(|e| AppError::new(e.to_string()))?;
    let registry = load_provider_source_registry(Some(
        registry_path
            .as_deref()
            .unwrap_or(DEFAULT_PROVIDER_SOURCE_REGISTRY_PATH),
    ))?;
    let mut errors = Vec::new();
    if registry.providers.is_empty() {
        return Ok(Refreshed { errors, next: None });
    }

    let mut next = Snapshots::new();
    let mut had_successful_fetch = false;
    for (provider, sources) in registry.providers {
        let mut signals: Vec<Value> = Vec::new();
        let mut tags: Vec<String> = Vec::new();
        let mut source_urls: Vec<Value> = Vec::new();
        let mut fetched = 0;
        for source in sources {
            let content = start(official_source_content(http.clone(), source.clone())).await;
            let found = content.and_then(|content| {
                fetched += 1;
                had_successful_fetch = true;
                signals_of(&provider, source.kind.as_deref(), &content)
            });
            match found {
                Ok(found) => {
                    for found in found {
                        // `slice(0, 20)` of the signals; the tags are of all of them.
                        for tag in &found.tags {
                            if !tags.contains(tag) {
                                tags.push(tag.clone());
                            }
                        }
                        let mut object = Object::new();
                        object.insert("kind", found.kind.as_str());
                        object.insert("title", found.title);
                        object.insert("value", found.value);
                        object.insert("url", source.url.clone());
                        object.insert("sourceLabel", label_of(&source));
                        object.insert(
                            "tags",
                            found.tags.into_iter().map(Value::from).collect::<Vec<_>>(),
                        );
                        signals.push(Value::Object(object));
                    }
                    source_urls.push(Value::String(source.url.clone()));
                }
                Err(error) => errors.push(format!(
                    "{provider}:{} — {}",
                    source.url.to_string_lossy(),
                    error.message
                )),
            }
        }

        if signals.is_empty() {
            if fetched == 0
                && let Some(held) = cached(&provider)
            {
                next.replace(provider, held);
            }
            continue;
        }
        signals.truncate(20);
        let snapshot = snapshot_value(
            Value::from(provider.as_str()),
            Value::Number(date_now()),
            Value::Array(source_urls),
            Value::Array(signals),
            Value::Array(tags.into_iter().map(Value::from).collect()),
        );
        next.replace(provider, snapshot);
    }

    let next = (had_successful_fetch || !next.is_empty()).then_some(next);
    Ok(Refreshed { errors, next })
}

pub(super) fn log_refreshed(count: usize) {
    if let Ok(logger) = get_logger() {
        let mut meta = Meta::new();
        meta.insert("providers", count as f64);
        let _ = logger.info("Provider official sources refreshed", Some(meta));
    }
}
