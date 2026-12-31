//! Runs the cases of `rust/fixtures/sb-providers/W3-PRV5/record.ts` on the port. Times are
//! written as offsets from the case's start and folders as `<W>`, as the recorder writes them.
//! A case runs on its own thread, on a clock that only moves when told to.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::string_slice,
    clippy::disallowed_methods
)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{ProviderCapabilities, ServedModel};
use sb_contracts::agents::providers::provider_source_registry::{
    ProviderOfficialSignal, ProviderOfficialSnapshot,
};
use sb_js::json::{Object, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::dynamic_behavioral_profiles::{
    ProfileAccumulatorRow, ProfilePersist,
};
use sb_providers::agents::providers::dynamic_profile_persistence::SqliteDynamicProfilePersistence;
use sb_providers::agents::providers::model_intelligence::*;
use sb_providers::agents::providers::provider_behavioral_profiles::get_baseline_profile;
use sb_providers::agents::providers::provider_knowledge::*;
use sb_providers::agents::providers::provider_model_catalog::*;
use sb_providers::agents::providers::provider_model_catalog_store::*;
use sb_providers::agents::providers::provider_source_registry::*;
use sb_providers::agents::providers::selection::model_facts::{ModelFactRow, ModelFacts};
use sb_providers::agents::providers::selection::model_feeds::*;
use sb_providers::agents::providers::selection::model_shape::stated_facts;
use sb_replay::{Case, Outcome, TempDir, replay};
use sb_rt::{Task, date_now, run, set_immediate, sleep, start, use_virtual_time};
use sb_values::common::cost_model::{ModelRates, resolve_cost_rates};

/// The recorder's `START`.
const RECORDED_START: f64 = 1_800_000_000_000.0;
const LITELLM: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";

// ── What a case shares ─────────────────────────────────────────────────────

#[derive(Clone)]
struct World {
    /// The case's start on this run's clock.
    start: f64,
    /// The case's work folder.
    folder: PathBuf,
    /// A stamp the static catalog took, which the recording has at its start.
    stamp: Option<f64>,
    /// Times read from a database the original wrote are the recording's own.
    recorded_times: bool,
}

impl World {
    fn number(&self, x: f64) -> Value {
        if Some(x) == self.stamp {
            return s("T+0");
        }
        if !self.recorded_times && (x - self.start).abs() < 1e9 {
            return s(format!(
                "T+{}",
                sb_js::number::number_to_string(x - self.start)
            ));
        }
        if (x - RECORDED_START).abs() < 1e10 {
            return s(format!(
                "T+{}",
                sb_js::number::number_to_string(x - RECORDED_START)
            ));
        }
        if x.is_finite() {
            Value::Number(x)
        } else {
            s(sb_js::number::number_to_string(x))
        }
    }

    fn text(&self, text: &str) -> String {
        let folder = self.folder.to_string_lossy();
        let mut masked = text.replace(folder.as_ref(), "<W>");
        // Windows: a path through the folder is written with either separator.
        if cfg!(windows) {
            let native = text.replace('/', "\\");
            let folder = folder.replace('/', "\\");
            if native.contains(&folder) {
                masked = native.replace(&folder, "<W>").replace('\\', "/");
            }
        }
        if masked.len() == 13
            && masked.starts_with('1')
            && masked.bytes().all(|b| b.is_ascii_digit())
            && let Some(t) = self.number(masked.parse().unwrap()).as_str()
        {
            return t.to_string_lossy();
        }
        masked
    }

    /// `plain` of the recorder.
    fn plain(&self, v: &Value) -> Value {
        match v {
            Value::Number(n) => self.number(*n),
            Value::String(text) => match text.to_string_lossy() {
                lossy if *text == *lossy.as_str() => s(self.text(&lossy)),
                _ => v.clone(),
            },
            Value::Array(items) => Value::Array(items.iter().map(|x| self.plain(x)).collect()),
            Value::Object(object) => {
                let mut out = Object::new();
                for (key, x) in object.iter() {
                    if !matches!(x, Value::Undefined) {
                        out.insert(key.clone(), self.plain(x));
                    }
                }
                Value::Object(out)
            }
            Value::Undefined => Value::Null,
            other => other.clone(),
        }
    }
}

// ── Values ─────────────────────────────────────────────────────────────────

fn s(text: impl AsRef<str>) -> Value {
    Value::from(text.as_ref())
}

fn n(x: f64) -> Value {
    Value::Number(x)
}

fn obj(fields: Vec<(&str, Value)>) -> Value {
    let mut out = Object::new();
    for (key, value) in fields {
        if !matches!(value, Value::Undefined) {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

fn arr<T>(items: impl IntoIterator<Item = T>, make: impl Fn(T) -> Value) -> Value {
    Value::Array(items.into_iter().map(make).collect())
}

fn strings<'a>(items: impl IntoIterator<Item = &'a String>) -> Value {
    arr(items, s)
}

/// An absent property.
fn maybe<T>(v: Option<T>, make: impl FnOnce(T) -> Value) -> Value {
    v.map_or(Value::Undefined, make)
}

fn or_null<T>(v: Option<T>, make: impl FnOnce(T) -> Value) -> Value {
    v.map_or(Value::Null, make)
}

fn text(v: &Value, key: &str) -> String {
    opt_text(v, key).unwrap_or_default()
}

fn opt_text(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(sb_js::JsString::to_string_lossy)
}

fn number(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_number)
}

fn flag(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(Value::as_bool)
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).unwrap_or_default()
}

fn string_of(v: &Value) -> String {
    v.as_str()
        .map(sb_js::JsString::to_string_lossy)
        .unwrap_or_default()
}

fn thrown(e: impl std::fmt::Display) -> Outcome {
    Outcome::error("Error", e.to_string())
}

/// Sorts the keys of every object, but where their order is the original's behaviour: a log's
/// meta, the registry's providers and the catalog's snapshot.
fn canonical(v: &Value, op: &str) -> Value {
    match v {
        Value::Array(items) => Value::Array(items.iter().map(|x| canonical(x, op)).collect()),
        Value::Object(object) => {
            let mut keys: Vec<_> = object.iter().collect();
            keys.sort_by_key(|(k, _)| k.to_string_lossy());
            let mut out = Object::new();
            for (key, x) in keys {
                let name = key.to_string_lossy();
                let ordered = name == "meta"
                    || (op == "registry" || op == "registry-path") && name == "providers"
                    || op == "catalog" && name == "snapshot";
                out.insert(
                    key.clone(),
                    if ordered { x.clone() } else { canonical(x, op) },
                );
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

// ── The log ────────────────────────────────────────────────────────────────

fn logger() -> &'static sb_log::Logger {
    static DIR: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| TempDir::new().unwrap());
    sb_log::create_logger("debug", &dir.join("test.log")).unwrap()
}

static MARKS: Mutex<u64> = Mutex::new(0);

fn mark() -> String {
    let mut marks = MARKS.lock().unwrap();
    *marks += 1;
    let name = format!("-- mark {}", *marks);
    logger().info(name.as_str(), None).unwrap();
    name
}

fn logs_since(mark: &str) -> Vec<(String, String, Value)> {
    let entries = logger().ring_buffer();
    let from = entries
        .iter()
        .rposition(|e| e.message.to_string_lossy() == mark)
        .map_or(0, |i| i + 1);
    entries[from..]
        .iter()
        .map(|e| {
            (
                e.level.name().to_owned(),
                e.message.to_string_lossy(),
                e.meta.clone().map_or(Value::Null, Value::Object),
            )
        })
        .collect()
}

fn logs_value(w: &World, mark: &str) -> Value {
    arr(logs_since(mark), |(level, message, meta)| {
        obj(vec![
            ("level", s(level)),
            ("message", s(w.text(&message))),
            ("meta", w.plain(&meta)),
        ])
    })
}

// ── Faked `fetch` ──────────────────────────────────────────────────────────

struct Chunks(RefCell<VecDeque<Vec<u8>>>);

impl BodyStream for Chunks {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let next = self.0.borrow_mut().pop_front();
        start(async move { Ok(next) })
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        start(async { Ok(()) })
    }
}

#[derive(Default)]
struct Wire {
    routes: RefCell<Value>,
    mark: RefCell<String>,
    fetched: RefCell<Vec<Value>>,
    /// When delayed replies are due.
    taken: RefCell<Vec<f64>>,
}

impl Wire {
    fn routes(&self, routes: &Value) {
        *self.routes.borrow_mut() = routes.clone();
    }

    fn step(&self) -> String {
        let name = mark();
        self.mark.borrow_mut().clone_from(&name);
        self.fetched.borrow_mut().clear();
        name
    }

    fn take(&self) -> Value {
        Value::Array(std::mem::take(&mut self.fetched.borrow_mut()))
    }
}

/// The body of a reply: one text, or `hex` chunks and then `pad` spaces.
fn reply_body(reply: &Value) -> Option<Rc<dyn BodyStream>> {
    let chunks: VecDeque<Vec<u8>> = match opt_text(reply, "body") {
        Some(body) if body.is_empty() => VecDeque::new(),
        Some(body) => [body.into_bytes()].into(),
        None if reply.get("hex").is_some() => list(reply, "hex")
            .iter()
            .map(|chunk| from_hex(&string_of(chunk)))
            .chain(number(reply, "pad").map(|n| vec![b' '; n as usize]))
            .collect(),
        None => return None,
    };
    Some(Rc::new(Chunks(RefCell::new(chunks))))
}

fn from_hex(text: &str) -> Vec<u8> {
    let digits: Vec<u32> = text.chars().filter_map(|c| c.to_digit(16)).collect();
    let (pairs, _) = digits.as_chunks::<2>();
    pairs.iter().map(|[a, b]| (a * 16 + b) as u8).collect()
}

struct Faked(Rc<Wire>);

impl Fetch for Faked {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let logged = logs_since(&self.0.mark.borrow()).len();
        self.0.fetched.borrow_mut().push(obj(vec![
            ("url", s(url)),
            (
                "headers",
                arr(&init.headers, |(k, v)| Value::Array(vec![s(k), s(v)])),
            ),
            ("logs", n(logged as f64)),
        ]));
        let reply = self.0.routes.borrow().get(url).cloned();
        let answered = match &reply {
            Some(reply) if reply.get("reject").is_none() => {
                let status = number(reply, "status").unwrap_or(200.0);
                let mut headers = Headers::new();
                if let Some(length) = opt_text(reply, "length") {
                    headers.push("content-length", length);
                }
                Ok(Response::new(status, headers, reply_body(reply)))
            }
            other => {
                let why = other.as_ref().and_then(|r| opt_text(r, "reject"));
                Err(Thrown::named(
                    "Error",
                    why.unwrap_or_else(|| "offline".to_owned()).as_str(),
                ))
            }
        };
        let delay = reply.as_ref().and_then(|r| number(r, "delay"));
        // No two answers in one millisecond, as in the recorder.
        let wait = delay.filter(|ms| *ms > 0.0).map(|ms| {
            let mut taken = self.0.taken.borrow_mut();
            let now = date_now();
            let mut wait = ms;
            while taken.contains(&(now + wait)) {
                wait += 1.0;
            }
            taken.push(now + wait);
            wait
        });
        start(async move {
            if let Some(ms) = wait {
                sleep(ms).await;
            }
            answered
        })
    }
}

// ── Source registry ────────────────────────────────────────────────────────

fn source_value(source: &ProviderOfficialSource) -> Value {
    obj(vec![
        ("url", Value::String(source.url.clone())),
        ("label", source.label.clone().unwrap_or(Value::Undefined)),
        ("kind", maybe(source.kind.as_ref(), s)),
    ])
}

fn registry_case(w: &World, path: Option<&str>) -> Outcome {
    let mark = mark();
    match load_provider_source_registry(path) {
        Ok(registry) => {
            let mut providers = Object::new();
            for (name, sources) in &registry.providers {
                providers.insert(name.as_str(), arr(sources, source_value));
            }
            Outcome::ok(obj(vec![
                (
                    "registry",
                    w.plain(&obj(vec![
                        ("version", n(registry.version)),
                        ("providers", Value::Object(providers)),
                    ])),
                ),
                ("logs", logs_value(w, &mark)),
            ]))
        }
        Err(e) => thrown(e),
    }
}

fn signal_value(signal: &ProviderOfficialSignal) -> Value {
    obj(vec![
        ("kind", s(signal.kind.as_str())),
        ("title", s(&signal.title)),
        ("value", s(&signal.value)),
        ("url", s(&signal.url)),
        ("sourceLabel", s(&signal.source_label)),
        ("tags", strings(&signal.tags)),
    ])
}

fn signals_case(w: &World, input: &Value) -> Outcome {
    let source = input.get("source").unwrap();
    let source = ProviderOfficialSource {
        url: text(source, "url").as_str().into(),
        label: source.get("label").cloned(),
        kind: opt_text(source, "kind"),
    };
    match extract_provider_official_signals(
        &text(input, "provider"),
        &source,
        &text(input, "content"),
    ) {
        Ok(signals) => Outcome::ok(w.plain(&arr(&signals, signal_value))),
        Err(e) => thrown(e),
    }
}

// ── Knowledge ──────────────────────────────────────────────────────────────

struct Lookup {
    info: Option<ModelCapabilitySnapshot>,
    seat: Value,
    asked: RefCell<Vec<Value>>,
}

impl ModelIntelligenceLookup for Lookup {
    fn get_model_info(&self, model_id: &str) -> Option<ModelCapabilitySnapshot> {
        self.asked
            .borrow_mut()
            .push(Value::Array(vec![s("info"), s(model_id)]));
        self.info.clone()
    }

    fn has_seat_price(&self) -> bool {
        self.seat.as_str().is_none_or(|v| *v != *"none")
    }

    fn get_seat_price(&self, seat: &str, model: &str) -> Option<ModelRates> {
        self.asked
            .borrow_mut()
            .push(Value::Array(vec![s("seat"), s(seat), s(model)]));
        Some(ModelRates {
            input: number(&self.seat, "input")?,
            output: number(&self.seat, "output")?,
        })
    }
}

fn model_capabilities(v: &Value) -> ModelCapabilitySnapshot {
    ModelCapabilitySnapshot {
        context_window: number(v, "contextWindow").unwrap(),
        max_output_tokens: number(v, "maxOutputTokens"),
        input_price_per_million: number(v, "inputPricePerMillion"),
        output_price_per_million: number(v, "outputPricePerMillion"),
        supports_vision: flag(v, "supportsVision").unwrap(),
        supports_thinking: flag(v, "supportsThinking").unwrap(),
        supports_tool_calling: flag(v, "supportsToolCalling").unwrap(),
        supports_streaming: flag(v, "supportsStreaming").unwrap(),
    }
}

fn workload_scores(snapshot: &ProviderIntelligenceSnapshot) -> Value {
    let mut out = Object::new();
    for workload in PROVIDER_WORKLOADS {
        out.insert(workload.as_str(), n(snapshot.workload_score(workload)));
    }
    Value::Object(out)
}

fn intelligence_value(p: &ProviderIntelligenceSnapshot) -> Value {
    obj(vec![
        ("providerName", s(&p.provider_name)),
        ("providerLabel", s(&p.provider_label)),
        ("modelId", maybe(p.model_id.as_ref(), s)),
        ("contextWindow", n(p.context_window)),
        ("maxMessages", n(p.max_messages)),
        ("strengths", strings(&p.strengths)),
        ("limitations", strings(&p.limitations)),
        ("behavioralHints", strings(&p.behavioral_hints)),
        ("featureTags", strings(&p.feature_tags)),
        ("workloadScores", workload_scores(p)),
        (
            "economics",
            obj(vec![
                (
                    "inputPricePerMillion",
                    maybe(p.economics.input_price_per_million, n),
                ),
                (
                    "outputPricePerMillion",
                    maybe(p.economics.output_price_per_million, n),
                ),
            ]),
        ),
        (
            "capabilities",
            obj(vec![
                (
                    "supportsVision",
                    Value::Bool(p.capabilities.supports_vision),
                ),
                (
                    "supportsThinking",
                    Value::Bool(p.capabilities.supports_thinking),
                ),
                (
                    "supportsToolCalling",
                    Value::Bool(p.capabilities.supports_tool_calling),
                ),
                (
                    "supportsStreaming",
                    Value::Bool(p.capabilities.supports_streaming),
                ),
            ]),
        ),
    ])
}

fn knowledge_case(w: &World, input: &Value) -> Outcome {
    let caps = input.get("caps").filter(|c| !matches!(c, Value::Null));
    let features = |c: &Value| {
        c.get("specialFeatures")
            .and_then(Value::as_array)
            .map(|items| items.iter().map(string_of).collect::<Vec<_>>())
    };
    let full = caps
        .filter(|c| flag(c, "full") == Some(true))
        .map(|c| ProviderCapabilities {
            max_tokens: 100.0,
            streaming: flag(c, "streaming").unwrap(),
            structured_streaming: false,
            tool_calling: flag(c, "toolCalling").unwrap(),
            vision: flag(c, "vision").unwrap(),
            system_prompt: true,
            context_window: number(c, "contextWindow"),
            thinking_supported: flag(c, "thinkingSupported"),
            special_features: features(c),
            ..ProviderCapabilities::default()
        });
    let part =
        caps.filter(|c| flag(c, "full") == Some(false))
            .map(|c| ProviderCapabilitySnapshot {
                context_window: number(c, "contextWindow"),
                supports_vision: flag(c, "supportsVision"),
                supports_thinking: flag(c, "supportsThinking"),
                supports_tool_calling: flag(c, "supportsToolCalling"),
                supports_streaming: flag(c, "supportsStreaming"),
                special_features: features(c),
            });
    let view = || {
        full.as_ref()
            .map(CapabilityView::Full)
            .or_else(|| part.as_ref().map(CapabilityView::Snapshot))
    };
    let lookup = input
        .get("lookup")
        .filter(|l| !matches!(l, Value::Null))
        .map(|l| Lookup {
            info: l
                .get("info")
                .filter(|i| !matches!(i, Value::Null))
                .map(model_capabilities),
            seat: l.get("seat").cloned().unwrap(),
            asked: RefCell::default(),
        });
    let asked = || lookup.as_ref().map(|l| l as &dyn ModelIntelligenceLookup);
    let provider = text(input, "provider");
    let model = opt_text(input, "modelId");
    let model = model.as_deref();
    let label = opt_text(input, "label");
    let label = label.as_deref();
    let behavioral = opt_text(input, "override").and_then(|p| get_baseline_profile(&p));
    let snapshot = get_provider_intelligence_snapshot(
        &provider,
        model,
        asked(),
        view(),
        label,
        behavioral.as_ref(),
    );
    let calls = lookup
        .as_ref()
        .map(|l| std::mem::take(&mut *l.asked.borrow_mut()))
        .unwrap_or_default();
    Outcome::ok(w.plain(&obj(vec![
        ("snapshot", intelligence_value(&snapshot)),
        ("calls", Value::Array(calls)),
        (
            "text",
            s(build_provider_intelligence(
                &provider,
                model,
                asked(),
                view(),
                label,
            )),
        ),
        (
            "maxMessages",
            n(get_recommended_max_messages(
                &provider,
                model,
                asked(),
                view(),
                label,
            )),
        ),
        ("context", s(format_context_window(snapshot.context_window))),
    ])))
}

// ── Feeds ──────────────────────────────────────────────────────────────────

fn model_value(m: &ModelInfo) -> Value {
    obj(vec![
        ("id", s(&m.id)),
        ("provider", s(&m.provider)),
        ("contextWindow", n(m.context_window)),
        ("maxOutputTokens", n(m.max_output_tokens)),
        ("inputPricePerMillion", maybe(m.input_price_per_million, n)),
        (
            "outputPricePerMillion",
            maybe(m.output_price_per_million, n),
        ),
        ("supportsVision", Value::Bool(m.supports_vision)),
        ("supportsThinking", Value::Bool(m.supports_thinking)),
        ("supportsToolCalling", Value::Bool(m.supports_tool_calling)),
        ("supportsStreaming", Value::Bool(m.supports_streaming)),
        ("lastUpdated", n(m.last_updated)),
    ])
}

fn partial_value(m: &PartialModelInfo) -> Value {
    obj(vec![
        ("id", maybe(m.id.as_ref(), s)),
        ("provider", maybe(m.provider.as_ref(), s)),
        ("contextWindow", maybe(m.context_window, n)),
        ("maxOutputTokens", maybe(m.max_output_tokens, n)),
        ("inputPricePerMillion", maybe(m.input_price_per_million, n)),
        (
            "outputPricePerMillion",
            maybe(m.output_price_per_million, n),
        ),
        ("supportsVision", maybe(m.supports_vision, Value::Bool)),
        ("supportsThinking", maybe(m.supports_thinking, Value::Bool)),
        (
            "supportsToolCalling",
            maybe(m.supports_tool_calling, Value::Bool),
        ),
        ("lastUpdated", maybe(m.last_updated, n)),
    ])
}

fn facts_value(f: &ModelFacts) -> Value {
    obj(vec![
        ("contextWindow", maybe(f.context_window, n)),
        ("maxOutputTokens", maybe(f.max_output_tokens, n)),
        ("inputPricePerMillion", maybe(f.input_price_per_million, n)),
        (
            "outputPricePerMillion",
            maybe(f.output_price_per_million, n),
        ),
        ("supportsVision", maybe(f.supports_vision, Value::Bool)),
        (
            "supportsToolCalling",
            maybe(f.supports_tool_calling, Value::Bool),
        ),
        ("supportsThinking", maybe(f.supports_thinking, Value::Bool)),
        (
            "reasoningEfforts",
            f.reasoning_efforts.clone().unwrap_or(Value::Undefined),
        ),
        ("releaseDate", maybe(f.release_date.as_ref(), s)),
        ("status", maybe(f.status.as_ref(), s)),
    ])
}

fn fact_row(row: &ModelFactRow) -> Value {
    let mut out = Object::new();
    out.insert("feedProvider", s(&row.feed_provider));
    out.insert("model", s(&row.model));
    if let Value::Object(facts) = &facts_value(&row.facts) {
        for (key, value) in facts.iter() {
            out.insert(key.clone(), value.clone());
        }
    }
    Value::Object(out)
}

async fn feeds_case(w: World, input: Value) -> Outcome {
    let wire = Rc::new(Wire::default());
    let mut routes = Object::new();
    routes.insert(LITELLM, input.get("litellm").cloned().unwrap());
    routes.insert(
        "https://models.dev/api.json",
        input.get("dev").cloned().unwrap(),
    );
    wire.routes(&Value::Object(routes));
    let http: Rc<dyn Fetch> = Rc::new(Faked(wire.clone()));
    let mark = wire.step();
    let lite = match fetch_litellm(&http).await {
        Ok(feed) => feed,
        Err(e) => return thrown(e),
    };
    let other = match fetch_models_dev(&http).await {
        Ok(feed) => feed,
        Err(e) => return thrown(e),
    };
    let logs = logs_value(&w, &mark);
    let mut merged: Models = lite.models.clone();
    merge_enrichment(&mut merged, &other.models);
    let mut alone = Models::new();
    merge_enrichment(&mut alone, &other.models);
    let entries = |models: &Models| arr(models, |(k, m)| Value::Array(vec![s(k), model_value(m)]));
    Outcome::ok(obj(vec![
        ("fetched", wire.take()),
        ("logs", logs),
        ("lite", w.plain(&arr(lite.models.values(), model_value))),
        ("liteFacts", w.plain(&arr(&lite.facts, fact_row))),
        ("dev", w.plain(&arr(other.models.values(), partial_value))),
        ("devFacts", w.plain(&arr(&other.facts, fact_row))),
        ("merged", w.plain(&entries(&merged))),
        ("alone", w.plain(&entries(&alone))),
    ]))
}

// ── Catalog ────────────────────────────────────────────────────────────────

const SEATS: [&str; 6] = ["claude", "OpenAI", " groq ", "kimi", "3", "__proto__"];

fn served_value(m: &ServedModel) -> Value {
    obj(vec![
        ("id", s(&m.id)),
        ("type", maybe(m.r#type.as_ref(), s)),
        ("createdAt", maybe(m.created_at, n)),
        ("contextWindow", maybe(m.context_window, n)),
        ("maxOutput", maybe(m.max_output, n)),
        ("status", maybe(m.status.as_ref(), s)),
    ])
}

fn loaded_of(step: &Value) -> LoadedProviders {
    list(step, "loaded")
        .iter()
        .map(|p| LoadedProvider {
            name: text(p, "name"),
            label: None,
            default_model: None,
            models: list(p, "models")
                .iter()
                .map(|m| match m {
                    Value::String(id) => LoadedModel::Id(id.to_string_lossy()),
                    m => LoadedModel::Served(ServedModel {
                        id: text(m, "id"),
                        r#type: opt_text(m, "type"),
                        created_at: number(m, "createdAt"),
                        context_window: number(m, "contextWindow"),
                        max_output: number(m, "maxOutput"),
                        status: opt_text(m, "status"),
                    }),
                })
                .collect(),
        })
        .collect()
}

fn refresh_value(r: &sb_contracts::agents::providers::provider_types::RefreshResult) -> Value {
    obj(vec![
        ("modelsUpdated", n(r.models_updated)),
        ("source", s(r.source.as_str())),
        ("errors", strings(&r.errors)),
    ])
}

/// `"fetchedAt": <ms>` as an offset.
fn file_text(w: &World, text: &str) -> String {
    let mut parts = text.split("\"fetchedAt\": ");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let digits = part.bytes().take_while(u8::is_ascii_digit).count();
        out.push_str("\"fetchedAt\": ");
        match part[..digits].parse::<f64>() {
            Ok(at) => {
                let base = if (at - w.start).abs() < 1e9 {
                    w.start
                } else {
                    RECORDED_START
                };
                out.push_str("T+");
                out.push_str(&sb_js::number::number_to_string(at - base));
            }
            Err(_) => out.push_str(&part[..digits]),
        }
        out.push_str(&part[digits..]);
    }
    out
}

/// The times a recorded file holds, moved to this run's clock.
fn moved_file(start: f64, text: &str) -> String {
    let mut out = text.to_owned();
    for back in [5.0, 100.0, 5000.0] {
        out = out.replace(
            &sb_js::number::number_to_string(RECORDED_START - back),
            &sb_js::number::number_to_string(start - back),
        );
    }
    out
}

async fn catalog_case(w: World, input: Value) -> Outcome {
    let file = w.folder.join("nested").join("provider-model-catalog.json");
    let persisted = opt_text(&input, "persisted");
    let written = persisted.as_ref().map(|p| moved_file(w.start, p));
    if let Some(written) = &written {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, written).unwrap();
    }
    let next = Rc::new(RefCell::new(obj(vec![(
        "loaded",
        Value::Array(Vec::new()),
    )])));
    let events = Rc::new(RefCell::new(Vec::<Value>::new()));
    let load: Load = {
        let (next, events) = (next.clone(), events.clone());
        Rc::new(move |is_due: IsDue| {
            events.borrow_mut().push(obj(vec![(
                "load",
                arr(SEATS, |seat| Value::Bool(is_due(seat))),
            )]));
            let step = next.borrow().clone();
            start(async move {
                if let Some(ms) = number(&step, "delay").filter(|ms| *ms > 0.0) {
                    sleep(ms).await;
                }
                match opt_text(&step, "fail") {
                    Some(why) => Err(AppError::new(why)),
                    None => Ok(loaded_of(&step)),
                }
            })
        })
    };
    let options = ProviderModelCatalogOptions {
        load,
        now: Rc::new(date_now),
        ttl_ms: number(&input, "ttl").unwrap(),
        persist: Some(Rc::new(ProviderModelCatalogStore::new(
            &file.to_string_lossy(),
        ))),
        set_interval: None,
    };
    let catalog = match ProviderModelCatalog::create(options).await {
        Ok(catalog) => catalog,
        Err(e) => return thrown(e),
    };
    let state = || {
        obj(vec![
            ("snapshot", w.plain(&catalog.snapshot())),
            (
                "providers",
                arr(SEATS, |seat| {
                    obj(vec![
                        (
                            "models",
                            w.plain(&arr(&catalog.get_provider_models(seat), served_value)),
                        ),
                        (
                            "fetchedAt",
                            maybe(catalog.get_fetched_at(seat), |at| w.number(at)),
                        ),
                        ("stale", Value::Bool(catalog.is_stale(seat))),
                    ])
                }),
            ),
            (
                "file",
                or_null(std::fs::read_to_string(&file).ok(), |t| {
                    // Still the file as it was put there: the recording's own times.
                    match &persisted {
                        Some(persisted) if written.as_ref() == Some(&t) => s(persisted),
                        _ => s(w.text(&file_text(&w, &t))),
                    }
                }),
            ),
        ])
    };
    let mut off: Vec<Option<Box<dyn Fn()>>> = Vec::new();
    let mut results = vec![obj(vec![("state", state())])];
    for step in list(&input, "steps") {
        let mut result = Value::Undefined;
        if let Some(refresh) = step.get("refresh") {
            *next.borrow_mut() = step.clone();
            let seat = opt_text(refresh, "seat");
            let refreshed = catalog
                .clone()
                .refresh(RefreshOptions {
                    only_due: flag(refresh, "onlyDue") == Some(true),
                    seat: seat.as_deref(),
                })
                .await;
            result = refresh_value(&refreshed);
        } else if let Some(begin) = step.get("begin") {
            *next.borrow_mut() = step.clone();
            let refreshing = start(catalog.clone().refresh(RefreshOptions {
                only_due: flag(begin, "onlyDue") == Some(true),
                seat: None,
            }));
            let events = events.clone();
            drop(start(async move {
                let done = refresh_value(&refreshing.await);
                events.borrow_mut().push(obj(vec![("done", done)]));
            }));
            settle().await;
        } else if let Some(ms) = number(step, "advance") {
            advance(ms).await;
        } else if let Some(ms) = number(step, "start") {
            *next.borrow_mut() = step.clone();
            catalog.start_auto_refresh(ms);
        } else if step.get("stop").is_some() {
            catalog.stop_auto_refresh();
        } else if step.get("listen").is_some() {
            let (events, told) = (events.clone(), off.len());
            off.push(Some(Box::new(catalog.on_refresh(Rc::new(move || {
                events
                    .borrow_mut()
                    .push(obj(vec![("told", n(told as f64))]));
            })))));
        } else if !off.is_empty()
            && let Some(unlisten) = off.remove(0)
        {
            unlisten();
        }
        let events = std::mem::take(&mut *events.borrow_mut());
        results.push(obj(vec![
            ("result", result),
            ("events", Value::Array(events)),
            ("state", state()),
        ]));
    }
    catalog.stop_auto_refresh();
    Outcome::ok(Value::Array(results))
}

async fn store_error_case(w: World, input: Value) -> Outcome {
    let kind = text(&input, "kind");
    let file = if kind == "parent-is-a-file" {
        std::fs::write(w.folder.join("f"), "").unwrap();
        w.folder.join("f").join("c.json")
    } else {
        w.folder.join("c.json")
    };
    let file = file.to_string_lossy().into_owned();
    if kind == "target-is-a-folder" {
        std::fs::create_dir(&file).unwrap();
    }
    if kind == "tmp-is-a-folder" {
        std::fs::create_dir(format!("{file}.tmp")).unwrap();
    }
    let load: Load = Rc::new(|_| {
        start(async {
            Ok(vec![LoadedProvider {
                name: "a".to_owned(),
                models: vec![LoadedModel::Id("m".to_owned())],
                label: None,
                default_model: None,
            }])
        })
    });
    let catalog = ProviderModelCatalog::new(ProviderModelCatalogOptions {
        load,
        now: Rc::new(date_now),
        ttl_ms: 1.0,
        persist: Some(Rc::new(ProviderModelCatalogStore::new(&file))),
        set_interval: None,
    });
    let result = catalog.refresh(RefreshOptions::default()).await;
    let store = ProviderModelCatalogStore::new(&file);
    // A file renamed onto a folder: libuv answers `EPERM` on Windows, `EISDIR` where the cases
    // were recorded. There, the one is read as the other.
    let folder_in_the_way = cfg!(windows) && kind == "target-is-a-folder";
    let recorded = |value: Value| match value {
        Value::Array(ref items) if folder_in_the_way => Value::Array(
            items
                .iter()
                .cloned()
                .map(|item| match item.as_str() {
                    Some(text) => s(text.to_string_lossy().replace(
                        "EPERM: operation not permitted, rename",
                        "EISDIR: illegal operation on a directory, rename",
                    )),
                    None => item,
                })
                .collect(),
        ),
        other => other,
    };
    match CatalogPersist::load(&store).await {
        Ok(loaded) => Outcome::ok(w.plain(&obj(vec![
            ("result", {
                let mut result = refresh_value(&result);
                if let Value::Object(fields) = &mut result
                    && let Some(errors) = fields.get("errors").cloned()
                {
                    fields.insert("errors", recorded(errors));
                }
                result
            }),
            ("loaded", loaded.unwrap_or(Value::Null)),
        ]))),
        Err(e) => thrown(e),
    }
}

// ── Profiles ───────────────────────────────────────────────────────────────

fn dump(w: &World, file: &Path, tables: &[&str]) -> Value {
    let db = sb_sqlite::Connection::open(file).unwrap();
    let mut out = Object::new();
    for table in tables {
        let columns: Vec<String> = sb_sqlite::all(&db, &format!("PRAGMA table_info({table})"), &[])
            .unwrap()
            .iter()
            .map(|c| string_of(c.get("name").unwrap()))
            .collect();
        if columns.is_empty() {
            continue;
        }
        let select: Vec<String> = columns
            .iter()
            .map(|c| format!("typeof({c}), {c}"))
            .collect();
        let rows = sb_sqlite::all(
            &db,
            &format!("SELECT {} FROM {table} ORDER BY rowid", select.join(", ")),
            &[],
        )
        .unwrap();
        out.insert(
            *table,
            arr(&rows, |row| {
                Value::Array(row.iter().map(|(_, v)| w.plain(v)).collect())
            }),
        );
    }
    Value::Object(out)
}

fn profile_row(v: &Value) -> ProfileAccumulatorRow {
    ProfileAccumulatorRow {
        key: text(v, "key"),
        dimension: text(v, "dimension"),
        ema: number(v, "ema").unwrap(),
        samples: number(v, "samples").unwrap(),
        updated_at: number(v, "updatedAt")
            .or_else(|| number(v, "updated_at"))
            .unwrap(),
        observations: number(v, "observations"),
    }
}

fn profile_value(r: &ProfileAccumulatorRow) -> Value {
    obj(vec![
        ("key", s(&r.key)),
        ("dimension", s(&r.dimension)),
        ("ema", n(r.ema)),
        ("samples", n(r.samples)),
        ("updatedAt", n(r.updated_at)),
        ("observations", maybe(r.observations, n)),
    ])
}

const OLD_PROFILES: &str = "CREATE TABLE dynamic_behavioral_profiles (key TEXT NOT NULL, dimension TEXT NOT NULL, ema REAL NOT NULL, samples REAL NOT NULL, updated_at INTEGER NOT NULL, PRIMARY KEY (key, dimension))";

async fn profiles_case(w: World, input: Value) -> Outcome {
    let file = w.folder.join("deep").join("profiles.db");
    if flag(&input, "old") == Some(true) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let db = sb_sqlite::Connection::open(&file).unwrap();
        sb_sqlite::exec(&db, OLD_PROFILES).unwrap();
        for row in list(&input, "seeded") {
            let row = profile_row(row);
            sb_sqlite::run(
                &db,
                "INSERT INTO dynamic_behavioral_profiles VALUES (?, ?, ?, ?, ?)",
                &[
                    s(row.key),
                    s(row.dimension),
                    n(row.ema),
                    n(row.samples),
                    n(row.updated_at),
                ],
            )
            .unwrap();
        }
    }
    let path = file.to_string_lossy().into_owned();
    let open = || SqliteDynamicProfilePersistence::new(sb_sqlite::Db::spawn().unwrap(), &path);
    let mut results = Vec::new();
    let mut persist = match open() {
        Ok(persist) => persist,
        Err(e) => return thrown(e),
    };
    macro_rules! load {
        () => {
            match persist.load().await {
                Ok(rows) => results.push(arr(&rows, profile_value)),
                Err(e) => return thrown(e),
            }
        };
    }
    load!();
    for rows in list(&input, "saves") {
        let rows = rows.as_array().unwrap().iter().map(profile_row).collect();
        if let Err(e) = persist.save(rows).await {
            return thrown(e);
        }
        load!();
    }
    persist.close();
    persist.close();
    persist = match open() {
        Ok(persist) => persist,
        Err(e) => return thrown(e),
    };
    load!();
    persist.close();
    Outcome::ok(w.plain(&obj(vec![
        ("results", Value::Array(results)),
        ("dump", dump(&w, &file, &["dynamic_behavioral_profiles"])),
    ])))
}

// ── The service ────────────────────────────────────────────────────────────

const TABLES: [&str; 4] = [
    "model_info",
    "model_meta",
    "provider_official_snapshot",
    "model_facts",
];
const IDS: [&str; 7] = [
    "openai/gpt-5.4",
    "x/claude-sonnet-5",
    "x/",
    "nothing",
    "accounts/fireworks/models/gap",
    "qwen3.6-plus",
    "",
];
const MODEL_NAMES: [&str; 33] = [
    "claude-sonnet-5",
    "claude-opus-5",
    "claude-gap-1",
    "gpt-5.4",
    "gpt-gap",
    "o3-mini",
    "o4-mini",
    "gemini-gap-pro",
    "deepseek-chat",
    "deepseek-r9",
    "qwen-thinking-x",
    "kimi-k2.6",
    "moonshot-v9",
    "mistral-large-3",
    "codestral-x",
    "pixtral-y",
    "llama-gap",
    "minimax-z",
    "groq-fast",
    "plain-model",
    "thing-free",
    "thing:FREE",
    "qwen3.6-plus",
    "opencode/gpt-5.5",
    "a/b/c",
    "42",
    "7",
    "Claude-SONNET-up",
    "ollama-local",
    "llama3.3",
    "MiniMax-M2.7",
    "claude-haiku-4-5",
    "",
];
const SEATS_ASKED: [&str; 11] = [
    "claude",
    "anthropic",
    "openai",
    "opencode",
    "opencode2",
    "ollama",
    "gemini",
    "kimi",
    "together",
    "groq",
    "qwen",
];

fn model_names() -> &'static [&'static str] {
    &MODEL_NAMES[..32]
}

fn asked_ids() -> Vec<&'static str> {
    model_names()
        .iter()
        .copied()
        .chain(IDS[..6].iter().copied())
        .collect()
}

fn snapshot_of(p: &ProviderOfficialSnapshot) -> Value {
    obj(vec![
        ("provider", s(&p.provider)),
        ("lastUpdated", n(p.last_updated)),
        ("sourceUrls", strings(&p.source_urls)),
        ("signals", arr(&p.signals, signal_value)),
        ("featureTags", strings(&p.feature_tags)),
    ])
}

fn rates(r: ModelRates) -> Value {
    obj(vec![("input", n(r.input)), ("output", n(r.output))])
}

fn view(service: &ModelIntelligenceService) -> Value {
    obj(vec![
        ("size", n(service.size() as f64)),
        ("all", arr(&service.get_all_models(), model_value)),
        (
            "info",
            arr(asked_ids(), |id| {
                or_null(service.get_model_info(id), |m| model_value(&m))
            }),
        ),
        (
            "byProvider",
            arr(
                [
                    "claude",
                    "anthropic",
                    "openai",
                    "Kimi (Moonshot)",
                    "opencode",
                ],
                |p| arr(&service.get_provider_models(p), |m| s(&m.id)),
            ),
        ),
        (
            "official",
            arr(["claude", "Gemini", "one", "kimi"], |p| {
                or_null(service.get_provider_official_snapshot(p), |x| {
                    snapshot_of(&x)
                })
            }),
        ),
        (
            "health",
            arr(
                [
                    None,
                    Some(""),
                    Some(" Claude "),
                    Some("gemini"),
                    Some("one"),
                ],
                |p| {
                    let health = service.get_catalog_health(p);
                    obj(vec![
                        ("refreshIntervalMs", n(health.refresh_interval_ms)),
                        ("stale", Value::Bool(health.stale)),
                        ("snapshotAgeMs", maybe(health.snapshot_age_ms, n)),
                    ])
                },
            ),
        ),
        ("stale", Value::Bool(service.is_stale())),
        (
            "seats",
            arr(SEATS_ASKED, |seat| {
                arr(
                    [
                        "claude-sonnet-5",
                        "gpt-5.4",
                        "gpt-gap",
                        "qwen3.6-plus",
                        "claude-haiku-4-5-20251001",
                        "thing-free",
                        "plain-model",
                    ],
                    |m| or_null(service.get_seat_price(seat, m), rates),
                )
            }),
        ),
        (
            "rates",
            arr(["openai", "claude", "groq"], |seat| {
                let r = resolve_cost_rates(seat, Some("gpt-gap"));
                obj(vec![
                    ("input", n(r.input)),
                    ("output", n(r.output)),
                    ("source", s(r.source.as_str())),
                ])
            }),
        ),
        (
            "shape",
            arr(&SEATS_ASKED[..4], |seat| {
                or_null(stated_facts(seat, "gpt-gap"), |f| {
                    obj(vec![
                        ("contextWindow", maybe(f.context_window, n)),
                        ("maxOutputTokens", maybe(f.max_output_tokens, n)),
                        ("supportsVision", maybe(f.supports_vision, Value::Bool)),
                        (
                            "reasoningEfforts",
                            f.reasoning_efforts.unwrap_or(Value::Undefined),
                        ),
                        ("releaseDate", maybe(f.release_date.as_ref(), s)),
                        ("structuredOutput", maybe(f.structured_output, Value::Bool)),
                    ])
                })
            }),
        ),
    ])
}

/// Lets what was started run.
async fn settle() {
    for _ in 0..3 {
        set_immediate().await;
    }
}

async fn advance(ms: f64) {
    settle().await;
    sleep(ms).await;
    // What falls due in the same millisecond is fired too.
    for _ in 0..3 {
        settle().await;
    }
}

fn seed(db_path: &str, rows: &[Value]) {
    std::fs::create_dir_all(Path::new(db_path).parent().unwrap()).unwrap();
    let db = sb_sqlite::Connection::open(db_path).unwrap();
    for statement in [
        "CREATE TABLE IF NOT EXISTS model_info (id TEXT PRIMARY KEY, provider TEXT NOT NULL, context_window INTEGER NOT NULL, max_output_tokens INTEGER NOT NULL, input_price_per_million REAL NOT NULL, output_price_per_million REAL NOT NULL, supports_vision INTEGER NOT NULL DEFAULT 0, supports_thinking INTEGER NOT NULL DEFAULT 0, supports_tool_calling INTEGER NOT NULL DEFAULT 0, supports_streaming INTEGER NOT NULL DEFAULT 0, last_updated INTEGER NOT NULL)",
        "CREATE TABLE IF NOT EXISTS model_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
        "CREATE TABLE IF NOT EXISTS provider_official_snapshot (provider TEXT PRIMARY KEY, last_updated INTEGER NOT NULL, source_urls_json TEXT NOT NULL, signals_json TEXT NOT NULL, feature_tags_json TEXT NOT NULL)",
    ] {
        sb_sqlite::exec(&db, statement).unwrap();
    }
    // Times are written as offsets from now.
    let now = date_now();
    for row in rows {
        let table = text(row, "table");
        let mut values = list(row, "values").to_vec();
        if table == "model_info" {
            values[10] = n(now + sb_replay::to_number(&values[10]));
        }
        if table == "provider_official_snapshot" {
            values[1] = n(now + sb_replay::to_number(&values[1]));
        }
        if table == "model_meta" {
            let held = string_of(&values[1]);
            if held.starts_with('-') {
                values[1] = s(sb_js::number::number_to_string(
                    now + held.parse::<f64>().unwrap(),
                ));
            }
        }
        let marks = vec!["?"; values.len()].join(", ");
        sb_sqlite::run(
            &db,
            &format!("INSERT OR REPLACE INTO {table} VALUES ({marks})"),
            &values,
        )
        .unwrap();
    }
}

async fn service_case(w: World, input: Value) -> Outcome {
    let db_name = opt_text(&input, "dbName").unwrap_or_else(|| "db/models.db".to_owned());
    let db_path = format!("{}/{db_name}", w.folder.display());
    let sources_path = w.folder.join("sources.json");
    if let Some(sources) = opt_text(&input, "sources") {
        std::fs::write(&sources_path, sources).unwrap();
    }
    let blocked = flag(&input, "blocked") == Some(true);
    if blocked {
        std::fs::write(w.folder.join("db"), "").unwrap();
    }
    let wire = Rc::new(Wire::default());
    let http: Rc<dyn Fetch> = Rc::new(Faked(wire.clone()));
    let hours = number(&input, "refreshHours");
    let make = || {
        ModelIntelligenceService::new(ModelIntelligenceServiceOptions {
            refresh_hours: hours,
            provider_sources_path: Some(sources_path.to_string_lossy().into_owned()),
            http: Some(http.clone()),
            db: None,
        })
    };
    let options = |step: &Value| InitializeModelIntelligenceOptions {
        refresh_on_initialize: flag(step, "refreshOnInitialize"),
    };
    let mut service = make();
    let mut results = Vec::new();
    // What a `begin` started and has ended since: `[step, result]`.
    let ended = Rc::new(RefCell::new(Vec::<Value>::new()));
    for (at, step) in list(&input, "steps").iter().enumerate() {
        let mark = wire.step();
        if let Some(world) = step.get("world") {
            wire.routes(world);
        }
        let mut result = Value::Undefined;
        let done = match text(step, "do").as_str() {
            "init" => {
                service
                    .clone()
                    .initialize(db_path.clone(), options(step))
                    .await
            }
            "refresh" => service.clone().refresh().await.map(|r| {
                result = refresh_value(&r);
            }),
            "begin" => {
                let (service, options, path) = (service.clone(), options(step), db_path.clone());
                let (ended, init) = (ended.clone(), text(step, "what") == "init");
                let running = start(async move {
                    if init {
                        service.initialize(path, options).await.unwrap();
                        Value::Null
                    } else {
                        refresh_value(&service.refresh().await.unwrap())
                    }
                });
                drop(start(async move {
                    let result = running.await;
                    let entry = Value::Array(vec![n(at as f64), result]);
                    ended.borrow_mut().push(entry);
                }));
                Ok(())
            }
            "sources" => {
                std::fs::write(&sources_path, text(step, "text")).unwrap();
                Ok(())
            }
            "advance" => {
                advance(number(step, "ms").unwrap()).await;
                Ok(())
            }
            "restart" => {
                service.shutdown();
                service = make();
                service
                    .clone()
                    .initialize(db_path.clone(), options(step))
                    .await
            }
            "shutdown" => {
                service.shutdown();
                Ok(())
            }
            _ => {
                seed(&db_path, list(step, "rows"));
                Ok(())
            }
        };
        if let Err(e) = done {
            return thrown(e);
        }
        settle().await;
        if input.get("dbName").is_some() {
            result = w.plain(&Value::Array(std::mem::take(&mut *ended.borrow_mut())));
        }
        let logs = logs_value(&w, &mark);
        results.push(obj(vec![
            ("result", result),
            ("fetched", wire.take()),
            ("logs", logs),
            ("view", w.plain(&view(&service))),
        ]));
    }
    service.shutdown();
    // `existsSync` keeps a name's last space on Windows (Node asks under `\\?\`), where the
    // standard library drops it and would find the database better-sqlite3 made of the trimmed
    // name.
    let kept = !(cfg!(windows) && db_path.ends_with(' '));
    let tables = if !blocked && kept && Path::new(&db_path).exists() {
        dump(&w, Path::new(&db_path), &TABLES)
    } else {
        Value::Null
    };
    Outcome::ok(obj(vec![
        ("results", Value::Array(results)),
        ("tables", tables),
    ]))
}

async fn written_case(w: World, input: Value) -> Outcome {
    let db_path = w.folder.join("models.db");
    std::fs::write(&db_path, base64(&text(&input, "database"))).unwrap();
    let wire = Rc::new(Wire::default());
    let http: Rc<dyn Fetch> = Rc::new(Faked(wire));
    let reader = ModelIntelligenceService::new(ModelIntelligenceServiceOptions {
        refresh_hours: None,
        provider_sources_path: Some(w.folder.join("none.json").to_string_lossy().into_owned()),
        http: Some(http),
        db: None,
    });
    let options = InitializeModelIntelligenceOptions {
        refresh_on_initialize: Some(false),
    };
    if let Err(e) = reader
        .clone()
        .initialize(db_path.to_string_lossy().into_owned(), options)
        .await
    {
        return thrown(e);
    }
    let out = obj(vec![
        ("all", arr(&reader.get_all_models(), model_value)),
        (
            "official",
            maybe(reader.get_provider_official_snapshot("claude"), |x| {
                snapshot_of(&x)
            }),
        ),
        (
            "seats",
            arr(SEATS_ASKED, |seat| {
                arr(model_names(), |m| {
                    or_null(reader.get_seat_price(seat, m), rates)
                })
            }),
        ),
        ("stale", Value::Bool(reader.is_stale())),
    ]);
    reader.shutdown();
    Outcome::ok(w.plain(&out))
}

fn base64(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut held, mut bits) = (0u32, 0);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => break,
        };
        held = held << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
        }
    }
    out
}

/// What the path is with `MEMORY_DB_PATH` set, asked of this binary run again.
fn path_in_a_child(memory_db_path: &str) -> String {
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "the_path_of_the_environment",
            "--ignored",
            "--nocapture",
        ])
        .env("MEMORY_DB_PATH", memory_db_path)
        .output()
        .unwrap();
    String::from_utf8(child.stdout)
        .unwrap()
        .lines()
        .find_map(|line| line.split_once("PATH=").map(|(_, path)| path.to_owned()))
        .unwrap()
}

// ── Running a case ─────────────────────────────────────────────────────────

fn folder_name(case: &Case) -> Option<String> {
    let index = case.name.rsplit(' ').next()?;
    Some(match case.op.as_str() {
        "catalog" => format!("catalog-{index}"),
        "store-error" => index.to_owned(),
        "profiles" => format!("profiles-{index}"),
        "service" => format!("service-{index}"),
        "written" => format!("written-{index}"),
        _ => return None,
    })
}

async fn run_case(
    op: String,
    name: String,
    input: Value,
    work: PathBuf,
    folder: PathBuf,
) -> Outcome {
    use_virtual_time();
    let stamp = hardcoded_models().values().next().map(|m| m.last_updated);
    let w = World {
        start: date_now(),
        folder,
        stamp,
        recorded_times: op == "written",
    };
    match op.as_str() {
        "registry" => {
            let index = name.rsplit(' ').next().unwrap_or_default();
            let file = work.join(format!("registry-{index}.json"));
            std::fs::write(&file, text(&input, "text")).unwrap();
            registry_case(
                &World {
                    folder: work.clone(),
                    ..w
                },
                Some(&file.to_string_lossy()),
            )
        }
        "registry-path" => {
            let w = World {
                folder: work.clone(),
                ..w
            };
            let path = match text(&input, "kind").as_str() {
                "default" => None,
                "legacy" => Some(DEFAULT_PROVIDER_SOURCE_REGISTRY_PATH.to_owned()),
                "missing" => Some(work.join("none.json").to_string_lossy().into_owned()),
                "given" => {
                    std::fs::write(work.join("registry-0.json"), "{}").unwrap();
                    Some(format!("{}{}", work.display(), text(&input, "path")))
                }
                _ => Some(work.to_string_lossy().into_owned()),
            };
            registry_case(&w, path.as_deref())
        }
        "signals" => signals_case(&w, &input),
        "knowledge" => knowledge_case(&w, &input),
        "context-score" => {
            let caps = ProviderCapabilitySnapshot {
                context_window: number(&input, "tokens"),
                ..ProviderCapabilitySnapshot::default()
            };
            let snapshot = get_provider_intelligence_snapshot(
                "mystery",
                None,
                None,
                Some(CapabilityView::Snapshot(&caps)),
                None,
                None,
            );
            Outcome::ok(workload_scores(&snapshot))
        }
        "feeds" => feeds_case(w, input).await,
        "feed-key" => match feed_provider_key(&text(&input, "name")) {
            Ok(key) => Outcome::ok(s(key)),
            Err(e) => Outcome::error("TypeError", e.to_string()),
        },
        "catalog" => catalog_case(w, input).await,
        "store-error" => store_error_case(w, input).await,
        "catalog-path" => {
            let path = opt_text(&input, "dbPath");
            let found = match opt_text(&input, "env") {
                // The port reads the variable from the process: a process of its own has it.
                Some(env) if path.is_none() => path_in_a_child(&env),
                _ => resolve_provider_model_catalog_path(path.as_deref()),
            };
            // `path.join` writes the system's separator; the cases were recorded with `/`.
            Outcome::ok(s(if cfg!(windows) {
                found.replace('\\', "/")
            } else {
                found
            }))
        }
        "profiles" => profiles_case(w, input).await,
        "service" => service_case(w, input).await,
        "written" => written_case(w, input).await,
        other => panic!("no op {other} ({name})"),
    }
}

/// Runs `f` with a log. The log is the process's: one user at a time.
pub fn with_log(f: impl FnOnce()) {
    static SERIAL: Mutex<()> = Mutex::new(());
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    logger();
    f();
}

/// A response of 200 with this text.
pub fn text_response(text: &str) -> Response {
    let reply = obj(vec![("body", s(text))]);
    Response::new(200.0, Headers::new(), reply_body(&reply))
}

pub fn run_fixture(name: &str) {
    with_log(|| replay_fixture(name));
}

fn replay_fixture(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-providers/W3-PRV5")
        .join(name);
    let mut cases = sb_replay::load_here(&path).unwrap();
    assert!(!cases.is_empty());
    for case in &mut cases {
        if let Outcome::Ok(expected) = &case.expect {
            case.expect = Outcome::Ok(canonical(expected, &case.op));
        }
    }
    let temp = TempDir::new().unwrap();
    let mut count = 0;
    let report = replay(&cases, |case| {
        count += 1;
        let work = PathBuf::from(temp.join(&format!("case-{count}")));
        let folder = folder_name(case).map_or_else(|| work.clone(), |f| work.join(f));
        std::fs::create_dir_all(&folder).unwrap();
        let (op, name, input) = (case.op.clone(), case.name.clone(), case.input.clone());
        let joined =
            std::thread::spawn(move || run(run_case(op, name, input, work, folder)).unwrap())
                .join();
        match joined {
            Ok(Outcome::Ok(value)) => Outcome::Ok(canonical(&value, &case.op)),
            Ok(thrown) => thrown,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    });
    assert!(report.failed == 0, "{}: {report}", path.display());
}
