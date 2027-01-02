//! `first-response-budget.test.ts`, `fallback-chain-probe-billing.test.ts`,
//! `fallback-chain-vision.test.ts`, `stall-survives-once.test.ts`, `free-tier-limit.test.ts`
//! and `provider-ready-log.test.ts`.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::chain::*;
use sb_budget::agents::providers::billed_call::{
    OwnerlessBilling, ProviderCallBilling, ProviderUsageLedger, billed_chat,
    install_provider_usage_ledger,
};
use sb_budget::budget::budget_types::BudgetSource;
use sb_contracts::AppError;
use sb_contracts::agents::providers::billed_call::ServedUsage;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, TokenUsage,
    ToolDefinition, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_js::json::Value;
use sb_providers::agents::providers::fallback_chain::{
    ChainAttemptMeta, FallbackChainOptions, FallbackChainProvider,
};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::opencode;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_registry::{
    ChainOverrides, ProviderCredential, build_provider_chain,
};
use sb_rt::{AbortController, AbortReason, Task, date_now, set_timeout, sleep, start};

type Members = Vec<Rc<dyn IAIProvider>>;

macro_rules! p {
    ($($member:expr),+ $(,)?) => {
        vec![$($member.clone() as Rc<dyn IAIProvider>),+]
    };
}

fn chain_of(
    members: Members,
    attempt_timeout_ms: Option<f64>,
    attempt_meta: Vec<ChainAttemptMeta>,
    health: &ProviderHealthRegistry,
) -> Rc<FallbackChainProvider> {
    let options = FallbackChainOptions {
        attempt_timeout_ms,
        attempt_meta,
        ..FallbackChainOptions::default()
    };
    Rc::new(FallbackChainProvider::new(members, options, health).unwrap())
}

async fn chat(
    chain: &FallbackChainProvider,
    messages: Vec<ConversationMessage>,
) -> Result<ProviderResponse, AppError> {
    chain
        .chat(&JsString::from("sys"), messages, Vec::new(), None)
        .await
}

fn left(health: &ProviderHealthRegistry, name: &str) -> f64 {
    let entry = health.get_entry(name).unwrap().0;
    match &entry {
        Value::Object(o) => match o.get("cooldownUntil") {
            Some(Value::Number(n)) => *n - date_now(),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

async fn recovering(health: &ProviderHealthRegistry, name: &str) {
    for _ in 0..5 {
        health.record_failure(name, "timeout");
    }
    let ms = left(health, name);
    sleep(ms + 1_000.0).await;
    assert!(health.is_recovering(name));
}

// ─── first-response-budget.test.ts ──────────────────────────────────────────

/// A provider that never answers, so only the budget decides when it fails. With
/// `honours_abort` it rejects when its signal aborts.
struct Silent {
    name: &'static str,
    declared: Option<f64>,
    honours_abort: bool,
}

fn silent(name: &'static str, declared: Option<f64>) -> Rc<Silent> {
    Rc::new(Silent {
        name,
        declared,
        honours_abort: false,
    })
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Silent {
    fn name(&self) -> String {
        self.name.to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            first_response_timeout_ms: self.declared,
            ..caps()
        }
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let never: Task<()> = Task::pending();
        if let Some(signal) = options.and_then(|o| o.signal)
            && self.honours_abort
        {
            let aborted = never.clone();
            signal.add_listener(move |_| {
                aborted.settle(());
                Ok(())
            });
        }
        never.await;
        Err(AppError::new("The operation was aborted due to timeout"))
    }
}

/// The budget a silent provider ran out of, as the error it earned says it.
async fn budget_for(chain_ms: f64, declared: Option<f64>) -> String {
    let health = health();
    let provider = silent("Silent", declared);
    let other = Scripted::answering("other", "ok");
    let chain = chain_of(p![provider, other], Some(chain_ms), Vec::new(), &health);
    chat(&chain, user("hi")).await.unwrap();
    let line = logged("info", "Provider call failed").pop().unwrap();
    let (_, rest) = line.meta.split_once("within ").unwrap();
    rest.split_once("ms").unwrap().0.to_owned()
}

#[test]
fn uses_the_chains_when_the_provider_declares_none() {
    world(|| async {
        assert_eq!(budget_for(90_000.0, None).await, "90000");
    });
}

#[test]
fn uses_the_providers_when_it_declares_one() {
    world(|| async {
        assert_eq!(budget_for(90_000.0, Some(300_000.0)).await, "300000");
    });
}

#[test]
fn lets_a_provider_ask_for_less_not_only_more() {
    world(|| async {
        assert_eq!(budget_for(90_000.0, Some(5_000.0)).await, "5000");
    });
}

#[test]
fn falls_back_to_the_chain_rather_than_disabling_the_protection() {
    world(|| async {
        for nonsense in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(budget_for(90_000.0, Some(nonsense)).await, "90000");
        }
    });
}

#[test]
fn survives_a_provider_with_no_capabilities_at_all() {
    world(|| async {
        struct Bare;
        #[async_trait::async_trait(?Send)]
        impl IAIProvider for Bare {
            fn name(&self) -> String {
                "Bare".to_owned()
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
                let never: Task<()> = Task::pending();
                never.await;
                Err(AppError::new("unreachable"))
            }
        }
        let bare = Rc::new(Bare);
        let other = Scripted::answering("other", "ok");
        let chain = chain_of(p![bare, other], Some(90_000.0), Vec::new(), &health());
        let started = date_now();
        chat(&chain, user("hi")).await.unwrap();
        assert_eq!(date_now() - started, 90_000.0);
    });
}

#[test]
fn is_the_providers_so_the_number_reported_is_the_one_that_ran_out() {
    world(|| async {
        let provider = silent("Silent", Some(300_000.0));
        let chain = chain_of(p![provider], Some(90_000.0), Vec::new(), &health());
        let call = start(async move { chat(&chain, user("hi")).await });
        sleep(120_000.0).await;
        assert!(!call.is_settled());
        sleep(700_000.0).await;
        assert!(call.await.unwrap_err().message.contains("300000ms"));
    });
}

fn declared_by_opencode(override_ms: Option<&str>) -> f64 {
    let mut deps = ProviderDeps {
        env: Default::default(),
        ..ProviderDeps::default()
    };
    if let Some(raw) = override_ms {
        deps.env = sb_log::runtime_paths::Env::from([(
            "OPENCODE_FIRST_RESPONSE_TIMEOUT_MS".to_owned(),
            raw.to_owned(),
        )])
        .into();
    }
    let provider = opencode::new(
        "key",
        "some-model",
        "https://example.test",
        "OpenCode",
        deps,
    )
    .unwrap();
    provider.capabilities().first_response_timeout_ms.unwrap()
}

#[test]
fn asks_for_more_than_the_chains_90s_because_its_queue_exceeds_it() {
    world(|| async {
        assert!(declared_by_opencode(None) > 90_000.0);
    });
}

#[test]
fn can_be_traded_back_for_faster_failover() {
    world(|| async {
        assert_eq!(declared_by_opencode(Some("20000")), 20_000.0);
    });
}

#[test]
fn keeps_the_measured_default_when_the_override_is_nonsense() {
    world(|| async {
        for bad in ["", "   ", "abc", "0", "-5"] {
            assert_eq!(declared_by_opencode(Some(bad)), declared_by_opencode(None));
        }
    });
}

/// How long the recovery probe of a provider that never answers lasts.
async fn probe_budget(declared: Option<f64>) -> f64 {
    let health = health();
    let provider = Rc::new(Silent {
        name: "Slow",
        declared,
        honours_abort: true,
    });
    let chain = chain_of(p![provider], Some(600_000.0), Vec::new(), &health);
    recovering(&health, "Slow").await;
    let started = date_now();
    assert!(chat(&chain, user("hi")).await.is_err());
    date_now() - started
}

#[test]
fn believes_what_the_provider_said_it_needs() {
    world(|| async {
        assert_eq!(probe_budget(Some(300_000.0)).await, 300_000.0);
    });
}

#[test]
fn is_never_stricter_than_the_call_it_gates() {
    world(|| async {
        assert!(probe_budget(Some(300_000.0)).await >= 300_000.0);
    });
}

#[test]
fn keeps_the_historical_15s_for_a_provider_that_declared_nothing() {
    world(|| async {
        assert_eq!(probe_budget(None).await, 15_000.0);
    });
}

#[test]
fn falls_back_rather_than_trusting_a_nonsense_declaration() {
    world(|| async {
        for nonsense in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(probe_budget(Some(nonsense)).await, 15_000.0, "{nonsense}");
        }
    });
}

#[test]
fn aborts_the_probe_on_the_providers_own_deadline_not_a_hardcoded_one() {
    world(|| async {
        assert!(probe_budget(Some(200.0)).await < 4_000.0);
    });
}

// ─── fallback-chain-probe-billing.test.ts ───────────────────────────────────

/// What reached the process ledger: the usage, the purpose and the budget source.
#[derive(Default)]
struct Ledger(RefCell<Vec<(ServedUsage, String, Option<BudgetSource>)>>);

impl ProviderUsageLedger for Ledger {
    fn record(&self, served: ServedUsage, billing: &ProviderCallBilling) -> Result<(), AppError> {
        let source = match billing {
            ProviderCallBilling::Ownerless(b) => Some(b.ownerless),
            ProviderCallBilling::Run(_) => None,
        };
        self.0
            .borrow_mut()
            .push((served, billing.purpose().to_owned(), source));
        Ok(())
    }
}

fn ledger() -> Rc<Ledger> {
    let ledger: Rc<Ledger> = Rc::default();
    install_provider_usage_ledger(Some(ledger.clone()));
    ledger
}

fn reply(text: &str, input: f64, output: f64) -> Act {
    Act::Answer(ProviderResponse {
        usage: Some(usage(input, output)),
        ..response(text)
    })
}

fn spent(message: &str, input: f64) -> AppError {
    let mut error = AppError::new(message);
    error.spend = Some(Box::new(sb_contracts::CarriedUsage {
        usage: Some(usage(input, 0.0)),
        usage_by: Vec::new(),
    }));
    error
}

fn counts(usage: &TokenUsage) -> (f64, f64, f64) {
    (usage.input_tokens, usage.output_tokens, usage.total_tokens)
}

#[test]
fn the_probes_tokens_reach_metrics_the_rate_limiter_and_the_cost_ledger_once_the_real_reply_is_left_to_its_consumer()
 {
    world(|| async {
        let ledger = ledger();
        let health = health();
        let member = Scripted::new(
            "deepseek",
            vec![
                reply("OK", 12.0, 2.0),
                reply("the real answer", 4_000.0, 300.0),
            ],
        );
        recovering(&health, "deepseek").await;
        let chain = chain_of(p![member], None, Vec::new(), &health);
        let answer = chat(&chain, user("hi")).await.unwrap();
        assert_eq!(member.calls.borrow()[0].system_prompt, "Reply with OK");
        assert_eq!(answer.text.to_string_lossy(), "the real answer");
        let booked = ledger.0.borrow();
        assert_eq!(booked.len(), 1);
        let (served, purpose, source) = &booked[0];
        assert_eq!(counts(&served.usage), (12.0, 2.0, 14.0));
        assert_eq!(purpose, "provider-health-probe");
        assert_eq!(*source, Some(BudgetSource::Daemon));
    });
}

#[test]
fn the_probe_is_booked_under_the_members_seat_and_model_so_a_free_one_books_nothing() {
    world(|| async {
        let ledger = ledger();
        let health = health();
        let member = Scripted::new(
            "OpenCode (Zen/Go)",
            vec![
                reply("OK", 1000.0, 2000.0),
                reply("the real answer", 1.0, 1.0),
            ],
        );
        recovering(&health, "OpenCode (Zen/Go)").await;
        let meta = vec![ChainAttemptMeta {
            provider: "opencode".to_owned(),
            model: "some-model-free".to_owned(),
            newcomer: None,
        }];
        let chain = chain_of(p![member], None, meta, &health);
        chat(&chain, user("hi")).await.unwrap();
        let booked = ledger.0.borrow();
        assert_eq!(booked.len(), 1);
        let served = &booked[0].0;
        assert_eq!(counts(&served.usage), (1000.0, 2000.0, 3000.0));
        assert_eq!(served.provider, "opencode");
        assert_eq!(served.model.as_deref(), Some("some-model-free"));
    });
}

#[test]
fn a_probe_that_throws_after_spending_bills_what_it_spent() {
    world(|| async {
        let ledger = ledger();
        let health = health();
        let member = Scripted::new("deepseek", vec![Act::Fail(spent("upstream 500", 9.0))]);
        let fallback = Scripted::new("kimi", vec![reply("from the fallback", 50.0, 5.0)]);
        recovering(&health, "deepseek").await;
        let chain = chain_of(p![member, fallback], None, Vec::new(), &health);
        let answer = chat(&chain, user("hi")).await.unwrap();
        assert_eq!(answer.text.to_string_lossy(), "from the fallback");
        let booked = ledger.0.borrow();
        assert_eq!(booked.len(), 1);
        assert_eq!(counts(&booked[0].0.usage), (9.0, 0.0, 9.0));
    });
}

/// Aborts the caller's signal during its one call, then fails having spent tokens.
struct AbortsThenFails {
    caller: AbortController,
    calls: Cell<usize>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for AbortsThenFails {
    fn name(&self) -> String {
        "deepseek".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        caps()
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.calls.set(self.calls.get() + 1);
        self.caller.abort(AbortReason::Aborted);
        Err(spent("upstream 500", 9.0))
    }
}

#[test]
fn a_failed_probes_spend_is_billed_once_not_again_by_the_caller_when_the_chain_rethrows_it_qa_72() {
    world(|| async {
        let ledger = ledger();
        let health = health();
        let member = Rc::new(AbortsThenFails {
            caller: AbortController::new(),
            calls: Cell::new(0),
        });
        let fallback = Scripted::new("kimi", vec![reply("never reached", 50.0, 5.0)]);
        recovering(&health, "deepseek").await;
        let chain = chain_of(p![member, fallback], None, Vec::new(), &health);
        let error = billed_chat(
            chain,
            ProviderCallBilling::Ownerless(OwnerlessBilling {
                purpose: "chat".to_owned(),
                ownerless: BudgetSource::Chat,
                campaign_id: None,
                served: None,
            }),
            JsString::from("sys"),
            user("hi"),
            Vec::new(),
            Some(ProviderCallOptions {
                signal: Some(member.caller.signal().clone()),
                ..ProviderCallOptions::default()
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(error.message, "upstream 500");
        assert_eq!(fallback.count(), 0);
        let booked: Vec<(Option<BudgetSource>, f64)> = ledger
            .0
            .borrow()
            .iter()
            .map(|(served, _, source)| (*source, served.usage.input_tokens))
            .collect();
        assert_eq!(booked, [(Some(BudgetSource::Daemon), 9.0)]);
    });
}

// ─── fallback-chain-vision.test.ts ──────────────────────────────────────────

const REORDER: &str = "Request carries an image; vision-capable seats go ahead";
const REMOVED: &str = "Image removed: the member answering cannot see it";

fn seat(name: &str, vision: bool, text: &str) -> Rc<Scripted> {
    let seat = Scripted::answering(name, text);
    seat.capabilities.borrow_mut().vision = vision;
    seat
}

fn metas() -> Vec<ChainAttemptMeta> {
    [("opencode", "alpha-coder-free"), ("opencode2", "gamma-pro")]
        .into_iter()
        .map(|(provider, model)| ChainAttemptMeta {
            provider: provider.to_owned(),
            model: model.to_owned(),
            newcomer: None,
        })
        .collect()
}

fn image_turn() -> Vec<ConversationMessage> {
    vec![ConversationMessage::User(UserMessage {
        content: UserContent::Blocks(vec![
            MessageContent::Text {
                text: JsString::from("What is wrong in this screenshot?"),
            },
            MessageContent::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".to_owned(),
                    data: "iVBORw0KGgo=".to_owned(),
                },
            },
        ]),
    })]
}

#[test]
fn sends_the_image_to_the_paid_vision_seat_past_the_blind_free_head_and_says_so_in_one_line() {
    world(|| async {
        let free = seat("opencode", false, "blind answer");
        let paid = seat("opencode2", true, "seen answer");
        let chain = chain_of(p![free, paid], None, metas(), &health());
        let result = chat(&chain, image_turn()).await.unwrap();
        assert_eq!(result.text.to_string_lossy(), "seen answer");
        let by = result.served_by.unwrap();
        assert_eq!(
            (by.provider.as_str(), by.model.as_deref()),
            ("opencode2", Some("gamma-pro"))
        );
        assert_eq!(free.count(), 0);
        assert_eq!(paid.calls.borrow()[0].messages, image_turn());
        let reorder = logged("info", REORDER);
        assert_eq!(reorder.len(), 1);
        assert_eq!(
            reorder[0].meta,
            r#"{"seeing":[{"provider":"opencode2","model":"gamma-pro","paid":true}],"skipped":["opencode"]}"#
        );
        assert!(logged("warn", REMOVED).is_empty());
    });
}

#[test]
fn keeps_a_text_request_on_the_free_head_even_one_the_matcher_would_tag_vision() {
    world(|| async {
        let free = seat("opencode", false, "free answer");
        let paid = seat("opencode2", true, "paid answer");
        let chain = chain_of(p![free, paid], None, metas(), &health());
        let result = chat(&chain, user("Make the visual polish pass on the menu."))
            .await
            .unwrap();
        assert_eq!(result.text.to_string_lossy(), "free answer");
        assert_eq!(paid.count(), 0);
        assert!(logged("info", REORDER).is_empty());
    });
}

#[test]
fn writes_no_reorder_line_when_the_head_already_sees() {
    world(|| async {
        let seeing = seat("opencode", true, "seen answer");
        let blind = seat("opencode2", false, "unused");
        let chain = chain_of(p![seeing, blind], None, metas(), &health());
        chat(&chain, image_turn()).await.unwrap();
        assert_eq!(blind.count(), 0);
        assert!(logged("info", REORDER).is_empty());
    });
}

#[test]
fn falls_back_to_the_blind_seat_when_the_vision_seat_fails_and_warns_that_the_image_was_removed() {
    world(|| async {
        let free = seat("opencode", false, "blind answer");
        let paid = Scripted::failing("opencode2", "API down");
        paid.capabilities.borrow_mut().vision = true;
        let chain = chain_of(p![free, paid], None, metas(), &health());
        let result = chat(&chain, image_turn()).await.unwrap();
        assert_eq!(result.text.to_string_lossy(), "blind answer");
        let sent = free.calls.borrow()[0].messages.clone();
        assert_eq!(sent, user("What is wrong in this screenshot?"));
        let removed = logged("warn", REMOVED);
        assert_eq!(removed.len(), 1);
        assert_eq!(
            removed[0].meta,
            r#"{"provider":"opencode","model":"alpha-coder-free","imagesRemoved":1}"#
        );
    });
}

#[test]
fn warns_that_the_image_was_removed_when_no_member_of_the_chain_can_see() {
    world(|| async {
        let a = seat("opencode", false, "blind answer");
        let b = seat("opencode2", false, "unused");
        let chain = chain_of(p![a, b], None, metas(), &health());
        chat(&chain, image_turn()).await.unwrap();
        assert!(logged("info", REORDER).is_empty());
        assert_eq!(logged("warn", REMOVED).len(), 1);
    });
}

#[test]
fn asks_the_blind_members_in_their_own_order_once_the_vision_seat_is_out() {
    world(|| async {
        let health = health();
        let free_a = seat("opencode", false, "first blind");
        let free_b = seat("opencode3", false, "second blind");
        let paid = seat("opencode2", true, "unused");
        health.record_quota_exhausted("opencode2", "usage quota exhausted");
        let chain = chain_of(p![free_a, free_b, paid], None, Vec::new(), &health);
        let result = chat(&chain, image_turn()).await.unwrap();
        assert_eq!(result.text.to_string_lossy(), "first blind");
        assert_eq!((free_b.count(), paid.count()), (0, 0));
        assert_eq!(logged("warn", REMOVED).len(), 1);
        assert!(logged("info", REORDER).is_empty());
    });
}

// ─── stall-survives-once.test.ts ────────────────────────────────────────────

fn stall() -> Act {
    Act::Hang
}

fn scripted(name: &str, acts: Vec<Act>) -> Rc<Scripted> {
    Scripted::new(name, acts)
}

fn refused_429(name: &str) -> Act {
    Act::fail(&format!("Provider \"{name}\" rate-limited (HTTP 429)"))
}

const SILENT_WARNING: &str = "only live provider went silent";

#[test]
fn is_asked_once_more_and_the_answer_stands() {
    world(|| async {
        let only = scripted("Only", vec![stall(), Act::text("ok")]);
        let chain = chain_of(p![only], Some(1_000.0), Vec::new(), &health());
        let result = chat(&chain, user("hi")).await.unwrap();
        assert_eq!(result.text.to_string_lossy(), "ok");
        assert_eq!(only.count(), 2);
    });
}

#[test]
fn gives_up_when_it_is_silent_twice_that_is_not_a_blink() {
    world(|| async {
        let only = scripted("Only", vec![stall(), stall()]);
        let chain = chain_of(p![only], Some(1_000.0), Vec::new(), &health());
        let error = chat(&chain, user("hi")).await.unwrap_err();
        assert!(error.message.contains("no response within"));
        assert_eq!(only.count(), 2);
    });
}

#[test]
fn says_so_rather_than_retrying_silently() {
    world(|| async {
        let only = scripted("Only", vec![stall(), Act::text("ok")]);
        let chain = chain_of(p![only], Some(1_000.0), Vec::new(), &health());
        chat(&chain, user("hi")).await.unwrap();
        let warned = logged("warn", SILENT_WARNING);
        assert_eq!(warned.len(), 1);
        assert!(warned[0].meta.contains(r#""provider":"Only""#));
    });
}

#[test]
fn falls_over_instead_of_asking_the_same_silent_provider_again() {
    world(|| async {
        let first = scripted("First", vec![stall()]);
        let second = scripted("Second", vec![Act::text("ok")]);
        let chain = chain_of(p![first, second], Some(1_000.0), Vec::new(), &health());
        chat(&chain, user("hi")).await.unwrap();
        assert_eq!((first.count(), second.count()), (1, 1));
    });
}

#[test]
fn still_retries_the_last_provider_which_has_nowhere_left_to_fall_to() {
    world(|| async {
        let first = scripted("First", vec![Act::fail("upstream exploded")]);
        let last = scripted("Last", vec![stall(), Act::text("ok")]);
        let chain = chain_of(p![first, last], Some(1_000.0), Vec::new(), &health());
        chat(&chain, user("hi")).await.unwrap();
        assert_eq!(last.count(), 2);
    });
}

async fn not_asked_again(first: Act) {
    let only = scripted("Only", vec![first, Act::text("ok")]);
    let chain = chain_of(p![only], Some(1_000.0), Vec::new(), &health());
    assert!(chat(&chain, user("hi")).await.is_err());
    assert_eq!(only.count(), 1);
}

#[test]
fn does_not_re_ask_a_provider_that_answered_with_a_429() {
    world(|| async {
        not_asked_again(refused_429("Only")).await;
    });
}

#[test]
fn does_not_re_ask_a_provider_that_threw_outright() {
    world(|| async {
        not_asked_again(Act::fail("upstream exploded")).await;
    });
}

#[test]
fn does_not_re_ask_a_call_the_caller_cancelled_mid_stall() {
    world(|| async {
        let only = scripted("Only", vec![stall(), Act::text("ok")]);
        let chain = chain_of(p![only], Some(2_000.0), Vec::new(), &health());
        let controller = AbortController::new();
        let signal = controller.signal().clone();
        set_timeout(500.0, move || controller.abort(AbortReason::Aborted));
        let result = chain
            .chat(
                &JsString::from("sys"),
                user("hi"),
                Vec::new(),
                Some(ProviderCallOptions {
                    external_signal: Some(signal),
                    ..ProviderCallOptions::default()
                }),
            )
            .await;
        assert!(result.is_err());
        assert_eq!(only.count(), 1);
        assert!(logged("warn", SILENT_WARNING).is_empty());
    });
}

// ─── free-tier-limit.test.ts ────────────────────────────────────────────────

const NAME: &str = "ft-probe";

fn until(health: &ProviderHealthRegistry) -> (String, f64) {
    let entries = health.get_all_entries();
    let (_, entry) = entries.iter().find(|(n, _)| n == NAME).unwrap();
    let Value::Object(o) = &entry.0 else {
        panic!("no object")
    };
    let Some(Value::Number(until)) = o.get("cooldownUntil") else {
        panic!("no cooldown")
    };
    let status = o.get("status").and_then(Value::as_str).unwrap();
    (status.to_string_lossy(), *until)
}

#[test]
fn waits_far_longer_than_an_overload_and_far_less_than_a_paid_quota_block() {
    world(|| async {
        let registry = health();
        registry.record_free_tier_exhausted(NAME, "FreeUsageLimitError: Rate limit exceeded");
        let (status, until) = until(&registry);
        let wait_min = (until - date_now()) / 60_000.0;
        assert_eq!(status, "down");
        assert!(wait_min > 30.0 && wait_min < 120.0);
    });
}

#[test]
fn never_shortens_a_longer_cooldown_already_in_place() {
    world(|| async {
        let registry = health();
        registry.record_quota_exhausted(NAME, "403 quota exceeded");
        let long = until(&registry).1;
        registry.record_free_tier_exhausted(NAME, "FreeUsageLimitError");
        assert_eq!(until(&registry).1, long);
    });
}

// ─── provider-ready-log.test.ts ─────────────────────────────────────────────

#[test]
fn carries_a_fingerprint_of_the_key_never_its_characters() {
    world(|| async {
        let key = "9f8e7d6c5b4a39281706f5e4d3c2b1a0";
        let deps = ProviderDeps {
            env: Default::default(),
            ..ProviderDeps::default()
        };
        let credentials = [(
            "deepseek".to_owned(),
            ProviderCredential {
                api_key: Some(key.to_owned()),
                ..ProviderCredential::default()
            },
        )];
        build_provider_chain(
            &["deepseek".to_owned()],
            &credentials,
            ChainOverrides::default(),
            &deps,
            &health(),
        )
        .unwrap();
        let ready = logged("info", "Provider ready").pop().unwrap();
        let start = "9f8e";
        assert!(key.starts_with(start));
        assert!(!ready.message.contains(start) && !ready.meta.contains(start));
        let (_, rest) = ready.meta.split_once(r#""key":"sha256:"#).unwrap();
        let (hex, _) = rest.split_once('"').unwrap();
        assert_eq!(hex.chars().count(), 8);
        assert!(hex.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    });
}
