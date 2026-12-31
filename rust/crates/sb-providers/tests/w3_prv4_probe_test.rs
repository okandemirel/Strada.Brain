//! `selection/model-probe.test.ts`. The built-in tools' schemas (`core/tool-registry.ts`, a later
//! unit) are stood in by the constructs recorded from the original
//! (`fixtures/sb-providers/W3-PRV4/record-tool-constructs.ts`).
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod common;
#[path = "common/w3_prv4_selection.rs"]
mod selection;

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::future::Future;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, ProviderCallOptions, ResponseSchema,
};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::provider_registry::{
    ProbeProvider, ProviderConfig, ProviderCredential, create_probe_provider,
};
use sb_providers::agents::providers::selection::model_probe::*;
use sb_providers::agents::providers::selection::model_roster::{ProbeCheck, ProbeVerdict};
use sb_providers::agents::providers::selection::model_shape::{Remove, install_probed_shape};
use selection::*;

/// Its own thread (the installed shape and the health log are the thread's), virtual time.
fn isolated<F: Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
    common::isolated(|| {
        logger();
        test()
    });
}

fn provider(seat: &str, http: &Rc<Endpoint>) -> ProbeProvider {
    let config = ProviderConfig {
        name: seat.to_owned(),
        credential: ProviderCredential {
            api_key: Some("test-key".to_owned()),
            ..ProviderCredential::default()
        },
        model: Some("some-model".to_owned()),
        ..ProviderConfig::default()
    };
    create_probe_provider(&config, &deps(http, &[])).unwrap()
}

async fn probed(
    seat: &str,
    http: &Rc<Endpoint>,
    may_call: impl Fn() -> bool + 'static,
) -> ProbeOutcome {
    probe_model(ProbeTarget {
        seat: seat.to_owned(),
        model: "some-model".to_owned(),
        provider: provider(seat, http),
        sends_schema: true,
        may_call: Box::new(move |_| Ok(may_call())),
        timeout_ms: 30_000.0,
        signal: None,
    })
    .await
    .unwrap()
}

struct Run {
    outcome: ProbeOutcome,
    bodies: Vec<Value>,
}

async fn run(seat: &str, behave: impl Fn(Step, &Value) -> Option<FakeReply> + 'static) -> Run {
    let http = endpoint(behave);
    let outcome = probed(seat, &http, || true).await;
    let bodies = http.bodies.borrow().clone();
    Run { outcome, bodies }
}

fn passed(response_format: bool, calls: f64) -> ProbeOutcome {
    ProbeOutcome {
        calls,
        result: ProbeResult::Verdict(ProbeVerdict::Passed {
            response_format: Some(response_format),
        }),
    }
}

fn verdict(outcome: &ProbeOutcome) -> &ProbeVerdict {
    match &outcome.result {
        ProbeResult::Verdict(verdict) => verdict,
        ProbeResult::Stopped { .. } => panic!("stopped"),
    }
}

fn rejected_check(outcome: &ProbeOutcome) -> ProbeCheck {
    match verdict(outcome) {
        ProbeVerdict::Rejected { failed_check, .. } => *failed_check,
        other => panic!("{other:?}"),
    }
}

fn refuse_field(step: Step, body: &Value) -> Option<FakeReply> {
    (step == Step::Structured && has(body, "response_format"))
        .then(|| FakeReply::refused(400, "Unrecognized request argument: response_format"))
}

fn cap(body: &Value) -> Option<f64> {
    body.get("max_tokens")
        .or_else(|| body.get("max_completion_tokens"))
        .and_then(Value::as_number)
}

fn with_field(bodies: &[Value]) -> usize {
    bodies.iter().filter(|b| has(b, "response_format")).count()
}

#[test]
fn sends_response_format_on_a_seat_and_passes_a_model_that_answers_right() {
    for seat in ["opencode", "kimi", "gemini"] {
        isolated(move || async move {
            let Run { outcome, bodies } = run(seat, |_, _| None).await;
            assert_eq!(outcome, passed(true, 5.0), "{seat}");
            assert_eq!(with_field(&bodies), 1, "{seat}");
            let caps: Vec<Option<f64>> = bodies.iter().map(cap).collect();
            assert_eq!(caps, vec![Some(PROBE_MAX_TOKENS); 5], "{seat}");
        });
    }
}

#[test]
fn asks_once_without_a_refused_field_passes_on_a_valid_reply_and_leaves_the_field_off() {
    isolated(|| async {
        let Run { outcome, bodies } = run("opencode", refuse_field).await;
        assert_eq!(outcome, passed(false, 6.0));
        assert_eq!(bodies.len(), 6);
    });
}

#[test]
fn asks_without_the_field_after_any_400_naming_it_whatever_the_wording() {
    isolated(|| async {
        let Run { outcome, bodies } = run("opencode", |step, body| {
            (step == Step::Structured && has(body, "response_format"))
                .then(|| FakeReply::refused(400, "response_format: bad request"))
        })
        .await;
        assert_eq!(outcome, passed(false, 6.0));
        assert_eq!(bodies.len(), 6);
    });
}

#[test]
fn rejects_a_model_that_accepts_the_field_and_returns_something_else_and_leaves_the_field_off() {
    isolated(|| async {
        let Run { outcome, .. } = run("opencode", |step, _| {
            (step == Step::Structured).then(|| FakeReply::text("North has 12 plants."))
        })
        .await;
        assert_eq!(rejected_check(&outcome), ProbeCheck::Structured);
        assert_eq!(verdict(&outcome).response_format(), Some(false));
    });
}

#[test]
fn does_not_take_a_fenced_reply_as_honouring_a_field_it_was_sent() {
    isolated(|| async {
        let Run { outcome, .. } = run("opencode", |step, _| {
            (step == Step::Structured)
                .then(|| FakeReply::text(format!("```json\n{PROBE_SUMMARY}\n```")))
        })
        .await;
        assert_eq!(rejected_check(&outcome), ProbeCheck::Structured);
    });
}

#[test]
fn rejects_on_a_failed_check() {
    let twelve = PROBE_ARGUMENTS.replace(r#""plants":12"#, r#""plants":"twelve""#);
    assert_ne!(twelve, PROBE_ARGUMENTS);
    for (label, step, reply, check) in [
        (
            "answers",
            Step::Answers,
            FakeReply::text("<think>hm</think>"),
            ProbeCheck::Answers,
        ),
        (
            "tool",
            Step::Tool,
            FakeReply::text("I recorded it."),
            ProbeCheck::Tool,
        ),
        (
            "tool arguments",
            Step::Tool,
            FakeReply::tool(twelve),
            ProbeCheck::Tool,
        ),
        (
            "closing",
            Step::Closing,
            FakeReply::text(""),
            ProbeCheck::Tool,
        ),
        (
            "csharp",
            Step::Csharp,
            FakeReply::text(
                "public static class LanternTally { public static int CountLit(int[] a) { return 0 } ",
            ),
            ProbeCheck::Csharp,
        ),
        (
            "csharp names",
            Step::Csharp,
            FakeReply::text(
                "public static class Other { public static int CountLit(int[] a) => 0; }",
            ),
            ProbeCheck::Csharp,
        ),
    ] {
        isolated(move || async move {
            let Run { outcome, .. } =
                run("opencode", move |at, _| (at == step).then(|| reply.clone())).await;
            assert_eq!(rejected_check(&outcome), check, "{label}");
        });
    }
}

#[test]
fn retries_once_at_the_higher_cap_after_max_tokens_then_rejects_never_past_7_calls() {
    isolated(|| async {
        let cut = |step: Step, body: &Value| {
            (step == Step::Csharp && cap(body) == Some(PROBE_MAX_TOKENS))
                .then(|| FakeReply::text("public").finishing("length"))
        };
        let once = run("opencode", cut).await;
        assert_eq!(once.outcome, passed(true, 6.0));
        assert_eq!(
            cap(once.bodies.last().unwrap()),
            Some(PROBE_RETRY_MAX_TOKENS)
        );

        let always = run("opencode", |_, _| {
            Some(FakeReply::text("so").finishing("length"))
        })
        .await;
        assert_eq!(rejected_check(&always.outcome), ProbeCheck::Answers);
        assert_eq!(always.outcome.calls, 2.0);

        let worst = run("opencode", move |step, body| {
            cut(step, body).or_else(|| refuse_field(step, body))
        })
        .await;
        assert_eq!(worst.outcome.calls, MAX_PROBE_CALLS);
        assert_eq!(worst.bodies.len() as f64, MAX_PROBE_CALLS);
    });
}

// A real provider of the configured seat: anything it recorded would bench that seat.
#[test]
fn reads_an_error_as_a_state_and_writes_no_seat_health() {
    for (status, error, state) in [
        (429, "rate limit reached", "unmeasured"),
        (500, "upstream error", "unmeasured"),
        (401, "invalid key", "unmeasured"),
        (404, "model some-model does not exist", "rejected"),
        (400, "this request is not valid for the model", "rejected"),
        (400, "insufficient balance", "unmeasured"),
        (429, "You exceeded your current quota", "unmeasured"),
    ] {
        isolated(move || async move {
            let Run { outcome, bodies } = run("opencode", move |_, _| {
                Some(FakeReply::refused(status, error))
            })
            .await;
            assert_eq!(verdict(&outcome).state(), state, "{status} {error}");
            assert!(!bodies.is_empty());
            assert_eq!(ProviderHealthRegistry::failures_since(0.0), 0);
            // The count is live: a failure recorded by a registry on this thread raises it.
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default())
                .record_failure("opencode", error);
            assert_eq!(ProviderHealthRegistry::failures_since(0.0), 1);
        });
    }
}

#[test]
fn starts_no_call_the_budget_refuses_and_gives_no_verdict_when_it_refuses_part_way() {
    isolated(|| async {
        let stopped = |calls| ProbeOutcome {
            calls,
            result: ProbeResult::Stopped {
                response_format: None,
            },
        };
        let http = endpoint(|_, _| None);
        assert_eq!(probed("opencode", &http, || false).await, stopped(0.0));
        assert_eq!(http.bodies.borrow().len(), 0);

        let approved = Cell::new(2);
        let http = endpoint(|_, _| None);
        let part = probed("opencode", &http, move || {
            let left = approved.get();
            approved.set(left - 1);
            left > 0
        })
        .await;
        assert_eq!(part, stopped(2.0));
        assert_eq!(http.bodies.borrow().len(), 2);
    });
}

// ── response_format on a seat whose class does not send it ──────────────────

fn schema() -> ResponseSchema {
    let parsed =
        json::parse(r#"{"type":"object","additionalProperties":false,"properties":{}}"#).unwrap();
    let Value::Object(ref object) = parsed else {
        panic!("not an object")
    };
    let schema = object.clone();
    ResponseSchema {
        name: "s".to_owned(),
        schema,
    }
}

async fn call(provider: &Rc<dyn IAIProvider>) -> Result<(), sb_contracts::AppError> {
    let message = ConversationMessage::User(UserMessage {
        content: UserContent::Text(JsString::from("JSON object")),
    });
    let options = ProviderCallOptions {
        response_schema: Some(schema()),
        ..ProviderCallOptions::default()
    };
    provider
        .chat(
            &JsString::from("s"),
            vec![message],
            Vec::new(),
            Some(options),
        )
        .await
        .map(drop)
}

type Refused = Rc<RefCell<Vec<(String, String)>>>;

fn install(on: Option<bool>) -> (Remove, Refused) {
    let refused: Refused = Rc::default();
    let seen = refused.clone();
    let remove = install_probed_shape(
        Rc::new(move |_, _| on),
        Rc::new(move |seat, model| {
            seen.borrow_mut().push((seat.to_owned(), model.to_owned()));
            Ok(())
        }),
    );
    (remove, refused)
}

fn refused_seats(refused: &Refused) -> Vec<String> {
    refused
        .borrow()
        .iter()
        .map(|(seat, _)| seat.clone())
        .collect()
}

fn empty_reply() -> Option<FakeReply> {
    Some(FakeReply::text("{}"))
}

#[test]
fn is_sent_once_a_probe_established_it_and_not_otherwise() {
    isolated(|| async {
        for (on, expected) in [(Some(true), true), (Some(false), false), (None, false)] {
            let (remove, _) = install(on);
            let http = endpoint(|_, _| empty_reply());
            call(&provider("opencode", &http).provider).await.unwrap();
            assert_eq!(has(&http.bodies.borrow()[0], "response_format"), expected);
            remove();
        }
    });
}

#[test]
fn is_dropped_once_when_the_endpoint_refuses_it_and_the_roster_is_told() {
    isolated(|| async {
        let (_remove, refused) = install(Some(true));
        let http = endpoint(|_, body| {
            if has(body, "response_format") {
                Some(FakeReply::refused(400, "response_format is not supported"))
            } else {
                empty_reply()
            }
        });
        let seat = provider("opencode", &http).provider;
        call(&seat).await.unwrap();
        call(&seat).await.unwrap();
        let sent: Vec<bool> = http
            .bodies
            .borrow()
            .iter()
            .map(|body| has(body, "response_format"))
            .collect();
        assert_eq!(sent, [true, false, false]);
        assert_eq!(
            *refused.borrow(),
            [("opencode".to_owned(), "some-model".to_owned())]
        );
    });
}

/// The roster's write is part of the call: `noteResponseFormatRefused` lets its throw out.
#[test]
fn a_roster_that_cannot_learn_of_the_refusal_breaks_the_call_and_the_probe() {
    isolated(|| async {
        let _remove = install_probed_shape(
            Rc::new(|_, _| Some(true)),
            Rc::new(|_, _| Err(sb_contracts::AppError::new("no room"))),
        );
        let http = endpoint(|_, body| {
            has(body, "response_format")
                .then(|| FakeReply::refused(400, "response_format is not supported"))
        });
        let error = call(&provider("opencode", &http).provider).await;
        assert_eq!(error.unwrap_err().message, "no room");
        assert_eq!(http.bodies.borrow().len(), 1);

        // The provider lets this wording through, and the probe itself notes the refusal.
        let Run { outcome, bodies } = run("opencode", |step, body| {
            (step == Step::Structured && has(body, "response_format"))
                .then(|| FakeReply::refused(400, "response_format: bad request"))
        })
        .await;
        assert!(format!("{outcome:?}").contains("no room"), "{outcome:?}");
        assert_eq!(bodies.len(), 4);
    });
}

#[test]
fn stays_on_when_the_endpoint_complains_about_one_callers_schema() {
    for complaint in [
        "Invalid schema for response_format 's': In context=(), 'additionalProperties' is required to be supplied and to be false.",
        "output_config.format.schema: For 'array' type, property 'maxItems' is not supported",
        "response_format: the schema is too large",
    ] {
        isolated(move || async move {
            let (_remove, refused) = install(Some(true));
            let http = endpoint(move |_, _| Some(FakeReply::refused(400, complaint)));
            let seat = provider("opencode", &http).provider;
            assert!(call(&seat).await.is_err(), "{complaint}");
            assert_eq!(http.bodies.borrow().len(), 1, "{complaint}");
            assert_eq!(seat.capabilities().structured_output, Some(true));
            assert!(refused.borrow().is_empty(), "{complaint}");
        });
    }
}

#[test]
fn is_turned_off_by_a_message_saying_the_field_is_not_taken() {
    for message in [
        "Invalid parameter: 'response_format' of type 'json_schema' is not supported with this model.",
        "This response_format type is unavailable now",
        "Unrecognized request argument supplied: response_format",
    ] {
        isolated(move || async move {
            let (_remove, refused) = install(Some(true));
            let http = endpoint(move |_, body| {
                if has(body, "response_format") {
                    Some(FakeReply::refused(400, message))
                } else {
                    empty_reply()
                }
            });
            call(&provider("opencode", &http).provider).await.unwrap();
            assert_eq!(refused_seats(&refused), ["opencode"], "{message}");
        });
    }
}

// ── the probe's tool schema ─────────────────────────────────────────────────

fn text(value: &Value) -> String {
    value.as_str().map_or_else(
        || json::stringify(value).unwrap(),
        JsString::to_string_lossy,
    )
}

/// Every `type` and keyword a JSON Schema uses, walking only where a schema can sit.
fn constructs(schema: &Value, found: &mut BTreeSet<String>) {
    let entries: Vec<(String, &Value)> = match schema {
        Value::Object(object) => object
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v))
            .collect(),
        Value::Array(list) => list
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        _ => return,
    };
    for (keyword, value) in entries {
        found.insert(keyword.clone());
        match keyword.as_str() {
            "type" => match value.as_array() {
                Some(types) => found.extend(types.iter().map(|t| format!("type:{}", text(t)))),
                None => {
                    found.insert(format!("type:{}", text(value)));
                }
            },
            "properties" => {
                if let Value::Object(children) = value {
                    for (_, child) in children.iter() {
                        constructs(child, found);
                    }
                }
            }
            "items" => {
                let of = value
                    .get("type")
                    .map_or_else(|| "undefined".to_owned(), text);
                found.insert(format!("items-of:{of}"));
                constructs(value, found);
            }
            "anyOf" | "oneOf" | "allOf" => {
                for child in value.as_array().unwrap() {
                    constructs(child, found);
                }
            }
            "additionalProperties" => constructs(value, found),
            _ => {}
        }
    }
}

#[test]
fn covers_every_json_schema_construct_the_built_in_tools_use() {
    let recorded = json::parse(include_str!(
        "../../../fixtures/sb-providers/W3-PRV4/tool-constructs.json"
    ))
    .unwrap();
    assert!(recorded.get("tools").and_then(Value::as_number).unwrap() > 30.0);
    let used: Vec<String> = recorded
        .get("constructs")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(text)
        .collect();
    assert!(!used.is_empty());

    let mut covered = BTreeSet::new();
    constructs(&Value::Object(probe_tool().input_schema), &mut covered);
    let missing: Vec<&String> = used.iter().filter(|c| !covered.contains(*c)).collect();
    assert!(missing.is_empty(), "{missing:?}");
}
