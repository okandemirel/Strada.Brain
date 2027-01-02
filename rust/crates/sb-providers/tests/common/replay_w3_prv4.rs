//! The port's side of the cases of W3-PRV4.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;

use sb_config::config::model_selection_settings::{
    ModelPin, ModelSelectionConfig, ModelSelectionMode,
};
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTrace, ExecutionTraceSource, PhaseOutcome,
    PhaseOutcomeStatus, PhaseScore, RoutingCatalogSignal, RoutingDecision, RoutingWeights,
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ServedModel, StopReason,
    TokenUsage, ToolCall, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::providers::provider_source_registry::{
    ProviderOfficialSignal, ProviderOfficialSnapshot, ProviderSignalKind,
};
use sb_contracts::agents::providers::provider_types::{
    ProviderCatalogHealth, ProviderExecutionCandidate,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_providers::agent_core::routing::free_seats_first::{FreeSeatsFirst, Seat};
use sb_providers::agents::context_ceilings::*;
use sb_providers::agents::multi::delegation::tier_resolution::*;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::provider_manager::*;
use sb_providers::agents::providers::provider_preferences::*;
use sb_providers::agents::providers::provider_registry::ProbeProvider;
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_providers::agents::providers::selection::model_chooser::*;
use sb_providers::agents::providers::selection::model_probe::*;
use sb_providers::agents::providers::selection::model_roster::*;
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, AvailableProvider};
use sb_providers::agents::providers::selection::model_shape::ModelShapeFacts;
use sb_providers::agents::providers::selection::model_verdicts::*;
use sb_providers::agents::providers::selection::owner_limits::*;
use sb_providers::agents::providers::selection::probe_scheduler::*;
use sb_providers::agents::providers::selection::probe_seats::*;
use sb_providers::agents::providers::selection::roster_view::*;
use sb_providers::agents::providers::selection::routing_info::*;
use sb_providers::agents::providers::validate_configured_model::validate_configured_model;
use sb_providers::agents::review::codex_second_opinion::*;
use sb_replay::{Case, Outcome, replay};
use sb_sqlite::Db;
use sb_values::common::cost_model::ModelRates;

// ── Reading a case ─────────────────────────────────────────────────────────

pub fn opt<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|v| {
        !matches!(v, Value::Null)
            && v.get("$js").is_none_or(|s| {
                s.as_str()
                    .is_some_and(|s| s.to_string_lossy() != "undefined")
            })
    })
}

pub fn js(v: &Value, key: &str) -> Option<JsString> {
    opt(v, key).and_then(Value::as_str).cloned()
}

pub fn text(v: &Value, key: &str) -> String {
    js(v, key).map(|s| s.to_string_lossy()).unwrap_or_default()
}

pub fn opt_text(v: &Value, key: &str) -> Option<String> {
    js(v, key).map(|s| s.to_string_lossy())
}

pub fn num_of(v: &Value) -> f64 {
    if let Value::Number(n) = v {
        return *n;
    }
    match v
        .get("$js")
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .as_deref()
    {
        Some("Infinity") => f64::INFINITY,
        Some("-Infinity") => f64::NEG_INFINITY,
        Some("-0") => -0.0,
        _ => f64::NAN,
    }
}

pub fn opt_num(v: &Value, key: &str) -> Option<f64> {
    opt(v, key).map(num_of)
}

pub fn num(v: &Value, key: &str) -> f64 {
    opt_num(v, key).unwrap_or(f64::NAN)
}

pub fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool) == Some(true)
}

pub fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).unwrap_or_default()
}

pub fn strings(v: &Value, key: &str) -> Vec<String> {
    list(v, key)
        .iter()
        .filter_map(|v| v.as_str().map(JsString::to_string_lossy))
        .collect()
}

// ── Writing an answer ──────────────────────────────────────────────────────

/// An object of the members that are there.
pub fn object(members: Vec<(&str, Option<Value>)>) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        if let Some(value) = value {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

pub fn s(value: impl AsRef<str>) -> Value {
    Value::from(value.as_ref())
}

pub fn j(value: &JsString) -> Value {
    Value::String(value.clone())
}

pub fn n(value: f64) -> Value {
    if value.is_finite() {
        Value::from(value)
    } else {
        Value::Null
    }
}

pub fn b(value: bool) -> Value {
    Value::from(value)
}

pub fn arr(values: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(values.into_iter().collect())
}

pub fn words(values: &[String]) -> Value {
    arr(values.iter().map(s))
}

pub fn or_null(value: Option<Value>) -> Value {
    value.unwrap_or(Value::Null)
}

/// What the recorder's `tried` holds.
pub fn tried(result: Result<Option<Value>, AppError>) -> Value {
    match result {
        Ok(value) => object(vec![("ok", Some(or_null(value)))]),
        Err(error) => object(vec![("err", Some(s(error.message)))]),
    }
}

// ── The logger ─────────────────────────────────────────────────────────────

pub fn logger() -> &'static sb_log::Logger {
    static DIR: OnceLock<sb_replay::TempDir> = OnceLock::new();
    let dir = DIR.get_or_init(|| sb_replay::TempDir::new().unwrap());
    sb_log::create_logger("debug", &dir.join("replay.log")).unwrap()
}

thread_local! {
    static MARKS: Cell<usize> = const { Cell::new(0) };
}

/// Marks the ring buffer; what is logged after it is what [`since`] gives.
pub fn mark() -> String {
    let name = MARKS.with(|m| {
        m.set(m.get() + 1);
        format!("-- mark {}", m.get())
    });
    logger().info(name.as_str(), None).unwrap();
    name
}

pub fn since(mark: &str) -> Value {
    let entries = logger().ring_buffer();
    let from = entries
        .iter()
        .rposition(|e| e.message.to_string_lossy() == mark)
        .map_or(0, |i| i + 1);
    arr(entries[from..].iter().filter_map(|e| {
        let message = e.message.to_string_lossy();
        if ["Provider ready", "Provider call", "Skipping provider"]
            .iter()
            .any(|p| message.starts_with(p))
        {
            return None;
        }
        Some(object(vec![
            ("level", Some(s(e.level.name()))),
            ("message", Some(s(&message))),
            (
                "meta",
                Some(or_null(e.meta.clone().map(|mut m| {
                    m.remove("service");
                    Value::Object(m)
                }))),
            ),
        ]))
    }))
}

/// The virtual clock, moved forward to `now`.
pub fn at(now: f64) {
    let ahead = now - sb_rt::date_now();
    if ahead > 0.0 {
        sb_rt::pass_virtual_time(ahead as u64);
    }
}

pub const START: f64 = 4_000_000_000_000.0;

// ── Pure parts ─────────────────────────────────────────────────────────────

fn tier(input: &Value) -> Value {
    let price = input.get("price").unwrap();
    object(vec![
        (
            "spec",
            Some(or_null(parse_tier_spec(&text(input, "spec")).map(|spec| {
                object(vec![
                    ("provider", Some(s(spec.provider))),
                    ("model", Some(s(spec.model))),
                ])
            }))),
        ),
        (
            "never",
            Some(b(is_never_auto_selected(&text(input, "model")))),
        ),
        (
            "blended",
            Some(s(sb_js::number::number_to_string(blended_price(
                opt_num(price, "inputPricePerMillion"),
                opt_num(price, "outputPricePerMillion"),
            )))),
        ),
    ])
}

fn validate(input: &Value) -> Value {
    let result = validate_configured_model(
        &text(input, "provider"),
        &text(input, "model"),
        &strings(input, "known"),
    );
    object(vec![
        ("ok", Some(b(result.ok))),
        ("corrected", result.corrected.map(s)),
        ("reason", result.reason.map(s)),
    ])
}

fn seat_of(v: &Value) -> Seat {
    Seat {
        name: text(v, "name"),
        model: opt_text(v, "model"),
    }
}

fn split(input: &Value, splitter: &mut FreeSeatsFirst) -> Value {
    let mark = mark();
    let configured: Vec<Seat> = list(input, "configured").iter().map(seat_of).collect();
    let live: Vec<Seat> = list(input, "live").iter().map(seat_of).collect();
    let split = splitter.split(&configured, &live, Clone::clone);
    let indices = |of: &[usize]| arr(of.iter().map(|i| n(*i as f64)));
    object(vec![
        ("chosen", Some(indices(&split.chosen))),
        ("held", Some(indices(&split.held))),
        ("note", Some(or_null(split.note.map(s)))),
        ("logs", Some(since(&mark))),
    ])
}

fn ceiling(input: &Value, file: &str) -> Value {
    at(num(input, "now"));
    configure_context_ceiling_store(Some(file));
    let mark = mark();
    let (provider, model) = (text(input, "provider"), opt_text(input, "model"));
    let declared = opt_num(input, "declared");
    let observed = num(input, "observed");
    let scope = CeilingScope {
        model: model.as_deref(),
        declared_window: declared,
    };
    let result = match text(input, "step").as_str() {
        "record" => {
            record_context_ceiling(&provider, observed, Some(num(input, "now")), scope).map(n)
        }
        "answered" => {
            note_context_answered(&provider, observed, scope, None);
            None
        }
        _ => {
            let scope = CeilingScope {
                model: model.as_deref(),
                declared_window: None,
            };
            let window =
                effective_context_window(&provider, declared.unwrap_or(f64::NAN), scope, None);
            Some(object(vec![
                ("window", Some(n(window.window))),
                ("learned", window.learned.map(n)),
            ]))
        }
    };
    let stored = std::fs::read_to_string(file).unwrap_or_default();
    object(vec![
        ("result", Some(or_null(result))),
        ("stored", Some(s(stored))),
        ("read", Some(Value::Object(read_context_ceilings(file)))),
        ("logs", Some(since(&mark))),
    ])
}

// ── Preferences ────────────────────────────────────────────────────────────

fn preference(row: ChatProviderPreference) -> Value {
    object(vec![
        ("chatId", Some(s(row.chat_id))),
        ("providerName", Some(s(row.provider_name))),
        ("model", row.model.map(s)),
        ("selectionMode", Some(s(row.selection_mode.as_str()))),
        ("updatedAt", Some(n(row.updated_at))),
    ])
}

fn mode_of(mode: &str) -> ProviderSelectionMode {
    if mode == "strada-hard-pin" {
        ProviderSelectionMode::StradaHardPin
    } else {
        ProviderSelectionMode::StradaPreferenceBias
    }
}

fn preferences(input: &Value, dir: &Path) -> Value {
    at(START);
    let path = dir.join("story").join("provider-preferences.db");
    let store = ProviderPreferenceStore::new(Db::spawn().unwrap(), path.to_str().unwrap());
    store.initialize().unwrap();
    let mut results = Vec::new();
    for step in list(input, "steps") {
        at(num(step, "now"));
        let chat = text(step, "chat");
        let result = match text(step, "op").as_str() {
            "set" => store
                .set(
                    &chat,
                    &text(step, "provider"),
                    opt_text(step, "model").as_deref(),
                    opt_text(step, "mode")
                        .map_or(ProviderSelectionMode::StradaPreferenceBias, |m| mode_of(&m)),
                )
                .map(|()| None),
            "get" => store.get(&chat).map(|row| row.map(preference)),
            "recent" => store.get_most_recent(&chat).map(|row| row.map(preference)),
            "delete" => store.delete(&chat).map(|()| None),
            _ => store
                .claim_once(if chat.is_empty() { "mark" } else { &chat })
                .map(|claimed| Some(b(claimed))),
        };
        results.push(tried(result));
    }
    store.close();
    let closed = arr([
        tried(store.get("a").map(|row| row.map(preference))),
        tried(
            store
                .set("a", "x", None, ProviderSelectionMode::StradaPreferenceBias)
                .map(|()| None),
        ),
        tried(store.claim_once("m").map(|c| Some(b(c)))),
        tried(store.delete("a").map(|()| None)),
    ]);
    object(vec![
        ("results", Some(arr(results))),
        ("closed", Some(closed)),
    ])
}

fn base64(text: &str) -> Vec<u8> {
    let (mut out, mut bits, mut held) = (Vec::new(), 0u32, 0u32);
    for c in text.bytes().filter(|c| *c != b'=') {
        let six = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        held = (held << 6) | u32::from(six);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
        }
    }
    out
}

fn database(input: &Value, dir: &Path, name: &str) -> PathBuf {
    let bytes = base64(&text(input, "db"));
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn preferences_db(input: &Value, dir: &Path) -> Value {
    let path = database(input, dir, "node-preferences.db");
    let store = ProviderPreferenceStore::new(Db::spawn().unwrap(), path.to_str().unwrap());
    store.initialize().unwrap();
    let rows = ["a", "b", "c", "__strada_global_default__", "d ", ""]
        .iter()
        .map(|chat| or_null(store.get(chat).unwrap().map(preference)));
    let seen = object(vec![
        ("rows", Some(arr(rows))),
        (
            "recent",
            Some(or_null(store.get_most_recent("a").unwrap().map(preference))),
        ),
    ]);
    store.close();
    seen
}

// ── The roster ─────────────────────────────────────────────────────────────

fn row(row: &RosterRow) -> Value {
    object(vec![
        ("seat", Some(s(&row.seat))),
        ("model", Some(s(&row.model))),
        ("state", Some(s(&row.state))),
        ("failedCheck", row.failed_check.as_ref().map(s)),
        ("reason", row.reason.as_ref().map(j)),
        ("responseFormat", row.response_format.map(b)),
        ("attempts", Some(n(row.attempts))),
        ("failures", Some(n(row.failures))),
        ("firstSeenAt", Some(n(row.first_seen_at))),
        ("probedAt", row.probed_at.map(n)),
        ("nextAttemptAt", row.next_attempt_at.map(n)),
        ("goneAt", row.gone_at.map(n)),
    ])
}

fn verdict_row(row: &VerdictRow) -> Value {
    object(vec![
        ("seat", Some(s(&row.seat))),
        ("model", Some(s(&row.model))),
        ("kind", Some(s(&row.kind))),
        ("run", Some(s(&row.run))),
        ("success", Some(b(row.success))),
        ("at", Some(n(row.at))),
    ])
}

fn verdict_of(v: &Value) -> VerdictRow {
    VerdictRow {
        seat: text(v, "seat"),
        model: text(v, "model"),
        kind: text(v, "kind"),
        run: text(v, "run"),
        success: flag(v, "success"),
        at: opt_num(v, "at").unwrap_or_default(),
    }
}

fn probe_verdict(v: &Value) -> ProbeVerdict {
    let response_format = opt(v, "responseFormat").and_then(Value::as_bool);
    match text(v, "state").as_str() {
        "passed" => ProbeVerdict::Passed { response_format },
        "rejected" => ProbeVerdict::Rejected {
            failed_check: match text(v, "failedCheck").as_str() {
                "answers" => ProbeCheck::Answers,
                "tool" => ProbeCheck::Tool,
                "structured" => ProbeCheck::Structured,
                _ => ProbeCheck::Csharp,
            },
            reason: js(v, "reason").unwrap_or_default(),
            response_format,
        },
        _ => ProbeVerdict::Unmeasured {
            reason: js(v, "reason").unwrap_or_default(),
            response_format,
        },
    }
}

const ROSTER_SEATS: [&str; 4] = ["openai", "opencode", "claude", "chain(a>b)"];
const ROSTER_MODELS: [&str; 6] = [
    "gpt-5.2",
    "opencode/big-pickle",
    "big-pickle",
    "claude-sonnet-5",
    "anthropic/claude-sonnet-5",
    "z",
];

fn roster(input: &Value, dir: &Path) -> Value {
    at(START);
    let path = dir.join("roster.db");
    let store = ModelRosterStore::new(Db::spawn().unwrap(), path.to_str().unwrap()).unwrap();
    let mark = mark();
    let mut results = Vec::new();
    for step in list(input, "steps") {
        let now = num(step, "now");
        at(now);
        let (seat, model) = (text(step, "seat"), text(step, "model"));
        let done = |r: Result<(), AppError>| r.map(|()| None);
        let result = match text(step, "op").as_str() {
            "sync" => done(store.sync(&seat, &strings(step, "models"), now)),
            "start" => done(store.start_attempt(&seat, &model, now)),
            "record" => done(store.record(
                &seat,
                &model,
                &probe_verdict(step.get("verdict").unwrap()),
                now,
            )),
            "release" => done(store.release(&seat, &model)),
            "format" => done(store.set_response_format(&seat, &model, flag(step, "on"))),
            "verdict" => {
                done(store.record_verdict(&verdict_of(step.get("row").unwrap()), num(step, "keep")))
            }
            "drop" => done(store.drop_verdict(&verdict_of(step.get("row").unwrap()))),
            "verdicts" => {
                let one = flag(step, "one").then_some((seat.as_str(), model.as_str()));
                store
                    .verdicts(num(step, "since"), one)
                    .map(|rows| Some(arr(rows.iter().map(verdict_row))))
            }
            "bench" => Ok(Some(n(store
                .bench(&seat, &model, num(step, "ms"), "why", now)
                .unwrap()))),
            "strike" => store.strike(&seat, &model, "silent", now).map(|u| u.map(n)),
            "clear" => done(store.clear_strikes(&seat, &model)),
            _ => Ok(Some(object(vec![
                (
                    "row",
                    Some(or_null(store.get(&seat, &model).as_ref().map(row))),
                ),
                (
                    "until",
                    Some(or_null(
                        store.benched_until(&seat, &model, now).unwrap().map(n),
                    )),
                ),
                (
                    "attempts",
                    Some(n(store.attempts_since(now - DAY_MS).unwrap())),
                ),
            ]))),
        };
        results.push(tried(result));
    }
    let seen = object(vec![
        ("results", Some(arr(results))),
        ("list", Some(arr(store.list().iter().map(row)))),
        ("logs", Some(since(&mark))),
    ]);
    store.close();
    seen
}

fn roster_db(input: &Value, dir: &Path) -> Value {
    let now = num(input, "now");
    at(now);
    let path = database(input, dir, "node-roster.db");
    let store = ModelRosterStore::new(Db::spawn().unwrap(), path.to_str().unwrap()).unwrap();
    let benched = ROSTER_SEATS.iter().flat_map(|seat| {
        ROSTER_MODELS
            .iter()
            .map(|model| or_null(store.benched_until(seat, model, now).unwrap().map(n)))
            .collect::<Vec<_>>()
    });
    let seen = object(vec![
        ("list", Some(arr(store.list().iter().map(row)))),
        (
            "verdicts",
            Some(arr(store
                .verdicts(0.0, None)
                .unwrap()
                .iter()
                .map(verdict_row))),
        ),
        ("attempts", Some(n(store.attempts_since(0.0).unwrap()))),
        ("benched", Some(arr(benched))),
    ]);
    store.close();
    seen
}

// ── The owner's limits ─────────────────────────────────────────────────────

pub fn settings(v: &Value) -> ModelSelectionConfig {
    ModelSelectionConfig {
        mode: if text(v, "mode") == "off" {
            ModelSelectionMode::Off
        } else {
            ModelSelectionMode::Auto
        },
        pins: list(v, "pins")
            .iter()
            .map(|pin| ModelPin {
                seat: text(pin, "seat"),
                model: text(pin, "model"),
            })
            .collect(),
        exclude: strings(v, "exclude"),
        price_ceiling: opt_num(v, "priceCeiling"),
        probes_per_day: num(v, "probesPerDay"),
    }
}

pub struct Seats(pub Vec<ConfiguredSeat>);

impl ProbeSeats for Seats {
    fn list(&self) -> Vec<ConfiguredSeat> {
        self.0.clone()
    }
    fn sends_schema(&self, _: &str) -> bool {
        true
    }
    fn create(&self, _: &str, _: &str) -> Option<ProbeProvider> {
        None
    }
}

pub fn seats_of(input: &Value) -> Vec<ConfiguredSeat> {
    list(input, "seats")
        .iter()
        .map(|v| ConfiguredSeat {
            seat: text(v, "seat"),
            configured_model: text(v, "configuredModel"),
        })
        .collect()
}

pub fn price_of(input: &Value) -> PriceOf {
    let table: HashMap<String, ModelRates> = list(input, "prices")
        .iter()
        .filter_map(|entry| {
            let entry = entry.as_array()?;
            let rates = entry.get(1)?;
            rates.get("input")?;
            Some((
                entry.first()?.as_str()?.to_string_lossy(),
                ModelRates {
                    input: num(rates, "input"),
                    output: num(rates, "output"),
                },
            ))
        })
        .collect();
    Rc::new(move |_: &str, model: &str| table.get(model).copied())
}

fn ceiling_of(ceiling: Ceiling) -> Value {
    object(vec![
        ("value", Some(n(ceiling.value))),
        ("from", Some(s(ceiling.from.as_str()))),
    ])
}

fn limits(input: &Value) -> Value {
    let seats = seats_of(input);
    let price = price_of(input);
    let limits = OwnerLimits::new(OwnerLimitsDeps {
        settings: settings(input.get("settings").unwrap()),
        seats: Rc::new(Seats(seats.clone())),
        configured_specs: strings(input, "specs"),
        price: price.clone(),
    });
    let refusals = list(input, "asks").iter().map(|ask| {
        let entry = served(ask);
        or_null(
            limits
                .refusal(
                    &text(ask, "seat"),
                    &entry,
                    price("", &entry.id),
                    limits.ceiling().value,
                )
                .map(s),
        )
    });
    object(vec![
        (
            "models",
            Some(arr(limits.configured_models().into_iter().map(|c| {
                object(vec![("seat", Some(s(c.seat))), ("model", Some(s(c.model)))])
            }))),
        ),
        (
            "configured",
            Some(arr(limits
                .configured()
                .into_iter()
                .map(|(seat, models)| arr([s(seat), words(&models)])))),
        ),
        ("ceiling", Some(ceiling_of(limits.ceiling()))),
        ("refusals", Some(arr(refusals))),
        (
            "pinned",
            Some(arr(seats
                .iter()
                .map(|seat| words(&limits.pinned_models(&seat.seat))))),
        ),
    ])
}

fn served(v: &Value) -> ServedModel {
    ServedModel {
        id: text(v, "id"),
        r#type: opt_text(v, "type"),
        created_at: opt_num(v, "createdAt"),
        context_window: None,
        max_output: None,
        status: None,
    }
}

pub fn served_lists(input: &Value) -> HashMap<String, Vec<ServedModel>> {
    list(input, "served")
        .iter()
        .filter_map(|entry| {
            let entry = entry.as_array()?;
            Some((
                entry.first()?.as_str()?.to_string_lossy(),
                entry.get(1)?.as_array()?.iter().map(served).collect(),
            ))
        })
        .collect()
}

// ── The chooser ────────────────────────────────────────────────────────────

fn verdict_record(v: &Value) -> VerdictRecord {
    VerdictRecord {
        n: num(v, "n"),
        successes: num(v, "successes"),
        score: num(v, "score"),
        label: match text(v, "label").as_str() {
            "strong" => VerdictLabel::Strong,
            "good" => VerdictLabel::Good,
            "mixed" => VerdictLabel::Mixed,
            "weak" => VerdictLabel::Weak,
            _ => VerdictLabel::Unproven,
        },
    }
}

pub fn model_record(v: &Value) -> ModelRecord {
    ModelRecord {
        seat: text(v, "seat"),
        model: text(v, "model"),
        kinds: v
            .get("kinds")
            .and_then(Value::as_object)
            .map(|kinds| {
                kinds
                    .iter()
                    .map(|(k, r)| (k.to_string_lossy(), verdict_record(r)))
                    .collect()
            })
            .unwrap_or_default(),
        pooled: verdict_record(v.get("pooled").unwrap()),
    }
}

pub fn pick_of(pick: ModelPick) -> Value {
    object(vec![
        ("seat", Some(s(pick.seat))),
        ("model", Some(s(pick.model))),
        ("newcomer", Some(b(pick.newcomer))),
        ("accountListedModel", Some(b(pick.account_listed_model))),
        ("why", Some(s(pick.why))),
        ("label", pick.label.map(s)),
        ("n", pick.n.map(n)),
        ("price", pick.price.map(n)),
    ])
}

fn kind_of(kind: &str) -> WorkloadType {
    if kind == "planning" {
        WorkloadType::Planning
    } else {
        WorkloadType::Implementation
    }
}

fn chooser(input: &Value, dir: &Path, index: usize) -> Value {
    at(START);
    let seats = seats_of(input);
    let price = price_of(input);
    let path = dir.join(format!("chooser-{index}.db"));
    let store =
        Rc::new(ModelRosterStore::new(Db::spawn().unwrap(), path.to_str().unwrap()).unwrap());
    // The recorded roster is a stand-in of rows and benches: the store is brought to the same.
    for entry in list(input, "rows") {
        let (seat, model) = (text(entry, "seat"), text(entry, "model"));
        store.start_attempt(&seat, &model, START).unwrap();
        let state = text(entry, "state");
        if state != "found" {
            let verdict = object(vec![
                ("state", Some(s(&state))),
                ("failedCheck", Some(s("tool"))),
                ("reason", Some(s("r"))),
            ]);
            store
                .record(&seat, &model, &probe_verdict(&verdict), START)
                .unwrap();
        }
    }
    for key in strings(input, "benched") {
        let (seat, model) = key.split_once(':').unwrap();
        store.bench(seat, model, 1.0, "why", START).unwrap();
    }
    let lists = served_lists(input);
    let records: Vec<ModelRecord> = list(input, "records").iter().map(model_record).collect();
    let facts: HashMap<String, ModelShapeFacts> = list(input, "facts")
        .iter()
        .filter_map(|entry| {
            let entry = entry.as_array()?;
            let f = entry.get(1)?;
            Some((
                entry.first()?.as_str()?.to_string_lossy(),
                ModelShapeFacts {
                    context_window: opt_num(f, "contextWindow"),
                    supports_vision: opt(f, "supportsVision").and_then(Value::as_bool),
                    release_date: opt_text(f, "releaseDate"),
                    ..ModelShapeFacts::default()
                },
            ))
        })
        .collect();
    let down = strings(input, "down");
    let weights = input.get("weights").unwrap();
    let (capability, cost) = (num(weights, "capabilityWeight"), num(weights, "costWeight"));
    let seat_list: Rc<dyn ProbeSeats> = Rc::new(Seats(seats));
    let limits = Rc::new(OwnerLimits::new(OwnerLimitsDeps {
        settings: settings(input.get("settings").unwrap()),
        seats: seat_list.clone(),
        configured_specs: Vec::new(),
        price: price.clone(),
    }));
    let chooser = RosterChooser::new(ChooserDeps {
        limits,
        seats: seat_list,
        served: Box::new(move |seat| lists.get(seat).cloned().unwrap_or_default()),
        roster: store,
        records: Box::new(move || Ok(records.clone())),
        price,
        facts: Box::new(move |_, model| facts.get(model).cloned()),
        available: Box::new(move |seat| !down.iter().any(|d| d == seat)),
        weights: Box::new(move || RoutingWeights {
            cost_weight: cost,
            capability_weight: capability,
            speed_weight: 0.0,
            diversity_weight: 0.0,
        }),
        now: Box::new(|| START),
    });
    let mark = mark();
    let answers: Vec<Value> = list(input, "asks")
        .iter()
        .map(|ask| {
            let base = ask.get("baseline").unwrap();
            let baseline = SeatModel {
                seat: text(base, "seat"),
                model: text(base, "model"),
            };
            let refuses = opt_text(ask, "refuses");
            let request = ChoiceRequest {
                kind: kind_of(&text(ask, "kind")),
                role: if text(ask, "role") == "worker" {
                    ChoiceRole::Worker
                } else {
                    ChoiceRole::Unmeasured
                },
                baseline: baseline.clone(),
                failed: Some(strings(ask, "failed").into_iter().collect()),
                allows: refuses.map(|model| -> Allows { Rc::new(move |c| c.model != model) }),
                tier: opt_text(ask, "tier").map(|t| match t.as_str() {
                    "local" => Tier::Local,
                    "cheap" => Tier::Cheap,
                    "premium" => Tier::Premium,
                    _ => Tier::Standard,
                }),
                vision: flag(ask, "vision").then_some(true),
            };
            match text(ask, "op").as_str() {
                "choose" => or_null(chooser.choose(&request).unwrap().map(pick_of)),
                "trial" => or_null(chooser.trial(&request).unwrap().map(pick_of)),
                "stands" => {
                    let chosen = chooser.choose(&request).unwrap();
                    b(chooser.stands(chosen.as_ref(), &baseline).unwrap())
                }
                _ => {
                    let standing = chooser
                        .standing(request.kind, request.role, &baseline)
                        .unwrap();
                    object(vec![
                        ("label", Some(s(standing.label))),
                        ("n", Some(n(standing.n))),
                        (
                            "price",
                            Some(standing.price.map_or_else(|| s("unknown"), n)),
                        ),
                    ])
                }
            }
        })
        .collect();
    object(vec![
        ("answers", Some(arr(answers))),
        ("logs", Some(since(&mark))),
    ])
}

// ── The probe ──────────────────────────────────────────────────────────────

struct Scripted {
    steps: Vec<Value>,
    at: Cell<usize>,
    seen: Rc<RefCell<Vec<Value>>>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        "fake".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            tool_calling: true,
            system_prompt: true,
            ..crate_capabilities()
        }
    }

    async fn chat(
        &self,
        _system: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let options = options.unwrap_or_default();
        let last = messages.last().map(|m| match m {
            ConversationMessage::User(_) => "user",
            ConversationMessage::Assistant(_) => "assistant",
        });
        self.seen.borrow_mut().push(object(vec![
            ("messages", Some(n(messages.len() as f64))),
            ("last", last.map(s)),
            ("tools", Some(arr(tools.iter().map(|t| s(&t.name))))),
            ("maxTokens", options.max_tokens.map(n)),
            ("schema", Some(b(options.response_schema.is_some()))),
        ]));
        let step = self.steps.get(self.at.get()).cloned();
        self.at.set(self.at.get() + 1);
        let step = step.unwrap_or_else(|| {
            object(vec![
                ("kind", Some(s("reply"))),
                ("text", Some(s(""))),
                ("stop", Some(s("end_turn"))),
            ])
        });
        if text(&step, "kind") == "error" {
            return Err(AppError::new(text(&step, "message")));
        }
        Ok(ProviderResponse {
            text: js(&step, "text").unwrap_or_default(),
            tool_calls: list(&step, "calls")
                .iter()
                .map(|call| ToolCall {
                    id: text(call, "id").into(),
                    name: text(call, "name").into(),
                    input: call
                        .get("input")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default()
                        .into(),
                    provider_metadata: None,
                })
                .collect(),
            stop_reason: match text(&step, "stop").as_str() {
                "max_tokens" => StopReason::MaxTokens,
                "tool_use" => StopReason::ToolUse,
                _ => StopReason::EndTurn,
            },
            usage: Some(TokenUsage {
                input_tokens: 1.0,
                output_tokens: 1.0,
                total_tokens: 2.0,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

fn crate_capabilities() -> ProviderCapabilities {
    ProviderCapabilities::default()
}

fn verdict_members(verdict: &ProbeVerdict) -> Vec<(&'static str, Option<Value>)> {
    let mut out = vec![("state", Some(s(verdict.state())))];
    match verdict {
        ProbeVerdict::Passed { .. } => {}
        ProbeVerdict::Rejected {
            failed_check,
            reason,
            ..
        } => {
            out.push(("failedCheck", Some(s(failed_check.as_str()))));
            out.push(("reason", Some(j(reason))));
        }
        ProbeVerdict::Unmeasured { reason, .. } => out.push(("reason", Some(j(reason)))),
    }
    out.push(("responseFormat", verdict.response_format().map(b)));
    out
}

async fn probe(input: &Value) -> Value {
    at(START);
    let seen: Rc<RefCell<Vec<Value>>> = Rc::default();
    let provider = Rc::new(Scripted {
        steps: list(input, "steps").to_vec(),
        at: Cell::new(0),
        seen: seen.clone(),
    });
    let allowed = num(input, "allowed");
    let asks = Cell::new(0.0);
    let outcome = sb_rt::start(probe_model(ProbeTarget {
        seat: "openai".to_owned(),
        model: "cheap-1".to_owned(),
        provider: ProbeProvider {
            provider,
            cell: None,
        },
        sends_schema: flag(input, "sendsSchema"),
        may_call: Box::new(move |_| {
            let before = asks.get();
            asks.set(before + 1.0);
            Ok(before < allowed)
        }),
        timeout_ms: 1_000_000.0,
        signal: None,
    }))
    .await;
    let outcome = match outcome {
        Ok(outcome) => {
            let mut members = match &outcome.result {
                ProbeResult::Verdict(verdict) => verdict_members(verdict),
                ProbeResult::Stopped { response_format } => vec![
                    ("state", Some(s("stopped"))),
                    ("responseFormat", response_format.map(b)),
                ],
            };
            members.push(("calls", Some(n(outcome.calls))));
            object(members)
        }
        Err(error) => s(error.message),
    };
    let seen = seen.borrow().clone();
    object(vec![("outcome", Some(outcome)), ("seen", Some(arr(seen)))])
}

// ── The scheduler ──────────────────────────────────────────────────────────

struct Catalog(HashMap<String, Vec<ServedModel>>);

impl ServedCatalog for Catalog {
    fn get_provider_models(&self, seat: &str) -> Vec<ServedModel> {
        self.0.get(seat).cloned().unwrap_or_default()
    }
    fn on_refresh(&self, _: Rc<dyn Fn()>) -> Box<dyn Fn()> {
        Box::new(|| {})
    }
}

struct Probed {
    seats: Vec<ConfiguredSeat>,
    scripts: HashMap<String, Vec<Value>>,
    /// The recorded script of a model keeps its place from one provider to the next.
    used: RefCell<HashMap<String, Rc<Scripted>>>,
    seen: Rc<RefCell<Vec<Value>>>,
}

impl ProbeSeats for Probed {
    fn list(&self) -> Vec<ConfiguredSeat> {
        self.seats.clone()
    }
    fn sends_schema(&self, _: &str) -> bool {
        true
    }
    fn create(&self, seat: &str, model: &str) -> Option<ProbeProvider> {
        self.seen
            .borrow_mut()
            .push(object(vec![("create", Some(s(format!("{seat}:{model}"))))]));
        // Each provider of the recording starts its model's script again.
        let provider = Rc::new(Scripted {
            steps: self.scripts.get(model).cloned().unwrap_or_default(),
            at: Cell::new(0),
            seen: self.seen.clone(),
        });
        self.used
            .borrow_mut()
            .insert(model.to_owned(), provider.clone());
        Some(ProbeProvider {
            provider,
            cell: None,
        })
    }
}

pub fn record_members(record: &VerdictRecord) -> Value {
    object(vec![
        ("n", Some(n(record.n))),
        ("successes", Some(n(record.successes))),
        ("score", Some(n(record.score))),
        ("label", Some(s(record.label.as_str()))),
    ])
}

fn view_of(view: RosterView) -> Value {
    let candidates = view.candidates.iter().map(|c| {
        object(vec![
            ("seat", Some(s(&c.seat))),
            ("model", Some(s(&c.model))),
            ("state", Some(s(&c.state))),
            ("price", Some(c.price.map_or_else(|| s("unknown"), n))),
            ("reason", c.reason.as_ref().map(j)),
            ("failedCheck", c.failed_check.as_ref().map(s)),
            ("responseFormat", c.response_format.map(b)),
            ("probedAt", c.probed_at.map(n)),
            ("nextAttemptAt", c.next_attempt_at.map(n)),
            ("benchedUntil", c.benched_until.map(n)),
            ("pooled", c.pooled.as_ref().map(record_members)),
        ])
    });
    object(vec![
        ("mode", Some(s(view.mode.as_str()))),
        ("priceCeiling", Some(n(view.price_ceiling))),
        ("ceilingFrom", Some(s(view.ceiling_from.as_str()))),
        ("probesPerDay", Some(n(view.probes_per_day))),
        ("probesLastDay", Some(n(view.probes_last_day))),
        ("pins", Some(words(&view.pins))),
        (
            "seats",
            Some(arr(view.seats.iter().map(|seat| {
                object(vec![
                    ("seat", Some(s(&seat.seat))),
                    ("configuredModel", Some(s(&seat.configured_model))),
                    ("listed", Some(b(seat.listed))),
                ])
            }))),
        ),
        ("candidates", Some(arr(candidates))),
    ])
}

async fn scheduler(input: &Value) -> Value {
    at(START);
    let seen: Rc<RefCell<Vec<Value>>> = Rc::default();
    let scripts = list(input, "scripts")
        .iter()
        .filter_map(|entry| {
            let entry = entry.as_array()?;
            Some((
                entry.first()?.as_str()?.to_string_lossy(),
                entry.get(1)?.as_array()?.to_vec(),
            ))
        })
        .collect();
    let dates: HashMap<String, String> = list(input, "released")
        .iter()
        .filter_map(|entry| {
            let entry = entry.as_array()?;
            Some((
                entry.first()?.as_str()?.to_string_lossy(),
                entry.get(1)?.as_str()?.to_string_lossy(),
            ))
        })
        .collect();
    let budget = text(input, "budget");
    let roster = Rc::new(ModelRosterStore::new(Db::spawn().unwrap(), ":memory:").unwrap());
    let spent = seen.clone();
    let yes = budget == "yes";
    let mark = mark();
    let probe = ProbeScheduler::new(ProbeSchedulerDeps {
        catalog: Rc::new(Catalog(served_lists(input))),
        roster: roster.clone(),
        settings: settings(input.get("settings").unwrap()),
        seats: Rc::new(Probed {
            seats: seats_of(input),
            scripts,
            used: RefCell::default(),
            seen: seen.clone(),
        }),
        configured_specs: Vec::new(),
        price: price_of(input),
        release_date: Some(Box::new(move |_, model| dates.get(model).cloned())),
        budget: (budget != "none").then(|| -> CanSpend {
            Rc::new(move |estimate| {
                spent.borrow_mut().push(object(vec![
                    (
                        "estimate",
                        Some(s(sb_js::number::number_to_string(estimate))),
                    ),
                    ("source", Some(s("daemon"))),
                ]));
                Ok(yes)
            })
        }),
        now: Rc::new(sb_rt::date_now),
    });
    let mut views = Vec::new();
    let mut now = START;
    for later in [0.0, 1000.0, 2.0 * DAY_MS] {
        now += later;
        at(now);
        probe.run_once().await;
        views.push(view_of(probe.view().unwrap()));
    }
    let logs = since(&mark);
    let seen = seen.borrow().clone();
    let seen = object(vec![
        ("seen", Some(arr(seen))),
        ("views", Some(arr(views))),
        ("rows", Some(arr(roster.list().iter().map(row)))),
        ("logs", Some(logs)),
    ]);
    roster.close();
    seen
}

// ── /routing info ──────────────────────────────────────────────────────────

struct Named {
    active: Option<ActiveInfo>,
    available: Option<Vec<AvailableProvider>>,
}

impl SeatModels for Named {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(self.active.clone())
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self.available.clone().unwrap_or_default())
    }
}

fn phase(v: &Value) -> ExecutionPhase {
    if text(v, "phase") == "planning" {
        ExecutionPhase::Planning
    } else {
        ExecutionPhase::Executing
    }
}

fn role(v: &Value) -> ExecutionRole {
    if text(v, "role") == "planner" {
        ExecutionRole::Planner
    } else {
        ExecutionRole::Executor
    }
}

fn task(v: &Value) -> TaskClassification {
    TaskClassification {
        r#type: if v
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t.to_string_lossy() == "code-generation")
        {
            TaskType::CodeGeneration
        } else {
            TaskType::Planning
        },
        complexity: TaskComplexity::Simple,
        criticality: TaskCriticality::Low,
    }
}

fn routing(input: &Value) -> Value {
    let named = Named {
        active: opt(input, "active").map(|a| ActiveInfo {
            provider_name: opt_text(a, "providerName"),
            model: opt_text(a, "model"),
            selection_mode: opt_text(a, "selectionMode"),
        }),
        available: opt(input, "available")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .map(|e| AvailableProvider {
                        name: text(e, "name"),
                        default_model: opt_text(e, "defaultModel"),
                    })
                    .collect()
            }),
    };
    let decisions: Vec<RoutingDecision> = list(input, "decisions")
        .iter()
        .map(|d| RoutingDecision {
            provider: text(d, "provider"),
            model: opt_text(d, "model"),
            identity_key: opt_text(d, "identityKey"),
            task: task(d.get("task").unwrap()),
            reason: text(d, "reason"),
            timestamp: 1.0,
            shared: None,
            replay_signal: None,
            catalog_signal: opt(d, "catalogSignal").map(|c| RoutingCatalogSignal {
                freshness_score: num(c, "freshnessScore"),
                alignment_score: num(c, "alignmentScore"),
                stale: flag(c, "stale"),
                updated_at: None,
            }),
        })
        .collect();
    let traces: Vec<ExecutionTrace> = list(input, "executionTraces")
        .iter()
        .map(|t| ExecutionTrace {
            provider: text(t, "provider"),
            model: opt_text(t, "model"),
            phase: phase(t),
            role: role(t),
            source: ExecutionTraceSource::ToolTurnAffinity,
            reason: text(t, "reason"),
            task: task(t.get("task").unwrap()),
            timestamp: 1.0,
            model_unconfirmed: None,
            identity_key: None,
            chat_id: None,
            task_run_id: None,
        })
        .collect();
    let outcomes: Vec<PhaseOutcome> = list(input, "phaseOutcomes")
        .iter()
        .map(|o| PhaseOutcome {
            provider: text(o, "provider"),
            model: opt_text(o, "model"),
            phase: phase(o),
            role: role(o),
            source: ExecutionTraceSource::ToolTurnAffinity,
            status: PhaseOutcomeStatus::Approved,
            reason: js(o, "reason").unwrap_or_default(),
            task: task(o.get("task").unwrap()),
            timestamp: 1.0,
            model_unconfirmed: None,
            identity_key: None,
            chat_id: None,
            task_run_id: None,
            telemetry: None,
            awaits_owner: None,
        })
        .collect();
    let scores: Vec<PhaseScore> = list(input, "phaseScores")
        .iter()
        .map(|e| PhaseScore {
            provider: text(e, "provider"),
            phase: phase(e),
            role: role(e),
            score: num(e, "score"),
            sample_size: num(e, "sampleSize"),
            verifier_clean_rate: num(e, "verifierCleanRate"),
            rollback_rate: num(e, "rollbackRate"),
            avg_retry_count: num(e, "avgRetryCount"),
            avg_token_cost: num(e, "avgTokenCost"),
            repeated_failure_count: num(e, "repeatedFailureCount"),
            approved_count: num(e, "approvedCount"),
            continued_count: num(e, "continuedCount"),
            replanned_count: num(e, "replannedCount"),
            failed_count: num(e, "failedCount"),
            latest_timestamp: 1.0,
            blocked_count: 0.0,
            verifier_sample_size: 0.0,
            verdict_sample_size: 0.0,
            verdict_score: 0.0,
            repeated_world_context_count: 0.0,
            latest_reason: JsString::default(),
            identity_key: None,
        })
        .collect();
    let roster = opt(input, "roster").map(|r| RosterView {
        mode: settings(r).mode,
        price_ceiling: num(r, "priceCeiling"),
        ceiling_from: if text(r, "ceilingFrom") == "MODEL_PRICE_CEILING" {
            CeilingFrom::ModelPriceCeiling
        } else {
            CeilingFrom::ConfiguredModels
        },
        probes_per_day: 1.0,
        probes_last_day: 0.0,
        pins: strings(r, "pins"),
        seats: Vec::new(),
        candidates: list(r, "candidates")
            .iter()
            .map(|c| RosterCandidate {
                seat: text(c, "seat"),
                model: text(c, "model"),
                state: text(c, "state"),
                price: None,
                reason: None,
                failed_check: None,
                response_format: None,
                probed_at: None,
                next_attempt_at: None,
                benched_until: opt_num(c, "benchedUntil"),
                kinds: None,
                pooled: None,
            })
            .collect(),
        records: None,
    });
    let identity = text(input, "identityKey");
    let out = routing_info_text(&RoutingInfo {
        identity_key: &identity,
        seats: Some(&named),
        decisions: &decisions,
        execution_traces: &traces,
        phase_outcomes: &outcomes,
        phase_scores: &scores,
        artifacts: &[],
        roster: roster.as_ref(),
    })
    .unwrap();
    or_null(out.as_ref().map(j))
}

// ── The second opinion ─────────────────────────────────────────────────────

fn js_list(v: &Value, key: &str) -> Vec<JsString> {
    list(v, key)
        .iter()
        .filter_map(|v| v.as_str().cloned())
        .collect()
}

fn answer(input: &Value) -> Value {
    let stdout = text(input, "stdout");
    object(vec![
        ("answer", Some(s(extract_codex_answer(&stdout)))),
        ("verdict", Some(b(has_verdict(&stdout)))),
    ])
}

fn prompt(input: &Value) -> Value {
    let rows = opt(input, "rows").and_then(Value::as_array).map(|rows| {
        rows.iter()
            .map(|r| ReviewRow {
                rid: js(r, "rid").unwrap_or_default(),
                label: js(r, "label"),
                r#where: js(r, "where").unwrap_or_default(),
                text: js(r, "text").unwrap_or_default(),
                test: js(r, "test"),
            })
            .collect()
    });
    let checks = opt(input, "checks")
        .and_then(Value::as_array)
        .map(|checks| {
            checks
                .iter()
                .map(|c| ReviewCheckFile {
                    path: js(c, "path").unwrap_or_default(),
                    source: js(c, "source").unwrap_or_default(),
                })
                .collect()
        });
    j(&delivery_review_prompt(
        &DeliveryReview {
            gdd_path: js(input, "gddPath"),
            gdd_text: js(input, "gddText"),
            measurements: js_list(input, "measurements"),
            ladder: js_list(input, "ladder"),
            rows,
            checks,
            platform: opt_text(input, "platform"),
        },
        "linux",
    ))
}

fn render(input: &Value) -> Value {
    let recorded = opt(input, "opinion");
    let opinion = recorded.map(|o| SecondOpinion {
        ok: flag(o, "ok"),
        model: text(o, "model"),
        text: js(o, "text").unwrap_or_default(),
        ms: num(o, "ms"),
        error: js(o, "error"),
    });
    let gate = recorded
        .and_then(|o| opt(o, "gate"))
        .map(|g| ReviewGateSummary {
            reopened: js_list(g, "reopened"),
            added: js_list(g, "added"),
            disclosed: js_list(g, "disclosed"),
            mode: opt_text(g, "mode").map(|m| {
                if m == "shadow" {
                    GateMode::Shadow
                } else {
                    GateMode::On
                }
            }),
        });
    arr(render_second_opinion(opinion.as_ref(), gate.as_ref())
        .iter()
        .map(j))
}

// ── The manager ────────────────────────────────────────────────────────────

pub struct Default_;

#[async_trait::async_trait(?Send)]
impl IAIProvider for Default_ {
    fn name(&self) -> String {
        "chain(default)".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new("unused"))
    }
}

struct Lookup {
    lists: HashMap<String, Vec<String>>,
    official: HashMap<String, ProviderOfficialSnapshot>,
    health: HashMap<String, ProviderCatalogHealth>,
}

impl ModelCatalogLookup for Lookup {
    fn get_provider_models(&self, p: &str) -> Vec<String> {
        self.lists.get(p).cloned().unwrap_or_default()
    }
    fn get_provider_official_snapshot(&self, p: &str) -> Option<ProviderOfficialSnapshot> {
        self.official.get(p).cloned()
    }
    fn get_catalog_health(&self, p: &str) -> Option<ProviderCatalogHealth> {
        self.health.get(p).copied()
    }
    fn is_stale(&self, p: &str) -> Option<bool> {
        Some(!self.lists.contains_key(p))
    }
    fn get_fetched_at(&self, p: &str) -> Option<f64> {
        self.lists.contains_key(p).then_some(START - 5.0)
    }
}

pub fn pairs(v: &Value, key: &str) -> Vec<(String, Value)> {
    list(v, key)
        .iter()
        .filter_map(|entry| {
            let entry = entry.as_array()?;
            Some((
                entry.first()?.as_str()?.to_string_lossy(),
                entry.get(1)?.clone(),
            ))
        })
        .collect()
}

fn snapshot_of(v: &Value) -> ProviderOfficialSnapshot {
    ProviderOfficialSnapshot {
        provider: text(v, "provider"),
        last_updated: num(v, "lastUpdated"),
        source_urls: strings(v, "sourceUrls"),
        signals: list(v, "signals")
            .iter()
            .map(|sig| ProviderOfficialSignal {
                kind: ProviderSignalKind::Model,
                title: text(sig, "title"),
                value: text(sig, "value"),
                url: text(sig, "url"),
                source_label: text(sig, "sourceLabel"),
                tags: strings(sig, "tags"),
            })
            .collect(),
        feature_tags: strings(v, "featureTags"),
    }
}

fn candidate(e: &ProviderExecutionCandidate) -> Value {
    let signals = e.official_signals.as_ref().map(|signals| {
        arr(signals.iter().map(|sig| {
            object(vec![
                ("kind", Some(s(sig.kind.as_str()))),
                ("value", Some(s(&sig.value))),
                ("title", Some(s(&sig.title))),
                ("url", Some(s(&sig.url))),
                ("sourceLabel", Some(s(&sig.source_label))),
                ("tags", Some(words(&sig.tags))),
            ])
        }))
    });
    object(vec![
        ("name", Some(s(&e.name))),
        ("label", Some(s(&e.label))),
        ("defaultModel", Some(s(&e.default_model))),
        ("contextWindow", e.context_window.map(n)),
        ("thinkingSupported", e.thinking_supported.map(b)),
        (
            "specialFeatures",
            e.special_features.as_ref().map(|f| words(f)),
        ),
        ("officialSignals", signals),
        (
            "officialSourceUrls",
            e.official_source_urls.as_ref().map(|u| words(u)),
        ),
        ("catalogUpdatedAt", e.catalog_updated_at.map(n)),
        ("catalogFreshnessScore", e.catalog_freshness_score.map(n)),
        ("catalogAgeMs", e.catalog_age_ms.map(n)),
        ("catalogStale", e.catalog_stale.map(b)),
        ("officialAlignmentScore", e.official_alignment_score.map(n)),
        (
            "capabilityDriftReasons",
            e.capability_drift_reasons.as_ref().map(|r| words(r)),
        ),
    ])
}

fn manager(input: &Value, dir: &Path, index: usize) -> Value {
    at(START);
    let key = ["sk", "replay000000000000000000"].join("-");
    let official = pairs(input, "official")
        .into_iter()
        .map(|(k, v)| (k, snapshot_of(&v)))
        .collect();
    let health = pairs(input, "health")
        .into_iter()
        .map(|(k, v)| {
            (
                k,
                ProviderCatalogHealth {
                    refresh_interval_ms: num(&v, "refreshIntervalMs"),
                    stale: flag(&v, "stale"),
                    snapshot_age_ms: opt_num(&v, "snapshotAgeMs"),
                },
            )
        })
        .collect();
    let lists = pairs(input, "listed")
        .into_iter()
        .map(|(k, v)| {
            let models = v
                .as_array()
                .unwrap_or_default()
                .iter()
                .filter_map(|m| m.as_str().map(JsString::to_string_lossy))
                .collect();
            (k, models)
        })
        .collect();
    let registry = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    for name in strings(input, "failing") {
        registry.record_failure(&name, "503 down");
    }
    let overrides = opt(input, "overrides").and_then(Value::as_object).map(|o| {
        o.iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy(),
                    v.as_str()
                        .map(JsString::to_string_lossy)
                        .unwrap_or_default(),
                )
            })
            .collect()
    });
    let deps = ProviderDeps {
        env: Default::default(),
        ..ProviderDeps::default()
    };
    let built = ProviderManager::new(
        ProviderManagerOptions {
            default_provider: Rc::new(Default_),
            credentials: strings(input, "keyed")
                .into_iter()
                .map(|name| {
                    (
                        name,
                        ProviderCredential {
                            api_key: Some(key.clone()),
                            ..ProviderCredential::default()
                        },
                    )
                })
                .collect(),
            model_overrides: overrides,
            preferences_db_path: Some(
                dir.join(format!("manager-{index}"))
                    .to_str()
                    .unwrap()
                    .to_owned(),
            ),
            default_provider_order: strings(input, "order"),
            ollama_base_url: None,
            base_url_overrides: None,
            provider_response_timeout_ms: None,
            chain_is_exhaustive: flag(input, "strict"),
        },
        ProviderManagerDeps {
            db: Db::spawn().unwrap(),
            providers: deps,
            health: registry,
        },
    )
    .unwrap();
    built.set_ollama_verified(flag(input, "ollama"));
    built.set_model_catalog(Some(Rc::new(Lookup {
        lists,
        official,
        health,
    })));
    let steps = list(input, "steps").iter().map(|step| {
        at(num(step, "now"));
        let mark = mark();
        let result = manager_step(&built, step);
        object(vec![("result", Some(result)), ("logs", Some(since(&mark)))])
    });
    let steps: Vec<Value> = steps.collect();
    built.shutdown();
    arr(steps)
}

fn manager_step(built: &ProviderManager, step: &Value) -> Value {
    let (chat, name) = (text(step, "chat"), text(step, "name"));
    let model = opt_text(step, "model");
    let model = model.as_deref();
    let order = strings(step, "order");
    let named = |p: Option<Rc<dyn IAIProvider>>| Some(or_null(p.map(|p| s(p.name()))));
    let decision =
        |d: sb_contracts::agent_core::routing::routing_types::ProviderRoutingDecision| {
            object(vec![
                ("provider", Some(s(d.provider))),
                ("model", Some(s(d.model))),
                ("reason", Some(s(d.reason))),
                ("timestamp", Some(n(d.timestamp))),
                ("assignmentVersion", Some(n(d.assignment_version))),
                (
                    "catalog",
                    Some(object(vec![
                        ("stale", Some(b(d.catalog.stale))),
                        ("degraded", Some(b(d.catalog.degraded))),
                        ("freshnessScore", Some(n(d.catalog.freshness_score))),
                        ("alignmentScore", Some(n(d.catalog.alignment_score))),
                        ("updatedAt", d.catalog.updated_at.map(n)),
                    ])),
                ),
            ])
        };
    let capabilities = |c: ProviderCapabilities| {
        object(vec![
            ("maxTokens", Some(n(c.max_tokens))),
            ("streaming", Some(b(c.streaming))),
            ("structuredStreaming", Some(b(c.structured_streaming))),
            ("toolCalling", Some(b(c.tool_calling))),
            ("vision", Some(b(c.vision))),
            ("systemPrompt", Some(b(c.system_prompt))),
            ("contextWindow", c.context_window.map(n)),
            ("thinkingSupported", c.thinking_supported.map(b)),
            (
                "specialFeatures",
                c.special_features.as_ref().map(|f| words(f)),
            ),
        ])
    };
    let result: Result<Option<Value>, AppError> = match text(step, "op").as_str() {
        "set" => built
            .set_preference(
                &chat,
                &name,
                model,
                opt_text(step, "mode").map(|m| mode_of(&m)),
            )
            .map(|()| None),
        "clear" => built.clear_preference(&chat).map(|()| None),
        "provider" => built.get_provider(&chat).map(|p| named(Some(p))),
        "active" => built.get_active_info(&chat).map(|i| {
            Some(object(vec![
                ("providerName", Some(s(i.provider_name))),
                ("model", Some(s(i.model))),
                ("isDefault", Some(b(i.is_default))),
                ("selectionMode", Some(s(i.selection_mode.as_str()))),
                ("executionPolicyNote", Some(s(i.execution_policy_note))),
                ("healthStatus", i.health_status.map(|h| s(h.as_str()))),
                ("healthError", i.health_error.as_ref().map(j)),
            ]))
        }),
        "available" => Ok(Some(arr(built.list_available().iter().map(candidate)))),
        "candidates" => built
            .list_execution_candidates(Some(&chat))
            .map(|c| Some(arr(c.iter().map(candidate)))),
        "routable" => Ok(Some(arr(built.list_routable().iter().map(|e| s(&e.name))))),
        "snapshot" => built.get_catalog_snapshot(Some(&chat)).map(|snap| {
            Some(object(vec![
                ("generatedAt", Some(n(snap.generated_at))),
                ("assignmentVersion", Some(n(snap.assignment_version))),
                ("stale", Some(b(snap.stale))),
                ("degraded", Some(b(snap.degraded))),
                (
                    "health",
                    Some(object(vec![
                        ("stale", Some(b(snap.health.stale))),
                        ("degraded", Some(b(snap.health.degraded))),
                        ("freshnessScore", Some(n(snap.health.freshness_score))),
                        ("alignmentScore", Some(n(snap.health.alignment_score))),
                        ("updatedAt", snap.health.updated_at.map(n)),
                    ])),
                ),
                ("activeProvider", snap.active_provider.map(s)),
                ("activeModel", snap.active_model.map(s)),
                (
                    "providers",
                    Some(arr(snap.providers.iter().map(|e| {
                        object(vec![
                            ("name", Some(s(&e.name))),
                            ("label", Some(s(&e.label))),
                            ("defaultModel", Some(s(&e.default_model))),
                            ("model", Some(s(&e.model))),
                            ("active", Some(b(e.active))),
                            ("catalogUpdatedAt", e.catalog_updated_at.map(n)),
                            ("catalogFreshnessScore", e.catalog_freshness_score.map(n)),
                            ("catalogAgeMs", e.catalog_age_ms.map(n)),
                            ("catalogStale", e.catalog_stale.map(b)),
                            ("officialAlignmentScore", e.official_alignment_score.map(n)),
                            (
                                "capabilityDriftReasons",
                                Some(words(&e.capability_drift_reasons)),
                            ),
                        ])
                    }))),
                ),
            ]))
        }),
        "metadata" => built
            .get_routing_metadata(&name, model, Some(&chat))
            .map(|d| Some(decision(d))),
        "byName" => Ok(named(built.get_provider_by_name(&name, model))),
        "primary" => Ok(named(built.get_primary_provider_by_name(&name, model))),
        "ordered" => Ok(named(
            built.build_resilient_provider_with_order(&order, model),
        )),
        "picked" => {
            let pick = ModelPick {
                seat: name.clone(),
                model: model.unwrap_or("picked").to_owned(),
                newcomer: true,
                account_listed_model: true,
                why: "w".to_owned(),
                ..ModelPick::default()
            };
            let baseline = SeatModel {
                seat: order
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "openai".to_owned()),
                model: "base".to_owned(),
            };
            let passed = flag(step, "passed").then_some(order.as_slice());
            Ok(named(built.build_picked_provider(&pick, &baseline, passed)))
        }
        "allows" => Ok(Some(b(built.allows_provider(&name)))),
        "isAvailable" => Ok(Some(b(built.is_available(&name)))),
        "vision" => Ok(Some(or_null(built.get_vision_provider().map(|v| {
            arr([s(v.provider.name()), s(v.name), or_null(v.model.map(s))])
        })))),
        "describe" => Ok(Some(arr(built.describe_available().into_iter().map(|d| {
            object(vec![
                ("name", Some(s(d.name))),
                ("label", Some(s(d.label))),
                ("defaultModel", Some(s(d.default_model))),
                (
                    "capabilities",
                    Some(or_null(d.capabilities.map(capabilities))),
                ),
                (
                    "officialSnapshot",
                    Some(or_null(d.official_snapshot.as_ref().map(snapshot_value))),
                ),
            ])
        })))),
        "freshness" => Ok(Some(or_null(built.get_model_catalog_freshness(&name).map(
            |f| {
                object(vec![
                    ("stale", Some(b(f.stale))),
                    ("fetchedAt", f.fetched_at.map(n)),
                ])
            },
        )))),
        _ => Ok(Some(or_null(
            built
                .get_provider_capabilities(&name, model)
                .map(capabilities),
        ))),
    };
    tried(result)
}

// ── Running ────────────────────────────────────────────────────────────────

pub fn run_fixture(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-providers/W3-PRV4")
        .join(name);
    // The log buffer is the process's: one fixture at a time.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    logger();
    std::thread::spawn(move || {
        let mut cases = sb_replay::load(&path).unwrap();
        assert!(!cases.is_empty());
        // What the recorder took from the logger or the steps is held in the input: move it
        // beside the expected value.
        for case in &mut cases {
            expect_of(case);
        }
        let temp = sb_replay::TempDir::new().unwrap();
        let dir = PathBuf::from(temp.join(""));
        let ceilings = temp.join("ceilings.json");
        let splitter = Rc::new(RefCell::new(FreeSeatsFirst::new("replay")));
        let mut answers = Vec::new();
        for (i, case) in cases.iter().enumerate() {
            let input = case.input.clone();
            let (dir, ceilings) = (dir.clone(), ceilings.clone());
            let op = case.op.clone();
            let splitter = splitter.clone();
            let answer = sb_rt::run(async move {
                sb_rt::use_virtual_time();
                match op.as_str() {
                    "tier" => tier(&input),
                    "validate" => validate(&input),
                    "split" => split(&input, &mut splitter.borrow_mut()),
                    "ceiling" => ceiling(&input, &ceilings),
                    "preferences" => preferences(&input, &dir),
                    "preferences-db" => preferences_db(&input, &dir),
                    "roster" => roster(&input, &dir),
                    "roster-db" => roster_db(&input, &dir),
                    "limits" => limits(&input),
                    "chooser" => chooser(&input, &dir, i),
                    "probe" => probe(&input).await,
                    "scheduler" => scheduler(&input).await,
                    "routing" => routing(&input),
                    "answer" => answer(&input),
                    "prompt" => prompt(&input),
                    "render" => render(&input),
                    "manager" => manager(&input, &dir, i),
                    other => panic!("unknown op {other}"),
                }
            })
            .unwrap();
            answers.push(Outcome::Ok(answer));
        }
        let mut answers = answers.into_iter();
        let report = replay(&cases, |_| answers.next().unwrap());
        assert!(report.failed == 0, "{report}");
    })
    .join()
    .unwrap();
}

/// Of a described provider the port's descriptor holds these.
fn described(step: &Value, result: &Value) -> Value {
    let Some(entries) = result.get("ok").and_then(Value::as_array) else {
        return result.clone();
    };
    if text(step, "op") != "describe" {
        return result.clone();
    }
    let kept = entries.iter().map(|entry| {
        object(
            [
                "name",
                "label",
                "defaultModel",
                "capabilities",
                "officialSnapshot",
            ]
            .map(|key| (key, entry.get(key).cloned()))
            .to_vec(),
        )
    });
    object(vec![("ok", Some(arr(kept)))])
}

fn snapshot_value(snapshot: &ProviderOfficialSnapshot) -> Value {
    object(vec![
        ("provider", Some(s(&snapshot.provider))),
        ("lastUpdated", Some(n(snapshot.last_updated))),
        ("sourceUrls", Some(words(&snapshot.source_urls))),
        (
            "signals",
            Some(arr(snapshot.signals.iter().map(|sig| {
                object(vec![
                    ("kind", Some(s(sig.kind.as_str()))),
                    ("value", Some(s(&sig.value))),
                    ("title", Some(s(&sig.title))),
                    ("url", Some(s(&sig.url))),
                    ("sourceLabel", Some(s(&sig.source_label))),
                    ("tags", Some(words(&sig.tags))),
                ])
            }))),
        ),
        ("featureTags", Some(words(&snapshot.feature_tags))),
    ])
}

/// The cases whose steps carry their own results: the expected value is made from them.
fn expect_of(case: &mut Case) {
    let Outcome::Ok(recorded) = &case.expect else {
        return;
    };
    let steps = list(&case.input, "steps");
    case.expect = match case.op.as_str() {
        "preferences" => Outcome::Ok(object(vec![
            (
                "results",
                Some(arr(steps
                    .iter()
                    .map(|st| st.get("result").unwrap().clone()))),
            ),
            ("closed", recorded.get("closed").cloned()),
        ])),
        "roster" => Outcome::Ok(object(vec![
            (
                "results",
                Some(arr(steps
                    .iter()
                    .map(|st| st.get("result").unwrap().clone()))),
            ),
            ("list", recorded.get("list").cloned()),
            ("logs", recorded.get("logs").cloned()),
        ])),
        "manager" => Outcome::Ok(arr(steps.iter().map(|st| {
            object(vec![
                ("result", st.get("result").map(|r| described(st, r))),
                ("logs", st.get("logs").cloned()),
            ])
        }))),
        _ => return,
    };
}
