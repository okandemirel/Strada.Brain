//! `credential-rejected.test.ts`.
#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::chain::{Act, Line, Scripted, health, logged, user, world};
use sb_contracts::agents::providers::provider_core_interface::ProviderResponse;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::{AppError, ErrorClass};
use sb_js::JsString;
use sb_providers::agents::providers::fallback_chain::{
    ChainAttemptMeta, FallbackChainOptions, FallbackChainProvider,
};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_rt::date_now;

const UNAUTHORIZED: &str = "Kimi (Moonshot) API error 401: {\"error\":{\"message\":\"The API Key appears to be invalid or may have expired.\"}}";
const MODEL_ERROR: &str = "OpenCode (Zen/Go) API error 401: {\"type\":\"error\",\"error\":{\"type\":\"ModelError\",\"message\":\"Model stale-model-xyz is not supported\"}}";

fn chain_with(
    members: &[&Rc<Scripted>],
    attempt_meta: Vec<ChainAttemptMeta>,
    health: &ProviderHealthRegistry,
) -> FallbackChainProvider {
    let providers = members
        .iter()
        .map(|p| Rc::clone(p) as Rc<dyn IAIProvider>)
        .collect();
    FallbackChainProvider::new(
        providers,
        FallbackChainOptions {
            attempt_timeout_ms: Some(5_000.0),
            attempt_meta,
            ..FallbackChainOptions::default()
        },
        health,
    )
    .unwrap()
}

fn chain(members: &[&Rc<Scripted>], health: &ProviderHealthRegistry) -> FallbackChainProvider {
    chain_with(members, Vec::new(), health)
}

async fn ask(chain: &FallbackChainProvider) -> Result<ProviderResponse, AppError> {
    chain
        .chat(&JsString::from("sys"), user("hi"), Vec::new(), None)
        .await
}

async fn answers_ok(chain: &FallbackChainProvider) {
    assert_eq!(ask(chain).await.unwrap().text.to_string_lossy(), "ok");
}

fn ok(name: &str) -> Rc<Scripted> {
    Scripted::answering(name, "ok")
}

fn has(line: &Line, part: &str) -> bool {
    line.meta.contains(part)
}

/// An Anthropic SDK error: the message the SDK writes, and its numeric status.
fn sdk_error(status: u16, kind: &str, message: &str) -> AppError {
    AppError {
        class: Some(ErrorClass::ApiStatus(f64::from(status))),
        ..AppError::new(format!(
            "{status} {{\"type\":\"error\",\"error\":{{\"type\":\"{kind}\",\"message\":\"{message}\"}}}}"
        ))
    }
}

fn anthropic400(message: &str) -> AppError {
    sdk_error(400, "invalid_request_error", message)
}

fn rejection_errors() -> usize {
    logged("error", "credential rejected").len()
}

#[test]
fn does_not_end_the_call_the_sibling_still_gets_its_turn() {
    world(|| async {
        let health = health();
        let bad = Scripted::failing("Revoked", UNAUTHORIZED);
        let good = ok("Healthy");
        answers_ok(&chain(&[&bad, &good], &health)).await;
        assert_eq!(good.count(), 1);
    });
}

#[test]
fn is_benched_so_the_next_call_never_asks_it_again() {
    world(|| async {
        let health = health();
        let bad = Scripted::failing("Revoked", UNAUTHORIZED);
        let good = ok("Healthy");
        let chain = chain(&[&bad, &good], &health);
        for _ in 0..3 {
            answers_ok(&chain).await;
        }
        assert_eq!(bad.count(), 1);
        assert!(!health.is_available("Revoked"));
    });
}

#[test]
fn says_what_happened_and_which_provider_it_was() {
    world(|| async {
        let health = health();
        let bad = Scripted::failing("Revoked", UNAUTHORIZED);
        answers_ok(&chain(&[&bad, &ok("Healthy")], &health)).await;
        let lines = logged("error", "credential rejected");
        assert!(lines.iter().any(|l| has(l, "\"provider\":\"Revoked\"")));
    });
}

#[test]
fn counts_the_refusal_once() {
    world(|| async {
        let health = health();
        let bad = Scripted::failing("Revoked", UNAUTHORIZED);
        answers_ok(&chain(&[&bad, &ok("Healthy")], &health)).await;
        let entry = health.get_entry("Revoked").unwrap();
        assert_eq!(entry.status(), "down");
        assert_eq!(entry.consecutive_failures(), 1.0);
    });
}

#[test]
fn warns_that_no_fallback_remains_when_the_bench_leaves_the_chain_one_live_seat() {
    world(|| async {
        let health = health();
        let bad = Scripted::failing("Revoked", UNAUTHORIZED);
        answers_ok(&chain(&[&bad, &ok("Healthy")], &health)).await;
        let lines = logged("warn", "collapsed to a single working provider");
        assert!(lines.iter().any(|l| {
            has(l, "\"configured\":2")
                && has(l, "\"available\":1")
                && has(l, "\"liveProvider\":\"Healthy\"")
        }));
    });
}

#[test]
fn still_fails_the_call_when_it_was_the_only_provider() {
    world(|| async {
        let health = health();
        let bad = Scripted::failing("Revoked", UNAUTHORIZED);
        assert!(ask(&chain(&[&bad], &health)).await.is_err());
    });
}

#[test]
fn treats_a_permission_403_the_same_way() {
    world(|| async {
        let health = health();
        let bad = Scripted::failing("Revoked", "API error 403: forbidden");
        answers_ok(&chain(&[&bad, &ok("Healthy")], &health)).await;
        assert!(!health.is_available("Revoked"));
    });
}

#[test]
fn still_ends_the_call_on_a_400_the_sibling_would_reject_it_identically() {
    world(|| async {
        let health = health();
        let bad = Scripted::failing(
            "First",
            "API error 400: invalid_request_error — messages is required",
        );
        let good = ok("Healthy");
        let error = ask(&chain(&[&bad, &good], &health)).await.unwrap_err();
        assert!(error.message.contains("400"));
        assert_eq!(good.count(), 0);
    });
}

#[test]
fn does_not_bench_a_provider_over_a_quota_403_which_is_about_the_clock() {
    world(|| async {
        let health = health();
        let limited = Scripted::failing(
            "Limited",
            "API error 403: quota exceeded for this billing period",
        );
        answers_ok(&chain(&[&limited, &ok("Healthy")], &health)).await;
        assert_eq!(rejection_errors(), 0);
    });
}

#[test]
fn fails_over_on_an_anthropic_credit_balance_400_and_benches_the_seat_like_a_quota() {
    world(|| async {
        let health = health();
        let claude = Scripted::new(
            "claude",
            vec![Act::Fail(anthropic400(
                "Your credit balance is too low to access the Anthropic API. Please go to Plans & Billing to upgrade or purchase credits.",
            ))],
        );
        let good = ok("openai");
        answers_ok(&chain(&[&claude, &good], &health)).await;
        assert_eq!(good.count(), 1);
        let entry = health.get_entry("claude").unwrap();
        assert_eq!(entry.status(), "down");
        assert!(entry.cooldown_until() - date_now() > 7.0 * 60.0 * 60.0 * 1000.0);
    });
}

#[test]
fn fails_over_on_each_400_that_is_about_one_provider() {
    world(|| async {
        let cases = [
            (
                "an Anthropic context overflow",
                anthropic400("prompt is too long: 215000 tokens > 200000 maximum"),
            ),
            (
                "a Gemini context overflow",
                AppError::new(
                    "Gemini API error 400: {\"error\":{\"code\":400,\"message\":\"The input token count (1200000) exceeds the maximum number of tokens allowed (1048576).\",\"status\":\"INVALID_ARGUMENT\"}}",
                ),
            ),
            (
                "a Mistral tool-call id rule",
                AppError::new(
                    "Mistral API error 400: {\"object\":\"error\",\"message\":\"Tool call id was functions.read_file:0 but must be a-z, A-Z, 0-9, with a length of 9.\",\"type\":\"invalid_request_error\"}",
                ),
            ),
            (
                "an Anthropic unpaired tool_use",
                anthropic400(
                    "messages.2: `tool_use` ids were found without `tool_result` blocks immediately after: toolu_01",
                ),
            ),
            (
                "a parameter this model does not accept",
                AppError::new(
                    "OpenAI API error 400: {\"error\":{\"message\":\"Unsupported parameter: 'max_tokens' is not supported with this model.\",\"type\":\"invalid_request_error\"}}",
                ),
            ),
        ];
        for (label, error) in cases {
            let health = health();
            let bad = Scripted::new("First", vec![Act::Fail(error)]);
            let good = ok("Healthy");
            answers_ok(&chain(&[&bad, &good], &health)).await;
            assert_eq!(good.count(), 1, "{label}");
        }
    });
}

#[test]
fn still_ends_the_call_on_a_body_that_is_not_valid_json_every_provider_would_reject_it() {
    world(|| async {
        let health = health();
        let bad = Scripted::failing(
            "First",
            "API error 400: could not parse the JSON body of your request",
        );
        let good = ok("Healthy");
        let error = ask(&chain(&[&bad, &good], &health)).await.unwrap_err();
        assert!(error.message.contains("400"));
        assert_eq!(good.count(), 0);
    });
}

#[test]
fn does_not_bench_the_seat_when_the_gateway_rejects_the_model_not_the_key() {
    world(|| async {
        let health = health();
        let oc = Scripted::failing("opencode", MODEL_ERROR);
        let good = ok("openai");
        let chain = chain(&[&oc, &good], &health);
        answers_ok(&chain).await;
        answers_ok(&chain).await;
        assert_eq!(oc.count(), 2);
        assert!(health.is_available("opencode"));
        assert_eq!(
            health
                .get_entry("opencode")
                .map_or(0.0, |e| e.cooldown_until()),
            0.0
        );
        assert_eq!(rejection_errors(), 0);
    });
}

#[test]
fn does_not_bench_a_seat_whose_400_body_merely_cites_a_401() {
    world(|| async {
        let health = health();
        let kimi = Scripted::failing(
            "kimi",
            "Kimi API error 400: {\"error\":{\"message\":\"Invalid request: messages[401].content must be a string\",\"type\":\"invalid_request_error\"}}",
        );
        answers_ok(&chain(&[&kimi, &ok("Healthy")], &health)).await;
        assert!(health.is_available("kimi"));
        assert_eq!(rejection_errors(), 0);
    });
}

#[test]
fn still_benches_an_sdk_401_that_carries_its_status_as_a_number() {
    world(|| async {
        let health = health();
        let claude = Scripted::new(
            "claude",
            vec![Act::Fail(sdk_error(
                401,
                "authentication_error",
                "invalid x-api-key",
            ))],
        );
        answers_ok(&chain(&[&claude, &ok("openai")], &health)).await;
        assert!(!health.is_available("claude"));
    });
}

#[test]
fn still_benches_a_401_in_a_message_that_names_no_status_marker() {
    world(|| async {
        let health = health();
        let bad = Scripted::failing("Revoked", "Unauthorized (401): token expired");
        answers_ok(&chain(&[&bad, &ok("Healthy")], &health)).await;
        assert!(!health.is_available("Revoked"));
    });
}

#[test]
fn is_not_read_as_an_overload_a_rate_limit_or_a_quota_wall() {
    world(|| async {
        for message in [
            "Kimi API error 400: {\"error\":{\"message\":\"messages[503].content must be a string\"}}",
            "Kimi API error 400: {\"error\":{\"message\":\"messages[429].content must be a string\"}}",
            "Kimi API error 400: {\"error\":{\"message\":\"messages[403] exceeded the per-message size limit\"}}",
        ] {
            let health = health();
            let kimi = Scripted::failing("kimi", message);
            answers_ok(&chain(&[&kimi, &ok("Healthy")], &health)).await;
            assert!(health.is_available("kimi"), "{message}");
        }
    });
}

#[test]
fn still_cools_down_a_seat_that_states_the_overload() {
    world(|| async {
        let health = health();
        let busy = Scripted::failing("busy", "Busy API error 503: service unavailable");
        answers_ok(&chain(&[&busy, &ok("Healthy")], &health)).await;
        assert!(!health.is_available("busy"));
    });
}

#[test]
fn is_warned_about_once_per_seat_and_model_and_the_seat_keeps_its_health() {
    world(|| async {
        let health = health();
        let retired = "OpenCode (Zen/Go) API error 401: {\"type\":\"error\",\"error\":{\"type\":\"ModelError\",\"message\":\"Model retired-model is not supported\"}}";
        let chain_for = |model: &str| {
            let meta = |provider: &str, model: &str| ChainAttemptMeta {
                provider: provider.to_owned(),
                model: model.to_owned(),
                newcomer: None,
            };
            chain_with(
                &[&Scripted::failing("opencode", retired), &ok("openai")],
                vec![meta("opencode", model), meta("openai", "gpt-ok")],
                &health,
            )
        };
        let warnings = || logged("warn", "rejected the model");
        let first = chain_for("retired-model-a");
        answers_ok(&first).await;
        answers_ok(&first).await;
        answers_ok(&chain_for("retired-model-a")).await;

        assert_eq!(warnings().len(), 1);
        assert!(has(&warnings()[0], "\"provider\":\"opencode\""));
        assert!(has(&warnings()[0], "\"model\":\"retired-model-a\""));
        assert!(health.is_available("opencode"));

        answers_ok(&chain_for("retired-model-b")).await;
        assert_eq!(warnings().len(), 2);
        assert!(has(&warnings()[1], "\"model\":\"retired-model-b\""));
    });
}
