//! Runs one recorded case of `values.json` against the port.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, to_number};

use sb_values::agents::autonomy::terminal_key::{self as key, TERMINAL_KEYS, TerminalKey};
use sb_values::agents::autonomy::terminal_outcome as outcome;
use sb_values::agents::resilience_messages::{MessageKey, get_resilience_message, renderings_of};
use sb_values::agents::{
    context, leaked_reasoning, multi, orchestrator_runtime_utils as runtime,
    orchestrator_supervisor_routing as routing, orchestrator_text_utils as text_utils,
};
use sb_values::campaign::negation_scope::{Governed, negation_before};
use sb_values::campaign::{campaign_planner as planner, producer_evidence, scope_types};
use sb_values::channels::channel_spec as channel;
use sb_values::common::constants::{self, SupportedChannelType};
use sb_values::common::errors::{
    AppError, ProviderError, Rejection, ValidationError, emit_unhandled_rejection,
    setup_global_error_handlers,
};
use sb_values::common::token_estimator::{TokenBuckets, estimate_text_tokens};
use sb_values::common::{
    attachment_placeholders, cost_model as cost, launcher_guidance as launcher,
    setup_contract as setup,
};
use sb_values::dashboard::workspace_routes::detect_language;
use sb_values::supervisor::supervisor_feedback::detect_supervisor_feedback_language;
use sb_values::tasks::interruption;
use sb_values::utils::error_messages::{self, Thrown};

fn arg(value: &Value, i: usize) -> Value {
    value
        .as_array()
        .and_then(|args| args.get(i))
        .cloned()
        .unwrap_or(Value::Undefined)
}

fn undefined(value: &Value) -> bool {
    matches!(value, Value::Undefined)
        || value
            .get("$js")
            .and_then(Value::as_str)
            .is_some_and(|s| *s == "undefined")
}

/// A value of the fixture with its `$js` objects turned back into what they stand for.
fn plain(value: &Value) -> Value {
    if value.get("$js").is_some() {
        return if undefined(value) {
            Value::Undefined
        } else {
            Value::Number(to_number(value))
        };
    }
    match value {
        Value::Array(items) => Value::Array(items.iter().map(plain).collect()),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(k, v)| (k.clone(), plain(v)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

/// A string argument; `None` for `undefined` and `null`.
fn opt_js(value: &Value) -> Option<JsString> {
    value.as_str().cloned()
}

fn js(value: &Value) -> JsString {
    opt_js(value).unwrap()
}

fn utf8(value: &Value) -> String {
    js(value).to_string_lossy()
}

fn opt_utf8(value: &Value) -> Option<String> {
    value.as_str().map(JsString::to_string_lossy)
}

/// An optional number: `None` for `undefined`.
fn opt_number(value: &Value) -> Option<f64> {
    (!undefined(value)).then(|| to_number(value))
}

fn obj<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(entries.into_iter().collect::<Object>())
}

fn list<T: Into<Value>>(items: impl IntoIterator<Item = T>) -> Value {
    Value::Array(items.into_iter().map(Into::into).collect())
}

fn words(items: &[&str]) -> Value {
    list(items.iter().copied())
}

fn keys(items: &[TerminalKey]) -> Value {
    list(items.iter().map(|k| k.as_str()))
}

fn terminal(value: &Value) -> TerminalKey {
    TerminalKey::parse(&utf8(value)).unwrap()
}

fn message_key(value: &Value) -> MessageKey {
    let name = utf8(value);
    MessageKey::ALL
        .into_iter()
        .find(|k| k.as_str() == name)
        .unwrap()
}

fn constants_value() -> Value {
    let f = constants::FILE_LIMITS;
    let s = constants::SESSION_CONFIG;
    let r = constants::DEFAULT_RATE_LIMITS;
    let l = constants::LEARNING_DEFAULTS;
    let presets: Object = constants::EMBEDDING_PRESETS
        .iter()
        .map(|(name, p)| {
            let preset = obj([
                ("supported", p.supported.into()),
                ("model", p.model.into()),
                ("dimensions", p.dimensions.into()),
                ("maxBatchSize", p.max_batch_size.into()),
                ("maxInputTokens", p.max_input_tokens.into()),
                (
                    "supportedDimensions",
                    list(p.supported_dimensions.iter().copied()),
                ),
                ("label", p.label.into()),
            ]);
            (JsString::from(*name), preset)
        })
        .collect();
    let channels = |c: &[SupportedChannelType]| list(c.iter().map(|c| c.as_str()));
    let labels: Object = [
        SupportedChannelType::Web,
        SupportedChannelType::Cli,
        SupportedChannelType::Telegram,
        SupportedChannelType::Discord,
        SupportedChannelType::Slack,
        SupportedChannelType::Teams,
    ]
    .into_iter()
    .map(|c| {
        (
            JsString::from(c.as_str()),
            Value::from(channel::channel_label(c)),
        )
    })
    .collect();
    let rates = |input: f64, output: f64| obj([("input", input.into()), ("output", output.into())]);
    let costs: Object = cost::provider_costs()
        .into_iter()
        .map(|(name, r)| (JsString::from(name), rates(r.input, r.output)))
        .collect();
    obj([
        (
            "FILE_LIMITS",
            obj([
                ("MAX_FILE_SIZE", f.max_file_size.into()),
                ("MAX_LINES", f.max_lines.into()),
                ("DEFAULT_LINES", f.default_lines.into()),
                ("MAX_WRITE_SIZE", f.max_write_size.into()),
            ]),
        ),
        (
            "SESSION_CONFIG",
            obj([
                ("MAX_SESSIONS", s.max_sessions.into()),
                ("DEFAULT_TIMEOUT_MS", s.default_timeout_ms.into()),
                ("MAX_MESSAGES", s.max_messages.into()),
                ("CLEANUP_INTERVAL_MS", s.cleanup_interval_ms.into()),
            ]),
        ),
        (
            "SESSION_CLEANUP_INTERVAL_MS",
            constants::SESSION_CLEANUP_INTERVAL_MS.into(),
        ),
        (
            "DEFAULT_RATE_LIMITS",
            obj([
                ("messagesPerMinute", r.messages_per_minute.into()),
                ("messagesPerHour", r.messages_per_hour.into()),
                ("tokensPerDay", r.tokens_per_day.into()),
                ("dailyBudgetUsd", r.daily_budget_usd.into()),
                ("monthlyBudgetUsd", r.monthly_budget_usd.into()),
            ]),
        ),
        ("EMBEDDING_PRESETS", Value::Object(presets)),
        (
            "LEARNING_DEFAULTS",
            obj([
                ("enabled", l.enabled.into()),
                ("batchSize", l.batch_size.into()),
                ("detectionIntervalMs", l.detection_interval_ms.into()),
                ("evolutionIntervalMs", l.evolution_interval_ms.into()),
                (
                    "minConfidenceForCreation",
                    l.min_confidence_for_creation.into(),
                ),
                ("maxInstincts", l.max_instincts.into()),
            ]),
        ),
        ("WRITE_OPERATIONS", words(&constants::WRITE_OPERATIONS)),
        (
            "CHANNEL_DEFAULTS",
            obj([
                (
                    "DEFAULT_TYPE",
                    constants::CHANNEL_DEFAULTS.default_type.as_str().into(),
                ),
                (
                    "SUPPORTED_TYPES",
                    channels(&constants::CHANNEL_DEFAULTS.supported_types),
                ),
            ]),
        ),
        ("CHANNEL_LABELS", Value::Object(labels)),
        ("PROVIDER_COSTS", Value::Object(costs)),
        (
            "DEFAULT_COST",
            rates(cost::DEFAULT_COST.input, cost::DEFAULT_COST.output),
        ),
        ("TERMINAL_KEYS", keys(&TERMINAL_KEYS)),
        ("RED_TERMINALS", keys(&key::RED_TERMINALS)),
        ("OUTAGE_TERMINALS", keys(&key::OUTAGE_TERMINALS)),
        (
            "FAILED_TERMINAL_KEYS",
            words(&outcome::FAILED_TERMINAL_KEYS),
        ),
        (
            "LEASE_SIDECAR_FILES",
            words(multi::workspace_lease_sidecar_files::LEASE_SIDECAR_FILES),
        ),
        (
            "FILE_ATTACHMENT_PLACEHOLDERS",
            words(attachment_placeholders::FILE_ATTACHMENT_PLACEHOLDERS),
        ),
        (
            "STRADA_WORK_DIVISION",
            context::strada_work_division::STRADA_WORK_DIVISION.into(),
        ),
        ("SETUP_QUERY_PARAM", setup::SETUP_QUERY_PARAM.into()),
        (
            "SETUP_BOOTSTRAP_STATES",
            words(&setup::SETUP_BOOTSTRAP_STATES),
        ),
        (
            "POST_SETUP_BOOTSTRAP_LANGUAGES",
            words(&setup::POST_SETUP_BOOTSTRAP_LANGUAGES),
        ),
        (
            "SYSTEM_INTERRUPTION_MARKER",
            interruption::SYSTEM_INTERRUPTION_MARKER.into(),
        ),
        (
            "SHUTDOWN_ABORT_REASON",
            interruption::SHUTDOWN_ABORT_REASON.into(),
        ),
        (
            "SUPERSEDED_BY_RETRY",
            interruption::SUPERSEDED_BY_RETRY.into(),
        ),
        (
            "OTHER_TREE_NOTE_PREFIX",
            sb_values::agents::autonomy::constants::OTHER_TREE_NOTE_PREFIX.into(),
        ),
        (
            "MAX_SESSIONS_PER_RUN",
            producer_evidence::MAX_SESSIONS_PER_RUN.into(),
        ),
        ("ACCEPTANCE_DIR", scope_types::ACCEPTANCE_DIR.into()),
        ("GDD_AUDIT_FULL_CHARS", planner::GDD_AUDIT_FULL_CHARS.into()),
        (
            "GDD_BRIEF_CHUNK_CHARS",
            planner::GDD_BRIEF_CHUNK_CHARS.into(),
        ),
        ("GDD_BRIEF_MAX_CHUNKS", planner::GDD_BRIEF_MAX_CHUNKS.into()),
    ])
}

/// The `[message, meta]` of every line warned since the last call.
struct Warnings {
    seen: usize,
}

impl Warnings {
    fn new() -> Self {
        Self {
            seen: sb_log::get_log_ring_buffer().len(),
        }
    }

    fn take(self) -> Value {
        list(
            sb_log::get_log_ring_buffer()
                .into_iter()
                .skip(self.seen)
                .map(|entry| {
                    list([
                        Value::String(entry.message),
                        entry.meta.map_or(Value::Undefined, Value::Object),
                    ])
                }),
        )
    }
}

fn logged(call: impl FnOnce() -> Value) -> Value {
    let before = Warnings::new();
    let value = call();
    obj([("value", value), ("warned", before.take())])
}

fn result<T>(made: Result<T, sb_js::JsError>, value: impl FnOnce(T) -> Value) -> Outcome {
    match made {
        Ok(made) => Outcome::ok(value(made)),
        Err(error) => error.into(),
    }
}

fn status(value: &Value) -> Option<outcome::RunStatus> {
    opt_utf8(value).map(|s| match s.as_str() {
        "completed" => outcome::RunStatus::Completed,
        "failed" => outcome::RunStatus::Failed,
        "blocked" => outcome::RunStatus::Blocked,
        other => panic!("status {other}"),
    })
}

fn leaked(value: leaked_reasoning::LeakedReasoning) -> Value {
    obj([
        ("text", Value::String(value.text)),
        ("reasoningOnly", value.reasoning_only.into()),
    ])
}

fn serialized(error: &mut AppError) -> [(&'static str, Value); 3] {
    error.timestamp = 1_700_000_000_123.0;
    let mut json: Object = error.to_json().as_object().unwrap().clone();
    let stack = json.remove("stack").unwrap();
    [
        ("json", Value::Object(json)),
        ("header", stack),
        ("message", Value::String(error.message.clone())),
    ]
}

fn context_of(value: &Value) -> Option<Object> {
    value.as_object().cloned()
}

fn app_error(args: &Value) -> Outcome {
    let code = opt_utf8(&arg(args, 1));
    let mut error = AppError::new(
        js(&arg(args, 0)),
        code.as_deref(),
        opt_number(&arg(args, 2)),
        context_of(&arg(args, 3)),
        arg(args, 4).as_bool(),
    );
    Outcome::ok(obj(serialized(&mut error)))
}

fn validation_error(args: &Value) -> Outcome {
    let fields = context_of(&arg(args, 1));
    let mut error = ValidationError::new(
        js(&arg(args, 0)),
        fields.as_ref(),
        context_of(&arg(args, 2)),
    );
    let [a, b, c] = serialized(&mut error.base);
    let fields = error.field_errors.map_or(Value::Null, |fields| {
        list(
            fields
                .into_iter()
                .map(|(name, value)| list([Value::String(name), value])),
        )
    });
    Outcome::ok(obj([a, b, c, ("fields", fields)]))
}

fn provider_error(args: &Value) -> Outcome {
    let code = opt_utf8(&arg(args, 2));
    let context = context_of(&arg(args, 3));
    let mut error = ProviderError::new(
        js(&arg(args, 0)),
        js(&arg(args, 1)),
        code.as_deref(),
        context.as_ref(),
    );
    Outcome::ok(obj(serialized(&mut error.base)))
}

fn rejection(args: &Value) -> Outcome {
    let name = utf8(&arg(args, 0));
    let reason = plain(&arg(args, 1));
    let text = |key: &str| reason.get(key).and_then(Value::as_str).cloned();
    let error = if reason.as_object().is_some() {
        Rejection {
            name: text("name").unwrap_or_else(|| "Error".into()),
            message: text("message").unwrap_or_default(),
            stack: text("stack"),
        }
    } else {
        // `new Error(String(reason))`: the stack is its first line and Node's frames.
        let message = JsString::from(
            sb_js::template_string(&reason, &mut sb_js::DepthGuard::new(10)).unwrap(),
        );
        let mut stack = JsString::from("Error: ");
        stack.push(&message);
        Rejection {
            name: "Error".into(),
            message,
            stack: Some(stack),
        }
    };
    let printed = Rc::new(RefCell::new(Vec::new()));
    let handed = Rc::new(RefCell::new(Vec::new()));
    let (lines, errors) = (printed.clone(), handed.clone());
    let remove = setup_global_error_handlers(
        Rc::new(move |line: &JsString| lines.borrow_mut().push(Value::String(line.clone()))),
        Some(Rc::new(move |e: &Rejection| {
            errors.borrow_mut().push(Value::String(e.message.clone()));
        })),
    );
    assert!(emit_unhandled_rejection(&error), "{name}");
    remove();
    let removed = !emit_unhandled_rejection(&error);
    Outcome::ok(obj([
        ("printed", Value::Array(printed.borrow().clone())),
        ("handed", Value::Array(handed.borrow().clone())),
        ("removed", removed.into()),
    ]))
}

fn rates_value(r: cost::ResolvedCostRates, provider: &str, model_priced: bool) -> Value {
    // A rate the original reads as `undefined` is NaN here, and is absent from its object.
    let mut out = Object::new();
    if !r.input.is_nan() {
        out.insert("input", r.input);
    }
    if !r.output.is_nan() {
        out.insert("output", r.output);
    }
    assert!(
        !(model_priced && out.len() < 2),
        "a model price without rates for {provider}"
    );
    out.insert("source", r.source.as_str());
    Value::Object(out)
}

/// What recorded cases keep between them.
#[derive(Default)]
pub struct State {
    uninstall: Option<Box<dyn Fn()>>,
}

fn cost_case(op: &str, input: &Value, state: &mut State) -> Outcome {
    let model = opt_utf8(&arg(input, 1));
    match op {
        "cost.resolve" => {
            let provider = utf8(&arg(input, 0));
            Outcome::ok(logged(|| {
                let r = cost::resolve_cost_rates(&provider, model.as_deref());
                rates_value(r, &provider, r.source == cost::CostRateSource::Model)
            }))
        }
        "cost.free" => {
            let provider = utf8(&arg(input, 0));
            Outcome::ok(logged(|| {
                cost::is_free_seat(&provider, model.as_deref()).into()
            }))
        }
        "cost.seen" => Outcome::ok(list(cost::get_unpriced_providers_seen())),
        "cost.isFlat" => Outcome::ok(cost::is_flat_fee_provider(&utf8(input))),
        "cost.estimate" => {
            let usage = arg(input, 0);
            let field = |name: &str| usage.get(name).cloned().unwrap_or_default();
            let usage = cost::CacheableTokenUsage {
                input_tokens: to_number(&field("inputTokens")),
                output_tokens: to_number(&field("outputTokens")),
                cache_creation_input_tokens: opt_number(&field("cacheCreationInputTokens")),
                cache_read_input_tokens: opt_number(&field("cacheReadInputTokens")),
                model: opt_utf8(&field("model")),
            };
            let provider = utf8(&arg(input, 1));
            Outcome::ok(logged(|| {
                cost::estimate_cost_with_cache(&usage, &provider).into()
            }))
        }
        "cost.install" => {
            let uninstall = cost::install_model_price_lookup(Rc::new(|_, model| match model {
                "priced" => Some(cost::ModelRates {
                    input: 7.0,
                    output: 11.0,
                }),
                "zero" => Some(cost::ModelRates {
                    input: 0.0,
                    output: 0.0,
                }),
                _ => None,
            }));
            state.uninstall = Some(Box::new(uninstall));
            Outcome::ok(Value::Undefined)
        }
        "cost.uninstall" => {
            if let Some(uninstall) = &state.uninstall {
                uninstall();
            }
            Outcome::ok(Value::Undefined)
        }
        "cost.mark" => {
            cost::mark_provider_flat_fee(&utf8(input));
            Outcome::ok(Value::Undefined)
        }
        "cost.set" => {
            cost::set_provider_cost(
                &utf8(input),
                cost::ModelRates {
                    input: 1.0,
                    output: 2.0,
                },
            );
            Outcome::ok(Value::Undefined)
        }
        "cost.delete" => {
            cost::delete_provider_cost(&utf8(input));
            Outcome::ok(Value::Undefined)
        }
        other => Outcome::error("unknown op", other),
    }
}

/// The text of a `windowBulk` case, built from its parts.
fn bulk(parts: &Value) -> JsString {
    let mut out = JsString::new();
    for part in parts.as_array().unwrap() {
        let text = js(&arg(part, 0));
        for _ in 0..to_number(&arg(part, 1)) as usize {
            out.push(&text);
        }
    }
    out
}

pub fn run(case: &Case, state: &mut State) -> Outcome {
    let input = &case.input;
    let op = case.op.as_str();
    if op.starts_with("cost.") {
        return cost_case(op, input, state);
    }
    match op {
        "constants" => Outcome::ok(constants_value()),
        "stradaApi" => result(context::strada_api_reference::strada_api(), |v| v),
        "isTerminalKey" => Outcome::ok(key::is_terminal_key(&plain(input))),
        "terminalClass" => Outcome::ok(key::terminal_class(terminal(input)).as_str()),
        "worst" => Outcome::ok(
            key::worst_terminal(input.as_array().unwrap().iter().map(terminal))
                .map_or(Value::Undefined, |k| k.as_str().into()),
        ),
        "isFailed" => Outcome::ok(outcome::is_failed_terminal_key(opt_utf8(input).as_deref())),
        "keyOf" | "messageOf" => {
            let reason = opt_utf8(&arg(input, 0));
            let status = status(&arg(input, 1));
            let quota = arg(input, 2).as_bool();
            let mut asked = 0;
            let mut ask = || {
                asked += 1;
                quota == Some(true)
            };
            let ask: outcome::QuotaStopped<'_> = match quota {
                Some(_) => Some(&mut ask),
                None => None,
            };
            let value = if op == "keyOf" {
                outcome::terminal_key_of(reason.as_deref(), status, ask)
                    .as_str()
                    .into()
            } else {
                outcome::terminal_message_key_of(reason.as_deref(), status, ask)
                    .map_or(Value::Undefined, |k| k.as_str().into())
            };
            Outcome::ok(obj([("value", value), ("asked", f64::from(asked).into())]))
        }
        "renderings" => Outcome::ok(words(&renderings_of(message_key(input)))),
        "resilience" => {
            let params = plain(&arg(input, 2));
            result(
                get_resilience_message(
                    message_key(&arg(input, 0)),
                    &utf8(&arg(input, 1)),
                    params.as_object(),
                ),
                Value::String,
            )
        }
        "stamps" => Outcome::ok(keys(&outcome::system_stamps_in(opt_js(input).as_ref()))),
        "stock" => Outcome::ok(outcome::is_stock_notice(opt_js(input).as_ref())),
        "negation" => {
            let governed = match utf8(&arg(input, 1)).as_str() {
                "bound" => Governed::Bound,
                "verb" => Governed::Verb,
                _ => Governed::Method,
            };
            let found = negation_before(&js(&arg(input, 0)), governed);
            Outcome::ok(obj([
                ("negated", found.negated.into()),
                ("adjacent", found.adjacent.into()),
            ]))
        }
        "parseSpec" => Outcome::ok(list(
            channel::parse_channel_spec(opt_utf8(input).as_deref())
                .iter()
                .map(|c| c.as_str()),
        )),
        "validSpec" => Outcome::ok(channel::is_valid_channel_spec(opt_utf8(input).as_deref())),
        "describeSpec" => Outcome::ok(channel::describe_channel_spec(&utf8(input))),
        "formatSpec" => Outcome::ok(channel::format_channel_spec(&[
            SupportedChannelType::Web,
            SupportedChannelType::Teams,
        ])),
        "leaked" => Outcome::ok(leaked(leaked_reasoning::strip_leaked_reasoning(
            opt_js(input).as_ref(),
        ))),
        "markers" => Outcome::ok(Value::String(routing::strip_internal_decision_markers(
            opt_js(input).as_ref(),
        ))),
        "artifacts" => Outcome::ok(Value::String(text_utils::strip_visible_provider_artifacts(
            &js(input),
        ))),
        "extractJson" => {
            Outcome::ok(planner::extract_json_object(&js(input)).map_or(Value::Null, Value::String))
        }
        "balanced" => Outcome::ok(list(
            planner::balanced_json_objects(&js(input))
                .into_iter()
                .map(Value::String),
        )),
        "holds" => {
            let text = opt_js(&arg(input, 0));
            let calls = arg(input, 1).as_array().map_or(0, <[Value]>::len);
            Outcome::ok(runtime::holds_no_answer(text.as_ref(), calls))
        }
        "quotaRe" => result(runtime::quota_limit_re().test_js(&js(input)), Value::Bool),
        "testRe" => result(runtime::test_failure_re().test_js(&js(input)), Value::Bool),
        "splitGdd" => result(
            planner::split_gdd_sections(
                &js(&arg(input, 0)),
                opt_number(&arg(input, 1)),
                opt_number(&arg(input, 2)),
            ),
            |sections| {
                list(sections.into_iter().map(|s| {
                    obj([
                        ("heading", Value::String(s.heading)),
                        ("text", Value::String(s.text)),
                    ])
                }))
            },
        ),
        "window" => Outcome::ok(logged(|| {
            Value::String(planner::window_gdd(
                &js(&arg(input, 0)),
                opt_number(&arg(input, 1)),
            ))
        })),
        "windowBulk" => {
            let text = bulk(&arg(input, 0));
            let before = Warnings::new();
            let value = planner::window_gdd(&text, opt_number(&arg(input, 1)));
            let warned = before.take();
            let marker = JsString::from("\n[... middle elided");
            let extract = value.index_of(&marker, 0).map_or(Value::Null, |cut| {
                Value::String(value.slice(cut as i64 - 7, Some(cut as i64 + 900)))
            });
            Outcome::ok(obj([
                ("length", (value.len() as f64).into()),
                ("warned", warned),
                ("extract", extract),
                ("end", Value::String(value.slice(-700, None))),
            ]))
        }
        "tokens" => Outcome::ok(list(planner::requirement_tokens(&utf8(input)))),
        "language" => Outcome::ok(detect_language(&utf8(input))),
        "supervisorLanguage" => {
            Outcome::ok(detect_supervisor_feedback_language(&js(input)).as_str())
        }
        "estimate" => Outcome::ok(estimate_text_tokens(&utf8(input))),
        "buckets" => {
            let mut buckets = TokenBuckets::default();
            let totals: Vec<Value> = input
                .as_array()
                .unwrap()
                .iter()
                .map(|step| {
                    match step.as_str() {
                        Some(text) => buckets.add_text(&text.to_string_lossy()),
                        None => buckets.add_latin_chars(to_number(step)),
                    }
                    buckets.total_tokens().into()
                })
                .collect();
            Outcome::ok(Value::Array(totals))
        }
        "interrupted" => Outcome::ok(interruption::system_interrupted(opt_js(input).as_ref())),
        "mark" => Outcome::ok(Value::String(interruption::mark_system_interruption(&js(
            input,
        )))),
        "classify" | "toolError" => {
            let message = input.get("error").and_then(Value::as_str).cloned();
            let value = plain(input.get("value").unwrap_or(&Value::Undefined));
            let thrown = match &message {
                Some(message) => Thrown::Error(message),
                None => Thrown::Value(&value),
            };
            let made = if op == "classify" {
                error_messages::classify_error_message(thrown)
            } else {
                error_messages::describe_tool_error(thrown)
            };
            result(made, Value::String)
        }
        "classifyTask" => Outcome::ok(Value::String(error_messages::classify_task_error_message(
            &js(input),
        ))),
        "launcher" => {
            let p = utf8(input);
            Outcome::ok(words(&[
                launcher::get_source_launcher_command(&p),
                &launcher::get_source_install_command(&p),
                &launcher::get_source_doctor_command(&p),
                &launcher::get_source_setup_command(&p, None),
                &launcher::get_source_setup_command(&p, Some("web")),
                &launcher::get_source_setup_command(&p, Some("terminal")),
                launcher::get_packaged_app_home_description(&p),
            ]))
        }
        "bare" => {
            let args: Vec<String> = input.as_array().unwrap().iter().map(utf8).collect();
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            Outcome::ok(launcher::get_bare_command(&args))
        }
        "guidance" => {
            let app_data = opt_utf8(&arg(input, 1));
            let home = utf8(&arg(input, 2));
            Outcome::ok(list([
                Value::from(launcher::get_windows_install_bin_dir(
                    app_data.as_deref(),
                    &home,
                )),
                list(launcher::get_platform_install_command_guidance(
                    &utf8(&arg(input, 0)),
                    app_data.as_deref(),
                    &home,
                )),
            ]))
        }
        "isStatus" => Outcome::ok(setup::is_setup_status_response(&plain(input))),
        "isBootstrap" => Outcome::ok(setup::is_post_setup_bootstrap(&plain(input))),
        "isFailure" => Outcome::ok(setup::is_setup_provider_failure(&plain(input))),
        "isState" => Outcome::ok(setup::is_setup_bootstrap_state(&plain(input))),
        "appError" => app_error(&plain(input)),
        "validationError" => validation_error(&plain(input)),
        "providerError" => provider_error(&plain(input)),
        "rejection" => rejection(input),
        other => Outcome::error("unknown op", other),
    }
}
