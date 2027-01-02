//! `agents/providers/fallback-chain.test.ts`.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use common::chain::*;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolCall,
    ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::{AppError, ErrorClass};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_providers::agents::providers::fallback_chain::{
    ChainAttemptMeta, FallbackChainOptions, FallbackChainProvider, ModelNotice, SilenceNotice,
    describe_cooling_chain,
};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_rt::{
    AbortController, AbortReason, AbortSignal, Task, date_now, set_immediate, sleep, start,
};

type Members = Vec<Rc<dyn IAIProvider>>;

macro_rules! p {
    ($($member:expr),+ $(,)?) => {
        vec![$($member.clone() as Rc<dyn IAIProvider>),+]
    };
}

fn chain(members: Members, health: &ProviderHealthRegistry) -> Rc<FallbackChainProvider> {
    with(members, FallbackChainOptions::default(), health)
}

fn with(
    members: Members,
    options: FallbackChainOptions,
    health: &ProviderHealthRegistry,
) -> Rc<FallbackChainProvider> {
    Rc::new(FallbackChainProvider::new(members, options, health).unwrap())
}

fn budget(ms: f64) -> FallbackChainOptions {
    FallbackChainOptions {
        attempt_timeout_ms: Some(ms),
        ..FallbackChainOptions::default()
    }
}

fn metas(pairs: &[(&str, &str)]) -> Vec<ChainAttemptMeta> {
    pairs
        .iter()
        .map(|(provider, model)| ChainAttemptMeta {
            provider: (*provider).to_owned(),
            model: (*model).to_owned(),
            newcomer: None,
        })
        .collect()
}

async fn ask(chain: &FallbackChainProvider) -> Result<ProviderResponse, AppError> {
    chain
        .chat(&JsString::from("sys"), Vec::new(), Vec::new(), None)
        .await
}

async fn ask_with(
    chain: &FallbackChainProvider,
    options: ProviderCallOptions,
) -> Result<ProviderResponse, AppError> {
    chain
        .chat(
            &JsString::from("sys"),
            Vec::new(),
            Vec::new(),
            Some(options),
        )
        .await
}

/// A call that runs on its own, as a promise nobody awaits yet.
fn begin(
    chain: &Rc<FallbackChainProvider>,
    options: Option<ProviderCallOptions>,
) -> Task<Result<ProviderResponse, AppError>> {
    let chain = chain.clone();
    start(async move {
        chain
            .chat(&JsString::from("sys"), Vec::new(), Vec::new(), options)
            .await
    })
}

async fn stream(
    chain: &FallbackChainProvider,
    options: Option<ProviderCallOptions>,
) -> (Result<ProviderResponse, AppError>, Vec<String>) {
    use sb_contracts::agents::providers::provider_interface::IStreamingProvider;
    let chunks: Rc<RefCell<Vec<String>>> = Rc::default();
    let seen = chunks.clone();
    let result = chain
        .chat_stream(
            &JsString::from("sys"),
            Vec::new(),
            Vec::new(),
            Rc::new(move |c: JsString| seen.borrow_mut().push(c.to_string_lossy())),
            options,
        )
        .await;
    let chunks = chunks.borrow().clone();
    (result, chunks)
}

fn text(response: &ProviderResponse) -> String {
    response.text.to_string_lossy()
}

/// One field of a health entry.
fn field(health: &ProviderHealthRegistry, name: &str, key: &str) -> Value {
    let entry = health.get_entry(name).expect("no health entry").0;
    match &entry {
        Value::Object(o) => o.get(key).cloned().unwrap_or(Value::Undefined),
        _ => panic!("the entry is no object"),
    }
}

fn number(health: &ProviderHealthRegistry, name: &str, key: &str) -> f64 {
    match field(health, name, key) {
        Value::Number(n) => n,
        other => panic!("{key}: {other:?}"),
    }
}

fn said(health: &ProviderHealthRegistry, name: &str, key: &str) -> String {
    match &field(health, name, key) {
        Value::String(s) => s.to_string_lossy(),
        other => panic!("{key}: {other:?}"),
    }
}

/// How long the seat's cooldown still runs.
fn left(health: &ProviderHealthRegistry, name: &str) -> f64 {
    number(health, name, "cooldownUntil") - date_now()
}

fn fail_times(health: &ProviderHealthRegistry, name: &str, times: usize) {
    for _ in 0..times {
        health.record_failure(name, "timeout");
    }
}

/// Benched, then past its cooldown: the clock is moved there.
async fn recovering(health: &ProviderHealthRegistry, name: &str) {
    fail_times(health, name, 5);
    let ms = left(health, name);
    sleep(ms + 1_000.0).await;
    assert!(health.is_recovering(name));
}

fn mock(name: &str, answer: &str) -> Rc<Scripted> {
    Scripted::answering(name, answer)
}

fn empty(input: f64) -> ProviderResponse {
    ProviderResponse {
        usage: Some(usage(input, 0.0)),
        ..response("")
    }
}

const PROBE: &str = "Reply with OK";

/// A provider whose `chat` is written by the test.
type Chat = dyn Fn(
    usize,
    String,
    Option<ProviderCallOptions>,
) -> std::pin::Pin<Box<dyn Future<Output = Result<ProviderResponse, AppError>>>>;

/// System prompt, messages, tools, and whether a backoff hook came along.
type SeenCall = (String, Vec<ConversationMessage>, Vec<ToolDefinition>, bool);

struct Fake {
    name: &'static str,
    capabilities: ProviderCapabilities,
    calls: Cell<usize>,
    seen: RefCell<Vec<SeenCall>>,
    chat: Box<Chat>,
}

impl Fake {
    fn new<F, Fut>(name: &'static str, chat: F) -> Rc<Self>
    where
        F: Fn(usize, String, Option<ProviderCallOptions>) -> Fut + 'static,
        Fut: Future<Output = Result<ProviderResponse, AppError>> + 'static,
    {
        Rc::new(Self {
            name,
            capabilities: caps(),
            calls: Cell::new(0),
            seen: RefCell::default(),
            chat: Box::new(move |n, system, options| Box::pin(chat(n, system, options))),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Fake {
    fn name(&self) -> String {
        self.name.to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.clone()
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.calls.set(self.calls.get() + 1);
        let hooked = options
            .as_ref()
            .is_some_and(|o| o.hooks.on_backoff.is_some());
        let system = system_prompt.to_string_lossy();
        self.seen
            .borrow_mut()
            .push((system.clone(), messages, tools, hooked));
        (self.chat)(self.calls.get(), system, options).await
    }
}

#[test]
fn throws_when_given_empty_provider_list() {
    world(|| async {
        let error =
            FallbackChainProvider::new(Vec::new(), FallbackChainOptions::default(), &health())
                .err()
                .unwrap();
        assert!(error.message.contains("at least one provider"));
    });
}

#[test]
fn uses_first_provider_when_it_succeeds() {
    world(|| async {
        let (p1, p2) = (
            mock("mock-provider", "from-p1"),
            mock("mock-provider", "from-p2"),
        );
        let chain = chain(p![p1, p2], &health());
        assert_eq!(text(&ask(&chain).await.unwrap()), "from-p1");
        assert_eq!(p1.count(), 1);
        assert_eq!(p2.count(), 0);
    });
}

#[test]
fn logs_a_provider_call_failed_line_for_every_attempt_that_did_not_answer() {
    world(|| async {
        let p1 = Scripted::failing("mock-provider", "API down");
        let p2 = mock("mock-provider", "ok");
        ask(&chain(p![p1, p2], &health())).await.unwrap();
        let failed = logged("info", "Provider call failed");
        assert!(failed[0].meta.contains(r#""label":"chat""#));
        assert!(failed[0].meta.contains(r#""error":"API down""#));
        assert!(failed[0].meta.contains(r#""ms":0"#));
        assert!(logs().iter().any(|l| l.message == "Provider call"));
    });
}

#[test]
fn logs_one_provider_call_line_per_successful_call_with_its_duration() {
    world(|| async {
        let (p1, p2) = (mock("mock-provider", "ok"), mock("mock-provider", "unused"));
        ask(&chain(p![p1, p2], &health())).await.unwrap();
        let lines: Vec<Line> = logs()
            .into_iter()
            .filter(|l| l.message == "Provider call")
            .collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].meta.contains(r#""label":"chat""#));
        assert!(lines[0].meta.contains(r#""provider":"mock-provider""#));
        assert!(lines[0].meta.contains(r#""ms":0"#));
    });
}

#[test]
fn a_fully_cooled_chain_says_who_is_cooling_why_and_when_not_try_again_later() {
    world(|| async {
        let health = health();
        let worker = mock("opencode", "never");
        let writer = mock("opencode2", "never");
        health.record_quota_exhausted("opencode", "usage quota exhausted: Go usage limit exceeded");
        health.record_quota_exhausted(
            "opencode2",
            "usage quota exhausted: Go usage limit exceeded",
        );
        let error = ask(&chain(p![worker, writer], &health)).await.unwrap_err();
        assert!(
            error.message.contains(
                "All providers are in cooldown. Soonest capacity in 8h 0m. opencode: 8h 0m left (usage quota exhausted: Go usage limit exceeded); opencode2: "
            ),
            "{}",
            error.message
        );
        assert_eq!(worker.count(), 0);
    });
}

#[test]
fn falls_through_to_second_provider_on_failure() {
    world(|| async {
        let p1 = Scripted::failing("mock-provider", "API down");
        let p2 = mock("mock-provider", "fallback-response");
        let result = ask(&chain(p![p1, p2], &health())).await.unwrap();
        assert_eq!(text(&result), "fallback-response");
        assert_eq!(p1.count(), 1);
        assert_eq!(p2.count(), 1);
    });
}

fn served(result: &ProviderResponse) -> (String, Option<String>) {
    let by = result.served_by.clone().unwrap();
    (by.provider, by.model)
}

#[test]
fn stamps_the_sibling_that_served_when_the_assigned_member_is_in_cooldown() {
    world(|| async {
        let (p1, p2) = (mock("openai", "never"), mock("opencode2", "served"));
        let health = health();
        health.record_quota_exhausted("openai", "429 quota exhausted");
        assert!(!health.is_available("openai"));
        let chain = with(
            p![p1, p2],
            FallbackChainOptions {
                attempt_meta: metas(&[("openai", "gpt-5"), ("opencode2", "oc-large")]),
                ..FallbackChainOptions::default()
            },
            &health,
        );
        let result = ask(&chain).await.unwrap();
        assert_eq!(text(&result), "served");
        assert_eq!(p1.count(), 0, "the cooled member was called");
        assert_eq!(
            served(&result),
            ("opencode2".to_owned(), Some("oc-large".to_owned()))
        );
    });
}

#[test]
fn falls_back_to_the_members_own_name_when_no_attempt_metadata_was_supplied() {
    world(|| async {
        let p1 = Scripted::failing("a", "API down");
        let p2 = mock("b", "b-served");
        let result = ask(&chain(p![p1, p2], &health())).await.unwrap();
        assert_eq!(served(&result), ("b".to_owned(), None));
    });
}

#[test]
fn keeps_a_nested_chains_own_stamp_instead_of_naming_the_inner_chain() {
    world(|| async {
        let health = health();
        let inner1 = Scripted::failing("x", "down");
        let inner2 = mock("y", "from-y");
        let inner = chain(p![inner1, inner2], &health);
        let z = mock("z", "Mock response");
        let outer = chain(p![inner, z], &health);
        let result = ask(&outer).await.unwrap();
        assert_eq!(text(&result), "from-y");
        assert_eq!(served(&result).0, "y");
    });
}

#[test]
fn stamps_the_streaming_path_the_same_way() {
    world(|| async {
        let p1 = Scripted::failing("a", "down");
        let p2 = mock("b", "b-stream");
        let (result, _) = stream(&chain(p![p1, p2], &health()), None).await;
        assert_eq!(served(&result.unwrap()).0, "b");
    });
}

#[test]
fn does_not_poison_health_or_fall_over_when_the_external_signal_is_aborted_benign_cancel() {
    world(|| async {
        let controller = AbortController::new();
        controller.abort(AbortReason::Aborted);
        let p1 = Scripted::failing("p1", "This operation was aborted");
        let p2 = mock("p2", "should-not-reach");
        let health = health();
        let options = ProviderCallOptions {
            signal: Some(controller.signal().clone()),
            external_signal: Some(controller.signal().clone()),
            ..ProviderCallOptions::default()
        };
        assert!(
            ask_with(&chain(p![p1, p2], &health), options)
                .await
                .is_err()
        );
        assert_eq!(p1.count(), 1);
        assert_eq!(p2.count(), 0);
        assert!(health.get_entry("p1").is_none());
    });
}

#[test]
fn still_falls_over_and_records_failure_on_a_stall_when_the_external_signal_is_not_aborted() {
    world(|| async {
        let p1 = Scripted::failing("p1", "Streaming stalled after 60000ms");
        let p2 = mock("p2", "fallback-response");
        let health = health();
        let options = ProviderCallOptions {
            signal: Some(AbortController::new().signal().clone()),
            ..ProviderCallOptions::default()
        };
        let result = ask_with(&chain(p![p1, p2], &health), options)
            .await
            .unwrap();
        assert_eq!(text(&result), "fallback-response");
        assert_eq!(p2.count(), 1);
        assert!(said(&health, "p1", "lastError").contains("stalled"));
    });
}

/// A member that refuses a signal already aborted.
fn honours_signal(name: &'static str) -> Rc<Fake> {
    Fake::new(name, move |_, _, options| async move {
        if options.and_then(|o| o.signal).is_some_and(|s| s.aborted()) {
            return Err(AppError::new("This operation was aborted"));
        }
        Ok(response(&format!("{name}-ok")))
    })
}

#[test]
fn is_not_handed_to_the_siblings_when_the_watchdog_fires_mid_attempt() {
    world(|| async {
        let watchdog = Rc::new(AbortController::new());
        let external = AbortController::new();
        let stall = "Streaming did not start within 100ms (thinking model)";
        let abort = watchdog.clone();
        let p1 = Fake::new("deepseek", move |_, _, _| {
            abort.abort(AbortReason::Other(stall.into()));
            async move { Err(AppError::new(stall)) }
        });
        let (p2, p3) = (honours_signal("kimi"), honours_signal("groq"));
        let health = health();
        let options = ProviderCallOptions {
            signal: Some(AbortSignal::any(&[
                watchdog.signal().clone(),
                external.signal().clone(),
            ])),
            external_signal: Some(external.signal().clone()),
            ..ProviderCallOptions::default()
        };
        let (result, _) = stream(&chain(p![p1, p2, p3], &health), Some(options)).await;
        assert!(result.unwrap_err().message.contains("did not start within"));
        assert_eq!(p2.calls.get(), 0);
        assert_eq!(p3.calls.get(), 0);
        let charged: Vec<String> = health
            .get_all_entries()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(charged, ["deepseek"]);
        assert!(logged("warn", "trying next").is_empty());
    });
}

#[test]
fn asks_no_member_at_all_when_it_arrives_already_aborted() {
    world(|| async {
        let members = [
            honours_signal("a"),
            honours_signal("b"),
            honours_signal("c"),
        ];
        let health = health();
        let watchdog = AbortController::new();
        watchdog.abort(AbortReason::Aborted);
        let options = ProviderCallOptions {
            signal: Some(watchdog.signal().clone()),
            external_signal: Some(AbortController::new().signal().clone()),
            ..ProviderCallOptions::default()
        };
        let chain = chain(p![members[0], members[1], members[2]], &health);
        let error = ask_with(&chain, options).await.unwrap_err();
        assert_eq!(error.name, "AbortError");
        assert_eq!(error.message, "This operation was aborted");
        for member in &members {
            assert_eq!(member.calls.get(), 0);
        }
        assert!(health.get_all_entries().is_empty());
    });
}

#[test]
fn an_empty_first_answer_from_the_only_provider_is_retried_and_its_tokens_travel_as_auxiliaryusage_audit_03_4_d22()
 {
    world(|| async {
        let real = ProviderResponse {
            usage: Some(usage(5100.0, 20.0)),
            ..response("real-answer")
        };
        let p1 = Scripted::new(
            "only-provider",
            vec![Act::Answer(empty(5000.0)), Act::Answer(real)],
        );
        let result = ask(&chain(p![p1], &health())).await.unwrap();
        assert_eq!(text(&result), "real-answer");
        assert_eq!(p1.count(), 2);
        let spent = result.auxiliary_usage.unwrap();
        assert_eq!((spent.input_tokens, spent.output_tokens), (5000.0, 0.0));
        assert_eq!(result.usage.unwrap().input_tokens, 5100.0);
    });
}

#[test]
fn an_empty_answer_that_fell_over_rides_on_the_survivors_response_as_auxiliaryusage_codex_2026_09_17_5()
 {
    world(|| async {
        let p1 = Scripted::new("empty-provider", vec![Act::Answer(empty(5000.0))]);
        let p2 = mock("real-provider", "real-answer");
        let result = ask(&chain(p![p1, p2], &health())).await.unwrap();
        assert_eq!(text(&result), "real-answer");
        assert_eq!(result.auxiliary_usage.unwrap().input_tokens, 5000.0);
    });
}

#[test]
fn an_empty_answer_followed_by_a_thrown_retry_still_hangs_its_tokens_on_the_error_codex_2026_09_17_round_3()
 {
    world(|| async {
        let p1 = Scripted::new(
            "only-provider",
            vec![Act::Answer(empty(5000.0)), Act::fail("network reset")],
        );
        let error = ask(&chain(p![p1], &health())).await.unwrap_err();
        assert_eq!(error.spend.unwrap().usage.unwrap().input_tokens, 5000.0);
    });
}

#[test]
fn when_nothing_answers_the_error_carries_what_was_spent_codex_2026_09_17_5() {
    world(|| async {
        let p1 = Scripted::new("only-provider", vec![Act::Answer(empty(5000.0))]);
        let error = ask(&chain(p![p1], &health())).await.unwrap_err();
        assert_eq!(error.spend.unwrap().usage.unwrap().input_tokens, 10_000.0);
    });
}

#[test]
fn the_error_names_the_member_that_spent_the_lost_tokens_not_just_the_total_task_90() {
    world(|| async {
        let p1 = Scripted::new("DeepSeek (display label)", vec![Act::Answer(empty(5000.0))]);
        let chain = with(
            p![p1],
            FallbackChainOptions {
                attempt_meta: metas(&[("deepseek", "spender-model")]),
                ..FallbackChainOptions::default()
            },
            &health(),
        );
        let by = ask(&chain).await.unwrap_err().spend.unwrap().usage_by;
        assert_eq!(by.len(), 1);
        assert_eq!(by[0].provider, "deepseek");
        assert_eq!(by[0].model.as_deref(), Some("spender-model"));
        assert_eq!(by[0].usage.input_tokens, 10_000.0);
        let rates = sb_values::common::cost_model::resolve_cost_rates(&by[0].provider, None);
        assert_ne!(rates.source.as_str(), "fallback");
    });
}

#[test]
fn falls_over_to_the_next_provider_when_a_provider_returns_an_empty_response() {
    world(|| async {
        let p1 = Scripted::new(
            "empty-provider",
            vec![Act::Answer(ProviderResponse {
                usage: Some(usage(1.0, 0.0)),
                ..response("")
            })],
        );
        let p2 = mock("real-provider", "real-answer");
        let result = ask(&chain(p![p1, p2], &health())).await.unwrap();
        assert_eq!(text(&result), "real-answer");
        assert_eq!(p1.count(), 1);
        assert_eq!(p2.count(), 1);
    });
}

#[test]
fn returns_a_tool_call_response_with_empty_text_without_failing_over() {
    world(|| async {
        let call = ProviderResponse {
            tool_calls: vec![ToolCall {
                id: "t1".into(),
                name: "do_thing".to_owned().into(),
                input: Default::default(),
                provider_metadata: None,
            }],
            stop_reason: StopReason::ToolUse,
            ..response("")
        };
        let p1 = Scripted::new("toolcall-provider", vec![Act::Answer(call)]);
        let p2 = mock("p2", "should-not-reach");
        let result = ask(&chain(p![p1, p2], &health())).await.unwrap();
        assert_eq!(result.tool_calls.len(), 1);
        assert_eq!(p2.count(), 0);
    });
}

#[test]
fn tries_all_providers_and_throws_when_all_fail() {
    world(|| async {
        let p1 = Scripted::failing("provider-1", "P1 down");
        let p2 = Scripted::failing("provider-2", "P2 down");
        let p3 = Scripted::failing("provider-3", "P3 down");
        let error = ask(&chain(p![p1, p2, p3], &health())).await.unwrap_err();
        assert!(error.message.contains("All providers failed"));
        assert_eq!((p1.count(), p2.count(), p3.count()), (1, 1, 1));
    });
}

#[test]
fn names_itself_with_provider_chain() {
    world(|| async {
        let (p1, p2) = (mock("mock-provider", "a"), mock("mock-provider", "b"));
        let chain = chain(p![p1, p2], &health());
        assert_eq!(chain.name(), "chain(mock-provider→mock-provider)");
    });
}

#[test]
fn passes_all_arguments_to_providers() {
    world(|| async {
        let p1 = Fake::new("mock-provider", |_, _, _| async { Ok(response("ok")) });
        let tools = vec![ToolDefinition {
            name: "t".to_owned(),
            description: "d".to_owned(),
            input_schema: Default::default(),
        }];
        chain(p![p1], &health())
            .chat(
                &JsString::from("system-prompt"),
                user("test"),
                tools.clone(),
                None,
            )
            .await
            .unwrap();
        let seen = p1.seen.borrow();
        let (system, messages, got_tools, hooked) = &seen[0];
        assert_eq!(system, "system-prompt");
        assert_eq!(messages, &user("test"));
        assert_eq!(got_tools, &tools);
        assert!(hooked);
    });
}

#[test]
fn reports_healthy_when_a_fallback_provider_passes_healthcheck() {
    world(|| async {
        let (p1, p2) = (mock("mock-provider", "a"), mock("mock-provider", "b"));
        *p1.healthy.borrow_mut() = Some(Ok(false));
        *p2.healthy.borrow_mut() = Some(Ok(true));
        let chain = chain(p![p1, p2], &health());
        assert!(chain.health_check().unwrap().await.unwrap());
    });
}

/// The first member refuses with `message`, the second answers.
async fn refused_then(message: &str, first: &str, second: &str, answer: &str) -> (usize, usize) {
    let p1 = Scripted::failing(first, message);
    let p2 = mock(second, answer);
    let result = ask(&chain(p![p1, p2], &health())).await.unwrap();
    assert_eq!(text(&result), answer);
    (p1.count(), p2.count())
}

#[test]
fn falls_through_on_reasoning_content_400_error_instead_of_rethrowing() {
    world(|| async {
        let calls = refused_then(
            "400 Bad Request: reasoning_content is not allowed for this model",
            "mock-provider",
            "mock-provider",
            "fallback-ok",
        )
        .await;
        assert_eq!(calls, (1, 1));
    });
}

#[test]
fn falls_over_on_a_model_not_supported_modelerror_even_with_401_instead_of_treating_it_as_fatal() {
    world(|| async {
        let calls = refused_then(
            r#"OpenCode (Zen/Go) API error 401: {"type":"error","error":{"type":"ModelError","message":"Model opencode/stale-model-xyz is not supported"}}"#,
            "opencode",
            "openai",
            "openai-ok",
        )
        .await;
        assert_eq!(calls, (1, 1));
    });
}

#[test]
fn skips_a_provider_whose_subscription_rejects_its_model_and_lets_a_sibling_answer_without_churning_health()
 {
    world(|| async {
        let health = health();
        let p1 = Scripted::failing(
            "openai",
            "OpenAI The configured model \"gpt-5.2\" is not accepted by the ChatGPT/Codex subscription endpoint (HTTP 400). The 'gpt-5.2' model is not supported when using Codex with a ChatGPT account. Set the OpenAI model to a Codex-supported one (such as gpt-5.4) or switch OpenAI to API-key mode.",
        );
        let p2 = mock("deepseek", "deepseek-ok");
        let result = ask(&chain(p![p1, p2], &health)).await.unwrap();
        assert_eq!(text(&result), "deepseek-ok");
        assert_eq!(p2.count(), 1);
        assert!(health.get_entry("openai").is_none());
        assert!(health.is_available("openai"));
    });
}

#[test]
fn fails_over_when_a_model_refuses_the_request_for_its_own_context_length_codex_2026_09_12_ae_6() {
    world(|| async {
        let calls = refused_then(
            "HTTP 400 Bad Request: maximum context length exceeded",
            "openai",
            "deepseek",
            "roomier-ok",
        )
        .await;
        assert_eq!(calls.1, 1);
    });
}

#[test]
fn still_ends_the_chain_for_a_request_no_provider_could_serve() {
    world(|| async {
        let p1 = Scripted::failing("openai", "HTTP 400 invalid tool schema: tools[0].name");
        let p2 = mock("deepseek", "should-not-reach");
        let error = ask(&chain(p![p1, p2], &health())).await.unwrap_err();
        assert!(error.message.contains("invalid tool schema"));
        assert_eq!(p2.count(), 0);
    });
}

#[test]
fn fails_over_past_a_rejected_credential_and_benches_the_provider() {
    world(|| async {
        let p1 = Scripted::failing(
            "kimi",
            "Kimi API error 401: invalid_authentication: The API key is invalid or expired",
        );
        let p2 = mock("openai", "healthy-sibling");
        let health = health();
        let result = ask(&chain(p![p1, p2], &health)).await.unwrap();
        assert_eq!(text(&result), "healthy-sibling");
        assert_eq!(p2.count(), 1);
        assert!(!health.is_available("kimi"));
    });
}

#[test]
fn falls_back_to_a_later_provider_for_listmodels() {
    world(|| async {
        let (p1, p2) = (mock("mock-provider", "a"), mock("mock-provider", "b"));
        *p1.models.borrow_mut() = Some(Err(AppError::new("provider offline")));
        *p2.models.borrow_mut() = Some(Ok(vec!["kimi-for-coding".to_owned()]));
        let chain = chain(p![p1, p2], &health());
        assert_eq!(
            chain.list_models().unwrap().await.unwrap(),
            ["kimi-for-coding"]
        );
    });
}

#[test]
fn applies_long_cooldown_for_403_quota_errors_and_skips_the_provider_on_subsequent_calls() {
    world(|| async {
        let p1 = Scripted::failing(
            "kimi",
            "Kimi API error 403: You've reached your usage limit for this billing cycle",
        );
        let p2 = mock("openai", "openai-ok");
        let health = health();
        let chain = chain(p![p1, p2], &health);
        assert_eq!(text(&ask(&chain).await.unwrap()), "openai-ok");
        assert_eq!(p1.count(), 1);
        assert_eq!(said(&health, "kimi", "status"), "down");
        assert!(left(&health, "kimi") > 7.0 * 60.0 * 60.0 * 1000.0);
        assert_eq!(text(&ask(&chain).await.unwrap()), "openai-ok");
        assert_eq!(p1.count(), 1);
    });
}

#[test]
fn does_not_stack_an_existing_quota_cooldown_on_repeated_failures() {
    world(|| async {
        let health = health();
        let now = date_now();
        health.record_quota_exhausted("kimi", "403 quota exceeded");
        let first = number(&health, "kimi", "cooldownUntil");
        assert_eq!(first, now + 8.0 * 60.0 * 60.0 * 1000.0);
        health.record_quota_exhausted("kimi", "403 quota exceeded again");
        assert_eq!(number(&health, "kimi", "cooldownUntil"), first);
    });
}

#[test]
fn probes_recovering_provider_before_sending_real_traffic() {
    world(|| async {
        let health = health();
        let p1 = mock("recovering-provider", "from-p1");
        let chain = chain(p![p1], &health);
        recovering(&health, "recovering-provider").await;
        let result = ask(&chain).await.unwrap();
        let calls = p1.calls.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].system_prompt, PROBE);
        assert_eq!(calls[1].system_prompt, "sys");
        assert_eq!(text(&result), "from-p1");
    });
}

#[test]
fn waits_once_for_the_soonest_provider_to_recover_when_the_whole_chain_is_transiently_cooled() {
    world(|| async {
        let health = health();
        let p1 = mock("cooled-provider", "recovered-p1");
        let chain = chain(p![p1], &health);
        health.record_failure("cooled-provider", "transient 429");
        health.record_failure("cooled-provider", "transient 429");
        let ms = left(&health, "cooled-provider");
        sleep(ms - 80.0).await;
        assert!(!health.is_available("cooled-provider"));
        assert!(health.suggest_recovery_wait_ms(date_now(), None).is_some());
        let started = date_now();
        let result = ask(&chain).await.unwrap();
        assert_eq!(text(&result), "recovered-p1");
        assert!(p1.count() >= 1);
        // The wait and its slack.
        assert_eq!(date_now() - started, 90.0);
    });
}

#[test]
fn fails_fast_no_bounded_wait_when_the_soonest_recovery_is_beyond_the_window() {
    world(|| async {
        let health = health();
        let p1 = mock("down-provider", "Mock response");
        let chain = chain(p![p1], &health);
        // Five failures bench it far past the recovery window.
        fail_times(&health, "down-provider", 5);
        assert!(left(&health, "down-provider") > 60_000.0);
        assert!(health.suggest_recovery_wait_ms(date_now(), None).is_none());
        let started = date_now();
        let error = ask(&chain).await.unwrap_err();
        assert!(error.message.contains("cooldown"));
        assert_eq!(date_now(), started);
    });
}

#[test]
fn skips_provider_when_probe_fails() {
    world(|| async {
        let health = health();
        let p1 = Scripted::new(
            "broken-provider",
            vec![Act::fail("still broken"), Act::text("should-not-reach")],
        );
        let p2 = mock("healthy-backup", "from-p2");
        let chain = chain(p![p1, p2], &health);
        recovering(&health, "broken-provider").await;
        let result = ask(&chain).await.unwrap();
        assert_eq!(p1.count(), 1);
        assert_eq!(p2.count(), 1);
        assert_eq!(text(&result), "from-p2");
    });
}

#[test]
fn does_not_probe_healthy_providers() {
    world(|| async {
        let p1 = mock("healthy-provider", "from-p1");
        let result = ask(&chain(p![p1], &health())).await.unwrap();
        assert_eq!(p1.count(), 1);
        assert_eq!(p1.calls.borrow()[0].system_prompt, "sys");
        assert_eq!(text(&result), "from-p1");
    });
}

#[test]
fn records_overloaded_for_529_errors_with_extended_cooldown() {
    world(|| async {
        let p1 = Scripted::failing(
            "overloaded-prov",
            "MiniMax API error 529: server overloaded",
        );
        let p2 = mock("backup", "backup-ok");
        let health = health();
        let result = ask(&chain(p![p1, p2], &health)).await.unwrap();
        assert_eq!(text(&result), "backup-ok");
        assert_eq!(said(&health, "overloaded-prov", "status"), "down");
        assert!(left(&health, "overloaded-prov") > 4.0 * 60.0 * 1000.0);
    });
}

#[test]
fn probe_success_records_as_probe_kind_degraded_not_full_reset() {
    world(|| async {
        let health = health();
        let p1 = mock("recovering-prov", "recovered");
        let chain = chain(p![p1], &health);
        recovering(&health, "recovering-prov").await;
        ask(&chain).await.unwrap();
        assert_eq!(said(&health, "recovering-prov", "status"), "healthy");
    });
}

fn thinker(name: &str, thinks: bool, acts: Vec<Act>) -> Rc<Scripted> {
    let provider = Scripted::new(name, acts);
    provider.capabilities.borrow_mut().thinking_supported = Some(thinks);
    provider
}

const DISABLED: &str = "Auto-disabled thinking for single provider";

/// One thinking provider alone, failing with `message`: how often the chain turned
/// thinking off.
async fn alone(
    name: &str,
    thinks: bool,
    message: &str,
    disabled_before: bool,
) -> (String, usize, bool) {
    let p1 = thinker(name, thinks, vec![Act::fail(message)]);
    let health = health();
    if disabled_before {
        health.disable_thinking(name);
    }
    let error = ask(&chain(p![p1], &health)).await.unwrap_err();
    (
        error.message,
        logged("warn", DISABLED).len(),
        health.is_thinking_disabled(name),
    )
}

const PROXY_ABORT: &str = "upstream proxy abort: request timed out";

#[test]
fn abort_thinkingsupported_single_provider_disables_thinking_exactly_once() {
    world(|| async {
        let (error, times, disabled) = alone("kimi-single", true, PROXY_ABORT, false).await;
        assert!(error.contains("timed out during reasoning"), "{error}");
        assert_eq!((times, disabled), (1, true));
        assert!(
            logged("warn", DISABLED)[0]
                .meta
                .contains(r#""provider":"kimi-single""#)
        );
    });
}

#[test]
fn abort_cancel_in_message_not_classified_as_reasoning_timeout() {
    world(|| async {
        let (_, times, disabled) = alone("kimi-cancel", true, "request abort: cancel", false).await;
        assert_eq!((times, disabled), (0, false));
    });
}

#[test]
fn abort_task_interrupted_in_message_not_classified_as_reasoning_timeout() {
    world(|| async {
        let message = "task.interrupted abort signal received";
        let (_, times, disabled) = alone("kimi-interrupted", true, message, false).await;
        assert_eq!((times, disabled), (0, false));
    });
}

#[test]
fn abort_multi_provider_warning_may_log_but_disablethinking_is_not_called() {
    world(|| async {
        let p1 = thinker("kimi-multi", true, vec![Act::fail(PROXY_ABORT)]);
        let p2 = mock("openai-backup", "fallback-ok");
        let health = health();
        let result = ask(&chain(p![p1, p2], &health)).await.unwrap();
        assert_eq!(text(&result), "fallback-ok");
        assert!(!health.is_thinking_disabled("kimi-multi"));
        assert!(logged("warn", DISABLED).is_empty());
    });
}

#[test]
fn abort_thinkingsupported_false_not_classified_as_reasoning_timeout() {
    world(|| async {
        let (_, times, disabled) = alone("openai-no-thinking", false, PROXY_ABORT, false).await;
        assert_eq!((times, disabled), (0, false));
    });
}

#[test]
fn abort_already_disabled_disablethinking_is_idempotent_not_called_again() {
    world(|| async {
        let (_, times, disabled) = alone("kimi-idempotent", true, PROXY_ABORT, true).await;
        assert_eq!((times, disabled), (0, true));
    });
}

fn hanging(name: &str) -> Rc<Scripted> {
    Scripted::new(name, vec![Act::Hang])
}

#[test]
fn times_out_an_unresponsive_attempt_and_fails_over_to_a_healthy_provider() {
    world(|| async {
        let (hang, p2) = (hanging("hang"), mock("p2", "recovered"));
        let result = ask(&with(p![hang, p2], budget(50.0), &health()))
            .await
            .unwrap();
        assert_eq!(text(&result), "recovered");
        assert_eq!((hang.count(), p2.count()), (1, 1));
    });
}

#[test]
fn a_single_unresponsive_provider_fails_fast_instead_of_hanging_forever() {
    world(|| async {
        let hang = hanging("hang");
        let error = ask(&with(p![hang], budget(50.0), &health()))
            .await
            .unwrap_err();
        assert!(error.message.contains("no response within"));
    });
}

#[test]
fn counts_a_timed_out_attempt_as_a_provider_failure_trips_the_circuit_breaker() {
    world(|| async {
        let (hang, p2) = (hanging("hang"), mock("p2", "ok"));
        let health = health();
        ask(&with(p![hang, p2], budget(50.0), &health))
            .await
            .unwrap();
        assert!(said(&health, "hang", "lastError").contains("no response within"));
    });
}

#[test]
fn does_not_time_out_when_attempttimeoutms_is_0_disabled_back_compat() {
    world(|| async {
        let slow = Scripted::new("slow", vec![Act::after(80.0, Act::text("slow-ok"))]);
        let result = ask(&with(p![slow], budget(0.0), &health())).await.unwrap();
        assert_eq!(text(&result), "slow-ok");
    });
}

#[test]
fn does_not_kill_a_streaming_provider_after_its_first_chunk_long_healthy_stream() {
    world(|| async {
        let streamer = Scripted::streaming(
            "streamer",
            vec![Act::chunks(
                vec!["hi"],
                Act::after(120.0, Act::text("complete")),
            )],
        );
        let (result, chunks) = stream(&with(p![streamer], budget(40.0), &health()), None).await;
        assert_eq!(text(&result.unwrap()), "complete");
        assert!(chunks.contains(&"hi".to_owned()));
    });
}

type Notices = Rc<RefCell<Vec<(String, String)>>>;

fn notice(into: &Notices) -> Option<ModelNotice> {
    let into = into.clone();
    Some(Rc::new(move |provider: &str, model: &str| {
        into.borrow_mut()
            .push((provider.to_owned(), model.to_owned()));
    }))
}

fn silence(into: &Notices) -> Option<SilenceNotice> {
    let tell = notice(into)?;
    Some(Rc::new(move |provider, model| {
        tell(provider, model);
        Ok(())
    }))
}

#[test]
fn notifies_onmodelunresponsive_provider_model_when_an_attempt_times_out() {
    world(|| async {
        let (hang, p2) = (hanging("hang"), mock("p2", "ok"));
        let unresponsive: Notices = Rc::default();
        let chain = with(
            p![hang, p2],
            FallbackChainOptions {
                attempt_meta: metas(&[("opencode", "dead-model"), ("claude", "claude-x")]),
                on_model_unresponsive: silence(&unresponsive),
                ..budget(50.0)
            },
            &health(),
        );
        ask(&chain).await.unwrap();
        assert_eq!(
            *unresponsive.borrow(),
            [("opencode".to_owned(), "dead-model".to_owned())]
        );
    });
}

#[test]
fn notifies_onmodelresponsive_provider_model_on_a_successful_attempt() {
    world(|| async {
        let p1 = mock("p1", "ok");
        let responsive: Notices = Rc::default();
        let chain = with(
            p![p1],
            FallbackChainOptions {
                attempt_meta: metas(&[("opencode", "good-model")]),
                on_model_responsive: notice(&responsive),
                ..budget(5000.0)
            },
            &health(),
        );
        ask(&chain).await.unwrap();
        assert_eq!(
            *responsive.borrow(),
            [("opencode".to_owned(), "good-model".to_owned())]
        );
    });
}

#[test]
fn a_transient_429_then_success_completes_within_budget_instead_of_aborting_at_the_timeout_coherence()
 {
    world(|| async {
        let provider = Scripted::new(
            "opencode",
            vec![Act::backoff(429.0, 80.0, Act::text("after-429"))],
        );
        let result = ask(&with(p![provider], budget(40.0), &health()))
            .await
            .unwrap();
        assert_eq!(text(&result), "after-429");
        assert_eq!(provider.count(), 1);
    });
}

/// Reports a 429 backoff of 30 ms and then never answers.
fn throttled() -> Rc<Scripted> {
    Scripted::new("opencode", vec![Act::backoff(429.0, 30.0, Act::Hang)])
}

#[test]
fn classifies_a_429_backoff_that_exceeds_the_budget_as_rate_limited_not_unresponsive() {
    world(|| async {
        let p = throttled();
        let error = ask(&with(p![p], budget(40.0), &health()))
            .await
            .unwrap_err();
        assert!(
            error.message.contains("rate-limited (HTTP 429)"),
            "{}",
            error.message
        );
    });
}

#[test]
fn does_not_mark_a_rate_limited_model_unresponsive_no_auto_demote_for_429() {
    world(|| async {
        let p = throttled();
        let unresponsive: Notices = Rc::default();
        let chain = with(
            p![p],
            FallbackChainOptions {
                attempt_meta: metas(&[("opencode", "qwen")]),
                on_model_unresponsive: silence(&unresponsive),
                ..budget(40.0)
            },
            &health(),
        );
        let error = ask(&chain).await.unwrap_err();
        assert!(error.message.contains("rate-limited"));
        assert!(unresponsive.borrow().is_empty());
    });
}

#[test]
fn surfaces_a_terminal_rate_limited_message_when_429_retries_are_exhausted_by_the_provider() {
    world(|| async {
        let p = Scripted::failing(
            "opencode",
            "OpenCode (Zen/Go) rate-limited (HTTP 429): too many requests",
        );
        let error = ask(&with(p![p], budget(5000.0), &health()))
            .await
            .unwrap_err();
        assert!(error.message.contains("rate-limited (HTTP 429)"));
    });
}

#[test]
fn a_genuinely_silent_endpoint_no_429_no_bytes_still_times_out_as_unresponsive_protection_intact() {
    world(|| async {
        let silent = hanging("dead");
        let error = ask(&with(p![silent], budget(40.0), &health()))
            .await
            .unwrap_err();
        assert!(error.message.contains("no response within"));
    });
}

const RETRY_AFTER_MS: f64 = 279_094_000.0;

fn quota_error(name: &str, message: &str, retry_after_ms: f64) -> AppError {
    AppError {
        name: "QuotaExhaustedError".to_owned(),
        class: Some(ErrorClass::QuotaExhausted { retry_after_ms }),
        ..AppError::new(message.replace("{name}", name))
    }
}

fn quota_exhausted(name: &str) -> Rc<Scripted> {
    Scripted::new(
        name,
        vec![Act::Fail(quota_error(
            name,
            "{name} usage quota exhausted (resets in ~3d): Weekly usage limit reached. Resets in 3 days.",
            RETRY_AFTER_MS,
        ))],
    )
}

#[test]
fn cools_the_quota_blocked_provider_down_and_immediately_tries_the_next_provider() {
    world(|| async {
        let (a, b) = (quota_exhausted("opencode"), mock("openai", "from-b"));
        let health = health();
        let result = ask(&chain(p![a, b], &health)).await.unwrap();
        assert_eq!(text(&result), "from-b");
        assert_eq!((a.count(), b.count()), (1, 1));
        assert_eq!(left(&health, "opencode"), RETRY_AFTER_MS);
        assert!(!health.is_available("opencode"));
        assert!(health.is_available("openai"));
    });
}

#[test]
fn does_not_auto_demote_the_quota_blocked_provider_as_unresponsive_it_answered_with_a_429() {
    world(|| async {
        let (a, b) = (quota_exhausted("opencode"), mock("openai", "from-b"));
        let unresponsive: Notices = Rc::default();
        let chain = with(
            p![a, b],
            FallbackChainOptions {
                attempt_meta: metas(&[("opencode", "deepseek"), ("openai", "gpt")]),
                on_model_unresponsive: silence(&unresponsive),
                ..FallbackChainOptions::default()
            },
            &health(),
        );
        ask(&chain).await.unwrap();
        assert!(unresponsive.borrow().is_empty());
    });
}

#[test]
fn surfaces_a_distinct_quota_terminal_when_the_quota_blocked_provider_is_the_only_one() {
    world(|| async {
        let a = quota_exhausted("opencode");
        let error = ask(&chain(p![a], &health())).await.unwrap_err();
        let (_, after) = error.message.split_once("usage quota exhausted").unwrap();
        assert!(after.contains("no available provider"));
    });
}

#[test]
fn classifies_a_flattened_plain_error_quota_message_as_a_hard_stop_too() {
    world(|| async {
        let a = Scripted::failing(
            "opencode",
            "OpenCode (Zen/Go) usage quota exhausted (resets in ~3d)",
        );
        let b = mock("openai", "from-b");
        let health = health();
        let result = ask(&chain(p![a, b], &health)).await.unwrap();
        assert_eq!(text(&result), "from-b");
        assert_eq!(left(&health, "opencode"), 3.0 * 86_400_000.0);
        assert!(!health.is_available("opencode"));
    });
}

#[test]
fn does_not_append_the_fallbacks_full_text_after_a_partial_stream_was_delivered() {
    world(|| async {
        let broken = Scripted::streaming(
            "broken",
            vec![Act::chunks(
                vec!["partial ans"],
                Act::fail("HTTP 500 upstream connect error"),
            )],
        );
        let healthy = mock("mock-provider", "complete answer");
        let (result, chunks) = stream(&chain(p![broken, healthy], &health()), None).await;
        assert!(
            result
                .unwrap_err()
                .message
                .contains("upstream connect error")
        );
        assert_eq!(chunks, ["partial ans"]);
        assert_eq!(healthy.count(), 0);
    });
}

#[test]
fn still_fails_over_when_nothing_was_delivered_yet_first_response_failure() {
    world(|| async {
        let silent = Scripted::streaming(
            "silent",
            vec![Act::fail("HTTP 503 temporarily unavailable")],
        );
        let healthy = mock("mock-provider", "from-fallback");
        let (result, chunks) = stream(&chain(p![silent, healthy], &health()), None).await;
        assert_eq!(text(&result.unwrap()), "from-fallback");
        assert!(chunks.is_empty());
    });
}

#[test]
fn still_fails_over_when_only_empty_heartbeat_chunks_were_delivered_prv_2() {
    world(|| async {
        let thinker = Scripted::streaming(
            "thinker",
            vec![Act::chunks(
                vec!["", ""],
                Act::fail("DeepSeek API error 500: internal error"),
            )],
        );
        let healthy = mock("mock-provider", "from-fallback");
        let (result, chunks) = stream(&chain(p![thinker, healthy], &health()), None).await;
        assert_eq!(text(&result.unwrap()), "from-fallback");
        assert_eq!(chunks, ["", ""]);
        assert_eq!(healthy.count(), 1);
    });
}

#[test]
fn judges_each_attempt_by_its_own_output_a_sibling_that_fails_before_streaming_still_fails_over_providers_3()
 {
    world(|| async {
        let mut reasoning = response("<think>let me consider the plan...");
        reasoning.stop_reason = StopReason::MaxTokens;
        reasoning.usage = Some(usage(10.0, 10.0));
        let thinker = Scripted::streaming(
            "thinker",
            vec![Act::chunks(
                vec!["<think>let me consider ", "the plan..."],
                Act::Answer(reasoning),
            )],
        );
        let fails_first =
            Scripted::streaming("kimi", vec![Act::fail("Kimi API error 500: internal")]);
        let healthy = mock("groq", "C answer");
        let (result, _) = stream(&chain(p![thinker, fails_first, healthy], &health()), None).await;
        assert_eq!(text(&result.unwrap()), "C answer");
        assert_eq!(fails_first.count(), 1);
        assert!(fails_first.calls.borrow()[0].streamed);
        assert_eq!(healthy.count(), 1);
    });
}

#[test]
fn records_the_failed_providers_health_before_refusing_to_fail_over() {
    world(|| async {
        let broken = Scripted::streaming(
            "broken",
            vec![Act::chunks(vec!["half"], Act::fail("stream reset by peer"))],
        );
        let health = health();
        let (result, _) = stream(&chain(p![broken], &health), None).await;
        assert!(result.unwrap_err().message.contains("stream reset by peer"));
        assert!(said(&health, "broken", "lastError").contains("stream reset"));
    });
}

/// A chain whose first member's quota bench has just run out, so it is probed.
async fn recovering_chain(
    probe_error: AppError,
) -> (
    Rc<FallbackChainProvider>,
    Rc<Scripted>,
    Rc<Scripted>,
    ProviderHealthRegistry,
) {
    let p1 = Scripted::new("quota-dead", vec![Act::Fail(probe_error)]);
    let p2 = mock("healthy-backup", "from-p2");
    let health = health();
    let chain = chain(p![p1, p2], &health);
    health.record_quota_exhausted("quota-dead", "HTTP 403: quota exceeded");
    let ms = left(&health, "quota-dead");
    sleep(ms + 1_000.0).await;
    assert!(health.is_recovering("quota-dead"));
    (chain, p1, p2, health)
}

const SEVEN_HOURS: f64 = 7.0 * 60.0 * 60.0 * 1000.0;

#[test]
fn a_probe_answered_with_403_quota_re_benches_the_provider_for_the_quota_cooldown_8h_not_30s() {
    world(|| async {
        let error = AppError::new("HTTP 403: quota exceeded for this billing cycle");
        let (chain, p1, p2, health) = recovering_chain(error).await;
        assert_eq!(text(&ask(&chain).await.unwrap()), "from-p2");
        assert_eq!((p1.count(), p2.count()), (1, 1));
        assert_eq!(said(&health, "quota-dead", "status"), "down");
        assert!(left(&health, "quota-dead") > SEVEN_HOURS);
    });
}

#[test]
fn a_probe_answered_with_401_benches_the_provider_for_the_session_credential_class() {
    world(|| async {
        let (chain, _, _, health) =
            recovering_chain(AppError::new("HTTP 401: invalid_api_key")).await;
        ask(&chain).await.unwrap();
        assert_eq!(said(&health, "quota-dead", "status"), "down");
        assert!(left(&health, "quota-dead") > SEVEN_HOURS);
    });
}

#[test]
fn a_probe_answered_with_429_gets_the_overload_cooldown_minutes_not_the_30s_degraded_one() {
    world(|| async {
        let (chain, _, _, health) =
            recovering_chain(AppError::new("rate-limited (HTTP 429)")).await;
        ask(&chain).await.unwrap();
        assert_eq!(said(&health, "quota-dead", "status"), "down");
        assert!(left(&health, "quota-dead") > 4.0 * 60.0 * 1000.0);
    });
}

#[test]
fn names_the_failed_probes_and_carries_the_last_probe_error_instead_of_blaming_a_cooldown() {
    world(|| async {
        let health = health();
        let p1 = Scripted::failing("openai", "HTTP 401: invalid_api_key");
        let p2 = Scripted::failing("opencode", "HTTP 401: invalid_api_key");
        let chain = chain(p![p1, p2], &health);
        fail_times(&health, "openai", 5);
        fail_times(&health, "opencode", 5);
        let ms = left(&health, "openai").max(left(&health, "opencode"));
        sleep(ms + 1_000.0).await;
        assert!(health.is_recovering("openai") && health.is_recovering("opencode"));
        let message = ask(&chain).await.unwrap_err().message;
        assert!(message.starts_with("All providers failed or unavailable."));
        let lower = message.to_ascii_lowercase();
        assert!(lower.contains("recovery probe"));
        assert!(message.contains("401"));
        assert!(!lower.contains("try again later"));
        assert_eq!((p1.count(), p2.count()), (1, 1));
    });
}

/// A provider whose every call waits for the gate.
fn gated(name: &'static str, gate: &Task<()>, probe_budget: Option<f64>) -> Rc<Fake> {
    let gate = gate.clone();
    let mut fake = Fake::new(name, move |_, _, _| {
        let gate = gate.clone();
        async move {
            gate.await;
            Ok(response("ok"))
        }
    });
    if let Some(inner) = Rc::get_mut(&mut fake) {
        inner.capabilities.first_response_timeout_ms = probe_budget;
    }
    fake
}

#[test]
fn a_call_that_arrives_while_another_call_is_probing_waits_for_the_probe_then_sends_real_traffic() {
    world(|| async {
        let health = health();
        let gate: Task<()> = Task::pending();
        let p1 = gated("solo", &gate, None);
        let chain = chain(p![p1], &health);
        recovering(&health, "solo").await;
        let first = begin(&chain, None);
        set_immediate().await;
        let second = begin(&chain, None);
        sleep(30.0).await;
        assert!(!second.is_settled());
        assert_eq!(p1.calls.get(), 1);
        gate.settle(());
        assert_eq!(text(&first.await.unwrap()), "ok");
        assert_eq!(text(&second.await.unwrap()), "ok");
        assert_eq!(p1.calls.get(), 3);
    });
}

#[test]
fn a_waiter_whose_probe_fails_is_told_the_probe_failed_not_that_it_measured_nothing() {
    world(|| async {
        let health = health();
        let p1 = Fake::new("solo-fail", |_, system, _| async move {
            if system == PROBE {
                sleep(30.0).await;
                return Err(AppError::new("HTTP 503"));
            }
            Ok(response("ok"))
        });
        let chain = chain(p![p1], &health);
        recovering(&health, "solo-fail").await;
        let calls = [begin(&chain, None), begin(&chain, None)];
        let mut messages = Vec::new();
        for call in calls {
            messages.push(call.await.unwrap_err().message);
        }
        assert!(!messages.iter().any(|m| m.contains("measured nothing")));
        assert!(messages.iter().any(|m| {
            m.contains("did not clear it") || m.contains("failed the recovery probe")
        }));
    });
}

/// Aborts 20 ms from now.
fn cancel_in_20() -> ProviderCallOptions {
    let controller = AbortController::new();
    let signal = controller.signal().clone();
    sb_rt::set_timeout(20.0, move || controller.abort(AbortReason::Aborted));
    ProviderCallOptions {
        external_signal: Some(signal),
        ..ProviderCallOptions::default()
    }
}

#[test]
fn a_waiter_stops_waiting_when_its_own_call_is_aborted() {
    world(|| async {
        let health = health();
        let never: Task<()> = Task::pending();
        let p1 = gated("solo-abort", &never, None);
        let chain = chain(p![p1], &health);
        recovering(&health, "solo-abort").await;
        let _prober = begin(&chain, None);
        set_immediate().await;
        let error = ask_with(&chain, cancel_in_20()).await.unwrap_err();
        assert!(
            error
                .message
                .contains("Aborted while waiting for the recovery probe")
        );
    });
}

#[test]
fn the_call_running_the_probe_stops_waiting_when_it_is_aborted_and_the_probe_still_gives_its_verdict_prv_17()
 {
    world(|| async {
        let health = health();
        let gate: Task<()> = Task::pending();
        let p1 = gated("solo-prober-abort", &gate, Some(5_000.0));
        let chain = chain(p![p1], &health);
        recovering(&health, "solo-prober-abort").await;
        let started = date_now();
        let error = ask_with(&chain, cancel_in_20()).await.unwrap_err();
        assert!(error.message.contains("Aborted during the recovery probe"));
        assert!(date_now() - started < 1_000.0);
        assert!(health.is_recovering("solo-prober-abort"));
        assert_eq!(said(&health, "solo-prober-abort", "status"), "down");
        gate.settle(());
        set_immediate().await;
        assert_eq!(said(&health, "solo-prober-abort", "status"), "degraded");
    });
}

#[test]
fn a_probe_that_fails_on_a_hard_quota_stop_honors_the_providers_retry_after() {
    world(|| async {
        let three_days = 3.0 * 24.0 * 60.0 * 60.0 * 1000.0;
        let error = quota_error(
            "quota-dead",
            "usage quota exhausted; resets in ~3d",
            three_days,
        );
        let (chain, _, _, health) = recovering_chain(error).await;
        ask(&chain).await.unwrap();
        assert_eq!(said(&health, "quota-dead", "status"), "down");
        assert!(left(&health, "quota-dead") > 2.0 * 24.0 * 60.0 * 60.0 * 1000.0);
    });
}

const NOW: f64 = 1_700_000_000_000.0;

fn cooling(entries: &[(&str, f64, &str)], names: &[&str]) -> String {
    let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
    describe_cooling_chain(
        &names,
        |name| {
            let (_, ms, error) = entries.iter().find(|e| e.0 == name)?;
            let text = format!(r#"{{"cooldownUntil":{},"lastError":"{error}"}}"#, NOW + ms);
            Some(json::parse(&text).unwrap())
        },
        NOW,
    )
    .unwrap()
}

#[test]
fn names_each_members_cause_and_expiry_and_the_soonest_capacity() {
    world(|| async {
        let said = cooling(
            &[
                (
                    "worker",
                    7_200_000.0,
                    "usage quota exhausted: Go usage limit exceeded",
                ),
                ("writer", 90_000.0, "429 rate limited"),
            ],
            &["worker", "writer"],
        );
        assert!(said.contains("Soonest capacity in 2m"), "{said}");
        assert!(
            said.contains("worker: 2h 0m left (usage quota exhausted: Go usage limit exceeded)")
        );
        assert!(said.contains("writer: 2m left (429 rate limited)"));
    });
}

#[test]
fn says_a_member_has_no_recorded_cooldown_rather_than_inventing_a_wait() {
    world(|| async {
        let said = cooling(&[], &["worker"]);
        assert_eq!(said, "worker: no cooldown recorded");
        assert!(!said.contains("Soonest"));
    });
}

#[test]
fn keeps_a_secret_out_of_the_cause_it_quotes() {
    world(|| async {
        let key = ["sk-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
        let cause = format!("401 for key {key}");
        let said = cooling(&[("worker", 60_000.0, &cause)], &["worker"]);
        assert!(!said.contains(&key), "{said}");
        assert!(said.contains("1m left"));
    });
}

/// The cooldown one failing seat earns when the chain lists it `members` times.
async fn cooldown_after(members: usize, message: &str) -> f64 {
    let seat = Scripted::failing("opencode", message);
    let health = health();
    let listed: Members = (0..members)
        .map(|_| seat.clone() as Rc<dyn IAIProvider>)
        .collect();
    let chain = chain(listed, &health);
    assert_eq!(chain.provider_count(), Some(1));
    assert!(ask(&chain).await.is_err());
    left(&health, "opencode")
}

#[test]
fn cools_for_s_as_long_as_the_seat_alone() {
    world(|| async {
        for message in [
            "API error 503: overloaded",
            "API error 429: rate-limited",
            "API error 403: usage quota exceeded",
        ] {
            let alone = cooldown_after(1, message).await;
            assert_eq!(cooldown_after(2, message).await, alone, "{message}");
        }
    });
}

#[test]
fn is_named_once_when_the_whole_chain_is_cooling() {
    world(|| async {
        let seat = mock("opencode", "never");
        let health = health();
        health.record_quota_exhausted("opencode", "usage quota exhausted");
        let message = ask(&chain(p![seat, seat], &health))
            .await
            .unwrap_err()
            .message;
        assert_eq!(message.matches("opencode: ").count(), 1, "{message}");
    });
}
