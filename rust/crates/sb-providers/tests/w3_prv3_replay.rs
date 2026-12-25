//! Cases recorded from the original (`rust/fixtures/sb-providers/W3-PRV3/record.ts`), run on
//! the port: the failover chain and the health registry on a clock that only moves when
//! nothing else can, and the pure parts beside them.
// The dates and times rewritten here are ASCII.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use common::chain::{logger, logs};
use sb_config::config::model_selection_settings::ModelPin;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTraceSource, PhaseOutcome, PhaseOutcomeStatus,
    PhaseOutcomeTelemetry, TaskClassification, TaskComplexity, TaskCriticality, TaskType,
    VerifierDecision,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, StopReason,
    StreamCallback, TokenUsage, ToolCall, ToolDefinition, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::common::fetch_with_retry::BackoffInfo;
use sb_contracts::types::index::ImageSource;
use sb_contracts::{AppError, ErrorClass};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_providers::agents::providers::dynamic_behavioral_profiles::*;
use sb_providers::agents::providers::fallback_chain::*;
use sb_providers::agents::providers::provider_behavioral_profiles::*;
use sb_providers::agents::providers::provider_health::*;
use sb_providers::agents::providers::provider_identity::*;
use sb_providers::agents::providers::selection::chain_model_failure::*;
use sb_providers::agents::providers::selection::conversation_hold::*;
use sb_providers::agents::providers::selection::model_facts::ModelFacts;
use sb_providers::agents::providers::selection::model_pins::*;
use sb_providers::agents::providers::selection::model_verdicts::{VerdictLabel, VerdictRecord};
use sb_providers::agents::providers::selection::seat_price::*;
use sb_providers::agents::providers::selection::trial_policy::*;
use sb_replay::{Case, Outcome, replay};
use sb_rt::{AbortController, AbortReason, AbortSignal, Task, date_now, set_timeout, sleep};

/// The recorder's `START`.
const RECORDED_START: f64 = 1_800_000_000_000.0;

// ── Reading a case ─────────────────────────────────────────────────────────

fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key)
}

fn text(v: &Value, key: &str) -> String {
    field(v, key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn opt_text(v: &Value, key: &str) -> Option<String> {
    field(v, key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

fn number_of(v: &Value) -> f64 {
    match v {
        Value::Number(n) => *n,
        other => match other.get("$js").and_then(Value::as_str) {
            Some(s) if s.to_string_lossy() == "NaN" => f64::NAN,
            Some(s) if s.to_string_lossy() == "Infinity" => f64::INFINITY,
            _ => f64::NAN,
        },
    }
}

fn number(v: &Value, key: &str) -> f64 {
    field(v, key).map_or(f64::NAN, number_of)
}

fn flag(v: &Value, key: &str) -> bool {
    field(v, key).and_then(Value::as_bool) == Some(true)
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    field(v, key).and_then(Value::as_array).unwrap_or_default()
}

fn string_of(v: &Value) -> String {
    v.as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

// ── Building a result ──────────────────────────────────────────────────────

fn obj(fields: Vec<(&str, Value)>) -> Value {
    let mut out = Object::new();
    for (key, value) in fields {
        out.insert(key, value);
    }
    Value::Object(out)
}

fn s(text: impl AsRef<str>) -> Value {
    Value::from(text.as_ref())
}

fn n(x: f64) -> Value {
    if x.is_finite() {
        // `JSON.stringify` writes -0 as 0.
        Value::Number(if x == 0.0 { 0.0 } else { x })
    } else {
        Value::Null
    }
}

fn opt(v: Option<Value>) -> Value {
    v.unwrap_or(Value::Null)
}

/// An absolute time of this run, as the recording's clock would have said it.
fn shifted(x: f64, start: f64) -> f64 {
    if (x - start).abs() < 3e10 {
        x - start + RECORDED_START
    } else {
        x
    }
}

/// The ISO dates a message states, moved with the clock.
fn shift_dates(text: &str, start: f64) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let dated = rest.get(..24).filter(|head| {
            head.starts_with("20") && head.ends_with('Z') && head.as_bytes()[10] == b'T'
        });
        if let Some(head) = dated {
            let t = shifted(sb_js::date::parse(head), start);
            out.push_str(&sb_js::date::to_iso_string(t).unwrap());
            rest = &rest[24..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

fn shift_text(text: &str, start: f64) -> String {
    let text = shift_dates(text, start);
    let mut out = String::new();
    let mut digits = String::new();
    let flush = |digits: &mut String, out: &mut String| {
        if digits.len() == 13 {
            let x = shifted(digits.parse().unwrap(), start);
            out.push_str(&sb_js::number::number_to_string(x));
        } else {
            out.push_str(digits);
        }
        digits.clear();
    };
    for c in text.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            flush(&mut digits, &mut out);
            out.push(c);
        }
    }
    flush(&mut digits, &mut out);
    out
}

fn shift(v: &Value, start: f64) -> Value {
    match v {
        Value::Number(x) => n(shifted(*x, start)),
        Value::String(text) => s(shift_text(&text.to_string_lossy(), start)),
        Value::Array(items) => Value::Array(items.iter().map(|v| shift(v, start)).collect()),
        Value::Object(object) => {
            let mut out = Object::new();
            // As `JSON.stringify`: an `undefined` member is not there.
            for (key, value) in object.iter().filter(|(_, v)| **v != Value::Undefined) {
                out.insert(key.clone(), shift(value, start));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn log_lines() -> Value {
    Value::Array(
        logs()
            .into_iter()
            .map(|line| {
                let meta = if line.meta.is_empty() {
                    Value::Null
                } else {
                    let mut meta = json::parse(&line.meta).unwrap();
                    // The file is in a temporary folder.
                    if let Value::Object(object) = &mut meta
                        && object.get("path").is_some()
                    {
                        object.insert("path", "<file>");
                    }
                    meta
                };
                obj(vec![
                    ("level", s(line.level)),
                    ("message", s(&line.message)),
                    ("meta", meta),
                ])
            })
            .collect(),
    )
}

/// Marks where the running case's lines begin, as `world` does for a test.
fn mark_logs(i: usize) {
    sb_log::get_logger()
        .unwrap()
        .info(format!("-- test case {i}"), None)
        .unwrap();
}

fn entries(health: &ProviderHealthRegistry) -> Value {
    Value::Array(
        health
            .get_all_entries()
            .into_iter()
            .map(|(name, entry)| Value::Array(vec![s(name), entry.0]))
            .collect(),
    )
}

// ── Failures ───────────────────────────────────────────────────────────────

fn error_of(f: &Value) -> AppError {
    let message = text(f, "message");
    if field(f, "retryAfterMs").is_some() {
        return AppError {
            name: "QuotaExhaustedError".to_owned(),
            class: Some(ErrorClass::QuotaExhausted {
                retry_after_ms: number(f, "retryAfterMs"),
            }),
            ..AppError::new(message)
        };
    }
    let mut error = AppError::new(message);
    if field(f, "status").is_some() {
        error.class = Some(ErrorClass::ApiStatus(number(f, "status")));
    }
    error
}

// ── The chain ──────────────────────────────────────────────────────────────

struct Member {
    spec: Value,
    start: f64,
    at: Cell<usize>,
    calls: Rc<RefCell<Vec<Value>>>,
}

impl Member {
    async fn run(
        &self,
        stream: bool,
        system: &JsString,
        on_chunk: Option<StreamCallback>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.calls.borrow_mut().push(obj(vec![
            ("t", n(date_now() - self.start)),
            ("name", s(text(&self.spec, "name"))),
            ("stream", Value::Bool(stream)),
            ("system", s(system.to_string_lossy())),
        ]));
        let acts = list(&self.spec, "acts");
        let at = self.at.get();
        self.at.set(at + 1);
        let mut act = acts[at.min(acts.len() - 1)].clone();
        loop {
            match text(&act, "do").as_str() {
                "answer" => {
                    let calls = field(&act, "toolCalls").map_or(0.0, number_of) as usize;
                    let usage = field(&act, "usage").and_then(Value::as_array).map(|u| {
                        let (input, output) = (number_of(&u[0]), number_of(&u[1]));
                        TokenUsage {
                            input_tokens: input,
                            output_tokens: output,
                            total_tokens: input + output,
                            ..TokenUsage::default()
                        }
                    });
                    return Ok(ProviderResponse {
                        text: JsString::from(text(&act, "text").as_str()),
                        tool_calls: (0..calls)
                            .map(|i| ToolCall {
                                id: format!("t{i}"),
                                name: "n".to_owned(),
                                input: Object::new(),
                                provider_metadata: None,
                            })
                            .collect(),
                        stop_reason: StopReason::EndTurn,
                        usage,
                        served_by: None,
                        meta: None,
                        auxiliary_usage: None,
                    });
                }
                "fail" => return Err(error_of(&act)),
                "hang" => {
                    let never: Task<()> = Task::pending();
                    never.await;
                    unreachable!()
                }
                "after" => sleep(number(&act, "ms")).await,
                "backoff" => {
                    if let Some(on_backoff) =
                        options.as_ref().and_then(|o| o.hooks.on_backoff.as_ref())
                    {
                        on_backoff(BackoffInfo {
                            status: number(&act, "status"),
                            delay_ms: number(&act, "ms"),
                            rate_limit: None,
                        });
                    }
                    sleep(number(&act, "ms")).await;
                }
                "chunks" => {
                    if let Some(on_chunk) = &on_chunk {
                        for chunk in list(&act, "chunks") {
                            on_chunk(JsString::from(string_of(chunk).as_str()));
                        }
                    }
                }
                other => panic!("no act {other}"),
            }
            act = field(&act, "then").unwrap().clone();
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Member {
    fn name(&self) -> String {
        text(&self.spec, "name")
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 100.0,
            streaming: flag(&self.spec, "streaming"),
            tool_calling: true,
            vision: flag(&self.spec, "vision"),
            system_prompt: true,
            thinking_supported: flag(&self.spec, "thinking").then_some(true),
            first_response_timeout_ms: field(&self.spec, "budget").map(number_of),
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.run(false, system_prompt, None, options).await
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        flag(&self.spec, "streaming").then_some(self as Rc<dyn IStreamingProvider>)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Member {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.run(true, system_prompt, Some(on_chunk), options).await
    }
}

fn usage_json(usage: Option<&TokenUsage>) -> Value {
    opt(usage.map(|u| {
        obj(vec![
            ("inputTokens", n(u.input_tokens)),
            ("outputTokens", n(u.output_tokens)),
            ("totalTokens", n(u.total_tokens)),
        ])
    }))
}

fn messages(image: bool) -> Vec<ConversationMessage> {
    let content = if image {
        UserContent::Blocks(vec![
            MessageContent::Text {
                text: JsString::from("see"),
            },
            MessageContent::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".to_owned(),
                    data: "AA==".to_owned(),
                },
            },
        ])
    } else {
        UserContent::Text(JsString::from("hi"))
    };
    vec![ConversationMessage::User(UserMessage { content })]
}

async fn chain_case(input: Value, start: f64) -> Value {
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), HashMap::new());
    let failures_before = ProviderHealthRegistry::failures_since(0.0);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let providers: Vec<Rc<dyn IAIProvider>> = list(&input, "members")
        .iter()
        .map(|spec| {
            Rc::new(Member {
                spec: spec.clone(),
                start,
                at: Cell::new(0),
                calls: calls.clone(),
            }) as Rc<dyn IAIProvider>
        })
        .collect();
    let notices = Rc::new(RefCell::new(Vec::new()));
    let notice = |kind: &'static str| -> ModelNotice {
        let notices = notices.clone();
        Rc::new(move |p: &str, m: &str| {
            notices
                .borrow_mut()
                .push(Value::Array(vec![s(kind), s(p), s(m)]));
        })
    };
    let chain = FallbackChainProvider::new(
        providers,
        FallbackChainOptions {
            attempt_timeout_ms: Some(number(&input, "timeout")),
            attempt_meta: list(&input, "meta")
                .iter()
                .map(|m| ChainAttemptMeta {
                    provider: text(m, "provider"),
                    model: text(m, "model"),
                    newcomer: field(m, "newcomer").and_then(Value::as_bool),
                })
                .collect(),
            on_model_unresponsive: Some(notice("unresponsive")),
            on_model_responsive: Some(notice("responsive")),
            on_member_failure: Some(notice("failure")),
        },
        &health,
    )
    .unwrap();
    let name = chain.name();
    let chain = Rc::new(chain);
    let mut results = Vec::new();
    // A call that was left behind can still hand over a chunk; the recorder's array took it.
    let mut heard: Vec<(usize, Rc<RefCell<Vec<Value>>>)> = Vec::new();
    for call in list(&input, "calls") {
        // A timer of 0 would take a millisecond; the recorder moves its clock directly.
        if number(call, "advance") > 0.0 {
            sleep(number(call, "advance")).await;
        }
        let external = Rc::new(AbortController::new());
        let stall = Rc::new(AbortController::new());
        for (key, controller) in [("cancelAt", &external), ("stallAt", &stall)] {
            if field(call, key).is_some() {
                let controller = controller.clone();
                set_timeout(number(call, key), move || {
                    controller.abort(AbortReason::Aborted);
                });
            }
        }
        let options = ProviderCallOptions {
            external_signal: Some(external.signal().clone()),
            signal: Some(AbortSignal::any(&[
                external.signal().clone(),
                stall.signal().clone(),
            ])),
            ..ProviderCallOptions::default()
        };
        let chunks = Rc::new(RefCell::new(Vec::new()));
        let asked = messages(flag(call, "image"));
        let task = {
            let chain = chain.clone();
            let chunks = chunks.clone();
            let stream = flag(call, "stream");
            sb_rt::start(async move {
                let system = JsString::from("s");
                if stream {
                    let on_chunk: StreamCallback = Rc::new(move |c: JsString| {
                        chunks.borrow_mut().push(s(c.to_string_lossy()));
                    });
                    chain
                        .chat_stream(&system, asked, Vec::new(), on_chunk, Some(options))
                        .await
                } else {
                    chain.chat(&system, asked, Vec::new(), Some(options)).await
                }
            })
        };
        // A call nothing can move ends the case, as in the recorder.
        let deadline: Task<()> = Task::pending();
        let expire = deadline.clone();
        let timer = set_timeout(2_000_000_000.0, move || expire.settle(()));
        let done = {
            let watched: Task<()> = Task::pending();
            let (task, finished) = (task.clone(), watched.clone());
            sb_rt::start(async move {
                let _ = task.await;
                finished.settle(());
            });
            sb_rt::race(vec![watched, deadline]).await.index == 0
        };
        timer.clear();
        let t = date_now() - start;
        if !done {
            results.push(obj(vec![("stuck", Value::Bool(true))]));
            break;
        }
        results.push(match task.peek().unwrap() {
            Ok(response) => obj(vec![
                ("t", n(t)),
                (
                    "ok",
                    obj(vec![
                        ("text", s(response.text.to_string_lossy())),
                        (
                            "servedBy",
                            opt(response.served_by.as_ref().map(|by| {
                                let mut out = Object::new();
                                out.insert("provider", by.provider.as_str());
                                if let Some(model) = &by.model {
                                    out.insert("model", model.as_str());
                                }
                                Value::Object(out)
                            })),
                        ),
                        ("auxiliary", usage_json(response.auxiliary_usage.as_ref())),
                    ]),
                ),
                ("chunks", {
                    heard.push((results.len(), chunks.clone()));
                    Value::Null
                }),
            ]),
            Err(error) => obj(vec![
                ("t", n(t)),
                (
                    "err",
                    obj(vec![
                        ("name", s(&error.name)),
                        ("message", s(&error.message)),
                        (
                            "spend",
                            usage_json(error.spend.as_ref().and_then(|c| c.usage.as_ref())),
                        ),
                    ]),
                ),
            ]),
        });
    }
    for (at, chunks) in heard {
        if let Value::Object(result) = &mut results[at] {
            result.insert("chunks", Value::Array(chunks.borrow().clone()));
        }
    }
    obj(vec![
        ("name", s(name)),
        ("results", Value::Array(results)),
        ("calls", Value::Array(calls.borrow().clone())),
        ("notices", Value::Array(notices.borrow().clone())),
        ("health", entries(&health)),
        (
            "failures",
            n((ProviderHealthRegistry::failures_since(0.0) - failures_before) as f64),
        ),
        ("logs", log_lines()),
    ])
}

// ── The health registry ────────────────────────────────────────────────────

async fn health_case(input: Value, start: f64, path: &Path) -> Value {
    let env: HashMap<String, String> = field(&input, "env")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.to_string_lossy(), string_of(v)))
                .collect()
        })
        .unwrap_or_default();
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), env);
    let benches = Rc::new(RefCell::new(Vec::new()));
    let heard = benches.clone();
    let _stop = health.on_credential_bench(Rc::new(move |event: &CredentialBenchEvent| {
        let mut out = Object::new();
        out.insert("provider", event.provider.as_str());
        out.insert("reason", Value::String(event.reason.clone()));
        out.insert("benchedForMs", event.benched_for_ms);
        if let Some(next) = &event.continuing_on {
            out.insert("continuingOn", opt(next.as_ref().map(s)));
        }
        heard.borrow_mut().push(Value::Object(out));
        Ok(())
    }));
    if let Some(stored) = opt_text(&input, "stored") {
        std::fs::write(path, stored).unwrap();
    } else {
        let _ = std::fs::remove_file(path);
    }
    health.load(&path.to_string_lossy());
    let mut results = Vec::new();
    for o in list(&input, "ops") {
        let seat = text(o, "seat");
        let error = text(o, "error");
        let names = |key| -> Vec<String> { list(o, key).iter().map(string_of).collect() };
        let result = match text(o, "op").as_str() {
            "success" => {
                health.record_success(&seat, SuccessKind::Real);
                Value::Null
            }
            "probe" => {
                health.record_success(&seat, SuccessKind::Probe);
                Value::Null
            }
            "failure" => {
                health.record_failure(&seat, &error);
                Value::Null
            }
            "overloaded" => {
                health.record_overloaded(&seat, &error);
                Value::Null
            }
            "overloadedShort" => {
                health.record_overloaded_short(&seat, &error);
                Value::Null
            }
            "credential" => {
                let next = field(o, "next").map(|v| v.as_str().map(JsString::to_string_lossy));
                match health.record_credential_rejected(&seat, &error, next) {
                    Ok(()) => Value::Null,
                    Err(e) => obj(vec![("threw", s(e.message))]),
                }
            }
            "quota" => {
                health.record_quota_exhausted(&seat, &error);
                Value::Null
            }
            "quotaShort" => {
                health.record_quota_exhausted_short(&seat, &error);
                Value::Null
            }
            "freeTier" => {
                health.record_free_tier_exhausted(&seat, &error);
                Value::Null
            }
            "hardStop" => {
                health.record_quota_hard_stop(&seat, number(o, "ms"), &error);
                Value::Null
            }
            "disableThinking" => {
                health.disable_thinking(&seat);
                Value::Null
            }
            "enableThinking" => {
                health.enable_thinking(&seat);
                Value::Null
            }
            "thinking" => Value::Bool(health.is_thinking_disabled(&seat)),
            "thinkingSuccess" => Value::Bool(health.record_thinking_success(&seat)),
            "resetThinking" => {
                health.reset_thinking_success_counter(&seat);
                Value::Null
            }
            "available" => Value::Bool(health.is_available(&seat)),
            "status" => s(health.get_status(&seat).as_str()),
            "entry" => opt(health.get_entry(&seat).map(|e| e.0)),
            "episodes" => n(health.get_down_episodes(&seat)),
            "allUnavailable" => Value::Bool(health.are_all_unavailable()),
            "recovering" => Value::Bool(health.is_recovering(&seat)),
            "wait" => {
                let given = field(o, "names").map(|_| names("names"));
                opt(health
                    .suggest_recovery_wait_ms(date_now(), given.as_deref())
                    .map(n))
            }
            "unavailable" => match health.unavailable_providers() {
                Ok(names) => Value::Array(names.iter().map(s).collect()),
                Err(e) => obj(vec![("threw", s(e.message))]),
            },
            "successor" => opt(health.live_successor(&names("chain"), &seat).map(s)),
            "identities" => {
                // `new Map`: a repeated name keeps its place and takes the last value.
                let mut identities: Vec<(String, String)> = Vec::new();
                for pair in list(o, "identities") {
                    let pair = pair.as_array().unwrap();
                    let (name, identity) = (string_of(&pair[0]), string_of(&pair[1]));
                    match identities.iter_mut().find(|(have, _)| *have == name) {
                        Some(have) => have.1 = identity,
                        None => identities.push((name, identity)),
                    }
                }
                Value::Array(
                    health
                        .reconcile_seat_identities(&identities)
                        .iter()
                        .map(s)
                        .collect(),
                )
            }
            "clear" => {
                health.clear_provider_state(&seat);
                Value::Null
            }
            "advance" => {
                sleep(number(o, "ms")).await;
                Value::Null
            }
            other => panic!("no op {other}"),
        };
        results.push(result);
    }
    let file = std::fs::read_to_string(path).ok().map(s);
    obj(vec![
        ("results", Value::Array(results)),
        ("health", entries(&health)),
        ("file", opt(file)),
        ("benches", Value::Array(benches.borrow().clone())),
        (
            "failures",
            n(ProviderHealthRegistry::failures_since(start + 1000.0) as f64),
        ),
        ("logs", log_lines()),
    ])
}

// ── The pure parts ─────────────────────────────────────────────────────────

fn profile_json(p: &BehavioralProfile) -> Value {
    let mut scores = Object::new();
    for (dim, score) in p.scores() {
        scores.insert(dim.as_str(), n(score));
    }
    obj(vec![
        ("providerId", s(p.provider_id.to_string_lossy())),
        ("scores", Value::Object(scores)),
        (
            "bestWorkloads",
            Value::Array(p.best_workloads.iter().map(s).collect()),
        ),
        ("updatedAt", n(p.updated_at)),
    ])
}

fn dims_json(dims: &[(BehavioralDimension, f64)]) -> Value {
    let mut out = Object::new();
    for (dim, x) in dims {
        out.insert(dim.as_str(), n(*x));
    }
    Value::Object(out)
}

struct Persisted {
    rows: Vec<ProfileAccumulatorRow>,
    saved: RefCell<Vec<Value>>,
}

fn row_json(row: &ProfileAccumulatorRow) -> Value {
    obj(vec![
        ("key", s(&row.key)),
        ("dimension", s(&row.dimension)),
        ("ema", n(row.ema)),
        ("samples", n(row.samples)),
        ("updatedAt", n(row.updated_at)),
        ("observations", opt(row.observations.map(n))),
    ])
}

impl ProfilePersist for Persisted {
    fn load(&self) -> Task<Result<Vec<ProfileAccumulatorRow>, AppError>> {
        let task = Task::pending();
        task.settle(Ok(self.rows.clone()));
        task
    }

    fn save(&self, rows: Vec<ProfileAccumulatorRow>) -> Task<Result<(), AppError>> {
        self.saved
            .borrow_mut()
            .push(Value::Array(rows.iter().map(row_json).collect()));
        let task = Task::pending();
        task.settle(Ok(()));
        task
    }
}

fn outcome_of(o: &Value) -> PhaseOutcome {
    let task = field(o, "task").unwrap();
    let telemetry = field(o, "telemetry").map(|t| PhaseOutcomeTelemetry {
        verifier_decision: opt_text(t, "verifierDecision")
            .and_then(|d| VerifierDecision::parse(&d)),
        phase_verdict: None,
        phase_verdict_score: field(t, "phaseVerdictScore").map(number_of),
        retry_count: field(t, "retryCount").map(number_of),
        rollback_depth: field(t, "rollbackDepth").map(number_of),
        failure_fingerprint: None,
        project_world_fingerprint: None,
        input_tokens: None,
        output_tokens: None,
    });
    PhaseOutcome {
        provider: text(o, "provider"),
        model: opt_text(o, "model"),
        model_unconfirmed: None,
        role: ExecutionRole::parse(&text(o, "role")).unwrap(),
        phase: ExecutionPhase::parse(&text(o, "phase")).unwrap(),
        source: ExecutionTraceSource::parse(&text(o, "source")).unwrap(),
        status: PhaseOutcomeStatus::parse(&text(o, "status")).unwrap(),
        reason: JsString::from("r"),
        task: TaskClassification {
            r#type: TaskType::parse(&text(task, "type")).unwrap(),
            complexity: TaskComplexity::parse(&text(task, "complexity")).unwrap(),
            criticality: TaskCriticality::parse(&text(task, "criticality")).unwrap(),
        },
        timestamp: number(o, "timestamp"),
        identity_key: None,
        chat_id: None,
        task_run_id: None,
        telemetry,
        awaits_owner: None,
    }
}

async fn dynamic_case(input: Value) -> Value {
    let rows = list(&input, "rows")
        .iter()
        .map(|r| ProfileAccumulatorRow {
            key: text(r, "key"),
            dimension: text(r, "dimension"),
            ema: number(r, "ema"),
            samples: number(r, "samples"),
            updated_at: number(r, "updatedAt"),
            observations: field(r, "observations").map(number_of),
        })
        .collect();
    let persist = Rc::new(Persisted {
        rows,
        saved: RefCell::default(),
    });
    let store = DynamicBehavioralProfileStore::new(Some(persist.clone()));
    store.initialize().await;
    for o in list(&input, "outcomes") {
        store.ingest(&outcome_of(o));
    }
    store.flush().await;
    store.flush().await;
    let live: Option<HashMap<String, HashSet<String>>> =
        field(&input, "live").and_then(Value::as_object).map(|o| {
            o.iter()
                .map(|(k, v)| {
                    let models = v.as_array().unwrap().iter().map(string_of).collect();
                    (k.to_string_lossy(), models)
                })
                .collect()
        });
    let snapshots = store
        .get_all_snapshots()
        .iter()
        .map(|snap| {
            let mut out = Object::new();
            out.insert("key", snap.key.as_str());
            out.insert("provider", snap.provider.as_str());
            if let Some(model) = &snap.model {
                out.insert("model", model.as_str());
            }
            out.insert("scores", dims_json(&snap.scores));
            out.insert("confidence", dims_json(&snap.confidence));
            out.insert("observationCount", n(snap.observation_count));
            out.insert("updatedAt", n(snap.updated_at));
            Value::Object(out)
        })
        .collect();
    let rankings = WORKLOAD_TYPES
        .iter()
        .map(|w| {
            Value::Array(
                store
                    .rank_models_for_workload(*w, live.as_ref())
                    .iter()
                    .map(|r| {
                        let mut out = Object::new();
                        out.insert("provider", r.provider.as_str());
                        if let Some(model) = &r.model {
                            out.insert("model", model.as_str());
                        }
                        out.insert("key", r.key.as_str());
                        out.insert("score", n(r.score));
                        out.insert("confidence", n(r.confidence));
                        out.insert("drift", n(r.drift));
                        out.insert("observationCount", n(r.observation_count));
                        Value::Object(out)
                    })
                    .collect(),
            )
        })
        .collect();
    let blended = ["claude", "novel", "nobody", "DeepSeek"]
        .iter()
        .map(|p| {
            opt(store
                .get_blended_profile(p, None)
                .as_ref()
                .map(profile_json))
        })
        .collect();
    obj(vec![
        ("saved", Value::Array(persist.saved.borrow().clone())),
        ("snapshots", Value::Array(snapshots)),
        ("rankings", Value::Array(rankings)),
        ("blended", Value::Array(blended)),
    ])
}

fn newcomer_json(failure: &NewcomerFailure) -> Value {
    match failure {
        NewcomerFailure::Bench {
            ms,
            reason,
            refresh_list,
        } => {
            let mut out = Object::new();
            out.insert("kind", "bench");
            out.insert("ms", n(*ms));
            out.insert("reason", reason.as_str());
            if *refresh_list {
                out.insert("refreshList", true);
            }
            Value::Object(out)
        }
        NewcomerFailure::Strike { reason } => {
            obj(vec![("kind", s("strike")), ("reason", s(reason))])
        }
    }
}

fn classify_case(input: &Value, start: f64) -> Result<Value, AppError> {
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), HashMap::new());
    let error = error_of(input);
    let mismatched = Cell::new(0.0);
    record_classified_failure(
        &health,
        "seat",
        &error,
        &error.message,
        flag(input, "single"),
        || {
            mismatched.set(mismatched.get() + 1.0);
            Ok(())
        },
    )?;
    Ok(obj(vec![
        (
            "fatal",
            Value::Bool(is_non_retryable_request_error(&error)?),
        ),
        ("credential", Value::Bool(is_credential_rejection(&error)?)),
        ("newcomer", newcomer_json(&newcomer_failure(&error)?)),
        (
            "entry",
            opt(health.get_entry("seat").map(|e| shift(&e.0, start))),
        ),
        ("mismatched", n(mismatched.get())),
    ]))
}

/// What the cases of one run share, as the recording process did.
#[derive(Default)]
struct Shared {
    trials: TrialCounter,
}

fn pure_case(case: &Case, shared: &Shared, start: f64) -> Result<Value, AppError> {
    let input = &case.input;
    Ok(match case.op.as_str() {
        "classify" => classify_case(input, start)?,
        "cooling" => {
            let names: Vec<String> = list(input, "names").iter().map(string_of).collect();
            let table = field(input, "table").unwrap();
            // The recorded times are on the recording's clock.
            s(describe_cooling_chain(
                &names,
                |name| table.get(name).cloned(),
                RECORDED_START,
            )?)
        }
        "name" => {
            let name = text(input, "name");
            obj(vec![
                ("chain", Value::Bool(is_chain_name(Some(&name)))),
                (
                    "canonical",
                    opt(canonicalize_provider_name(Some(&name)).map(s)),
                ),
                ("key", s(provider_record_key(&name))),
                (
                    "baseline",
                    opt(get_baseline_profile(&name).as_ref().map(profile_json)),
                ),
            ])
        }
        "bare" => {
            let model = opt_text(input, "model");
            s(to_bare_model_id(model.as_deref()))
        }
        "price" => {
            let (seat, model) = (text(input, "seat"), text(input, "model"));
            if let Some(url) = opt_text(input, "url") {
                record_seat_endpoint(&seat, &url);
            }
            let price_of = |row: &Value, key: &str| field(row, key).map(number_of);
            let feed = list(input, "feed");
            let facts = |provider: &str, asked: &str| -> Option<ModelFacts> {
                let row = feed
                    .iter()
                    .filter_map(Value::as_array)
                    .find(|f| string_of(&f[0]) == provider && string_of(&f[1]) == asked)?;
                Some(ModelFacts {
                    input_price_per_million: price_of(&row[2], "inputPricePerMillion"),
                    output_price_per_million: price_of(&row[2], "outputPricePerMillion"),
                    ..ModelFacts::default()
                })
            };
            // `new Map`: the last row of a name wins.
            let rows = list(input, "declared");
            let declared = |id: &str| -> Option<DeclaredRow> {
                let row = rows
                    .iter()
                    .filter_map(Value::as_array)
                    .rfind(|d| string_of(&d[0]) == id)?;
                Some(DeclaredRow {
                    provider: text(&row[1], "provider"),
                    input_price_per_million: price_of(&row[1], "inputPricePerMillion"),
                    output_price_per_million: price_of(&row[1], "outputPricePerMillion"),
                })
            };
            let price = seat_price(&seat, &model, &facts, &declared);
            obj(vec![
                ("feed", s(feed_provider_for_seat(&seat))),
                (
                    "price",
                    opt(price.map(|p| obj(vec![("input", n(p.input)), ("output", n(p.output))]))),
                ),
            ])
        }
        "due" => Value::Bool(
            shared
                .trials
                .due(WorkloadType::parse(&text(input, "kind")).unwrap()),
        ),
        "still" => {
            let verdicts = field(input, "verdicts").map(|v| VerdictRecord {
                n: number(v, "n"),
                successes: 0.0,
                score: number(v, "score"),
                label: match text(v, "label").as_str() {
                    "unproven" => VerdictLabel::Unproven,
                    "mixed" => VerdictLabel::Mixed,
                    "weak" => VerdictLabel::Weak,
                    "good" => VerdictLabel::Good,
                    _ => VerdictLabel::Strong,
                },
            });
            Value::Bool(still_on_trial(verdicts.as_ref(), number(input, "bar")))
        }
        "order" => {
            let side = |key| {
                let v = field(input, key).unwrap();
                TrialEntry {
                    n: number(v, "n"),
                    release_date: opt_text(v, "releaseDate"),
                }
            };
            n(by_trial_order(&side("a"), &side("b")))
        }
        "pin" => {
            let pins = list(input, "pins")
                .iter()
                .map(|p| ModelPin {
                    seat: text(p, "seat"),
                    model: text(p, "model"),
                })
                .collect();
            let remove = install_model_pins(Rc::new(pins));
            let requested = opt_text(input, "requested");
            let pinned = pin_for(&text(input, "seat"), requested.as_deref());
            remove();
            opt(pinned.map(s))
        }
        "hold" => hold_case(input),
        other => panic!("no op {other}"),
    })
}

struct Pick(String);

impl Picked for Pick {
    fn seat_model(&self) -> (&str, &str) {
        ("s", &self.0)
    }
}

impl Clone for Pick {
    fn clone(&self) -> Self {
        Pick(self.0.clone())
    }
}

fn hold_case(input: &Value) -> Value {
    let now = Rc::new(Cell::new(0.0));
    let clock = now.clone();
    let holds: ConversationHolds<Pick> = ConversationHolds::new(Box::new(move || clock.get()));
    Value::Array(
        list(input, "ops")
            .iter()
            .map(|o| {
                now.set(now.get() + number(o, "advance"));
                let key = text(o, "key");
                let picked = opt_text(o, "pick");
                let model = picked.clone().unwrap_or_else(|| "x".to_owned());
                match text(o, "op").as_str() {
                    "failed" => {
                        holds.failed(&key, "s", &model);
                        Value::Null
                    }
                    "failedHere" => Value::Bool(holds.failed_here(&key, "s", &model)),
                    _ => {
                        let seen = RefCell::new(Value::Null);
                        let chosen = holds.choose(
                            &key,
                            &text(o, "signature"),
                            &format!("s\u{0}{}", text(o, "baseline")),
                            |failed| {
                                let mut failed: Vec<&String> = failed.iter().collect();
                                failed.sort();
                                *seen.borrow_mut() =
                                    Value::Array(failed.into_iter().map(s).collect());
                                Ok::<_, AppError>(picked.clone().map(Pick))
                            },
                            |_| Ok(flag(o, "stands")),
                        );
                        obj(vec![
                            ("chosen", opt(chosen.unwrap().map(|p| s(p.0)))),
                            ("failed", seen.into_inner()),
                        ])
                    }
                }
            })
            .collect(),
    )
}

fn run_fixture(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-providers/W3-PRV3")
        .join(name);
    logger();
    // One thread for all cases, as the recording was one process; a runtime for each, so that
    // what a case leaves unfinished is dropped with it.
    std::thread::spawn(move || {
        let mut cases = sb_replay::load(&path).unwrap();
        if let Ok(only) = std::env::var("ONLY") {
            cases.retain(|c| c.name.starts_with(&only));
        }
        assert!(!cases.is_empty());
        let shared = Rc::new(Shared::default());
        let temp = sb_replay::TempDir::new().unwrap();
        let mut answers = Vec::new();
        for (i, recorded) in cases.iter().enumerate() {
            let case = Case {
                name: recorded.name.clone(),
                op: recorded.op.clone(),
                input: recorded.input.clone(),
                expect: recorded.expect.clone(),
            };
            let shared = shared.clone();
            let file = PathBuf::from(temp.join(&format!("health-{i}.json")));
            let answer = if case.op == "health" || case.op == "chain" {
                // The log of failures belongs to the thread, and holds 500; the recorder
                // cleared or counted it per case.
                let (input, op) = (case.input, case.op);
                std::thread::spawn(move || {
                    sb_rt::run(async move {
                        sb_rt::use_virtual_time();
                        let start = date_now();
                        mark_logs(i);
                        let out = if op == "chain" {
                            chain_case(input, start).await
                        } else {
                            health_case(input, start, &file).await
                        };
                        Outcome::Ok(shift(&out, start))
                    })
                    .unwrap()
                })
                .join()
                .unwrap()
            } else {
                sb_rt::run(async move {
                    sb_rt::use_virtual_time();
                    let start = date_now();
                    mark_logs(i);
                    let input = case.input.clone();
                    match case.op.as_str() {
                        "dynamic" => Outcome::Ok(dynamic_case(input).await),
                        _ => match pure_case(&case, &shared, start) {
                            Ok(value) => Outcome::Ok(value),
                            Err(error) => Outcome::error(error.name, error.message),
                        },
                    }
                })
                .unwrap()
            };
            answers.push(answer);
        }
        let mut answers = answers.into_iter();
        let report = replay(&cases, |_| answers.next().unwrap());
        assert!(report.failed == 0, "{report}");
    })
    .join()
    .unwrap();
}

#[test]
fn the_recorded_cases_replay_equal() {
    run_fixture("cases.json");
}
