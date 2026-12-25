//! `src/agents/providers/billed-call.test.ts`: the choke point every direct provider call bills
//! through. The process ledger and the fallback chain are stand-ins (`common/ledger.rs`).

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;

use common::ledger::*;
use common::logs;
use sb_budget::agents::providers::billed_call::{
    AskedModel, ProviderCallBilling, ProviderUsageLedger, ServedReply, ServedUsage, billed_chat,
    billed_stream_or_chat_text, install_provider_usage_ledger, report_served_usage,
};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderResponse;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, StreamOrChatMode};
use sb_js::json::Value;

const NOT_BILLED_UNMEASURED: &str =
    "Provider call usage not measured — nothing billed for this call";

fn run(test: impl Future<Output = ()> + 'static) {
    logs::init();
    sb_rt::run(test).unwrap();
}

async fn chat(
    provider: Rc<dyn IAIProvider>,
    billing: ProviderCallBilling,
) -> Result<ProviderResponse, AppError> {
    billed_chat(provider, billing, text("s"), messages(), Vec::new(), None).await
}

async fn stream_or_chat(
    provider: Rc<dyn IAIProvider>,
    billing: ProviderCallBilling,
    mode: Option<StreamOrChatMode>,
) -> ProviderResponse {
    billed_stream_or_chat_text(
        provider,
        billing,
        text("You sort seeds."),
        text("Sort them."),
        None,
        mode,
    )
    .await
    .unwrap()
}

// ── a call that is part of a run bills the run once (task #71) ──

#[test]
fn a_non_streamed_reply_reaches_the_counters_and_the_runs_onusage_once_and_books_no_ledger_row_of_its_own()
 {
    run(async {
        let harness = Harness::install();
        let provider = Scripted::new("deepseek", vec![reply("March, April, May", 1200.0, 300.0)]);
        let sink = RunSink::default();
        let response = billed_chat(
            provider.clone(),
            sink.billing("test-run-call"),
            text("You sort seeds."),
            messages(),
            Vec::new(),
            None,
        )
        .await
        .unwrap();

        assert_eq!(response.text, text("March, April, May"));
        let chats = provider.chats.borrow();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].system, text("You sort seeds."));
        assert_eq!(chats[0].messages, messages());
        assert!(chats[0].tools.is_empty());
        let events = sink.events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].provider, "deepseek");
        assert_eq!(events[0].model, None);
        assert_eq!(sink.tokens(), [(1200.0, 300.0)]);
        assert_eq!(harness.counted(), counted(1200, 300, 1500));
        assert!(harness.booked.borrow().is_empty());
    });
}

#[test]
fn a_streamed_reply_is_billed_once_from_the_streaming_path() {
    run(async {
        let harness = Harness::install();
        let provider = Scripted::streaming("deepseek", vec![reply("sorted", 2100.0, 350.0)]);
        let sink = RunSink::default();
        stream_or_chat(provider.clone(), sink.billing("test-run-call"), None).await;

        assert_eq!(provider.streams.borrow().len(), 1);
        assert!(provider.chats.borrow().is_empty());
        assert_eq!(sink.tokens(), [(2100.0, 350.0)]);
        assert_eq!(harness.counted(), counted(2100, 350, 2450));
    });
}

#[test]
fn streaming_switched_off_goes_to_chat_and_is_billed_once() {
    run(async {
        let harness = Harness::install();
        let provider = Scripted::new("deepseek", vec![reply("sorted", 800.0, 90.0)]);
        let sink = RunSink::default();
        let off = StreamOrChatMode {
            streaming: Some(false),
        };
        stream_or_chat(provider.clone(), sink.billing("test-run-call"), Some(off)).await;

        assert_eq!(provider.chats.borrow().len(), 1);
        assert_eq!(sink.tokens(), [(800.0, 90.0)]);
        assert_eq!(harness.counted().daily_tokens, 890);
    });
}

#[test]
fn an_interactive_run_no_onusage_still_bills_the_counters() {
    run(async {
        let harness = Harness::install();
        let provider = Scripted::new("deepseek", vec![reply("ok", 500.0, 50.0)]);
        chat(provider, interactive("test-run-call")).await.unwrap();

        assert_eq!(harness.counted(), counted(500, 50, 550));
        assert!(harness.booked.borrow().is_empty());
    });
}

#[test]
fn the_model_that_answered_travels_with_the_bill() {
    run(async {
        let _harness = Harness::install();
        let served = response(
            "ok",
            usage(400.0, 40.0),
            Some(("deepseek", Some("deepseek-chat"))),
        );
        let provider = Scripted::new("chain", vec![Ok(served)]);
        let sink = RunSink::default();
        chat(provider, sink.billing("test-run-call")).await.unwrap();

        let events = sink.events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].provider, "deepseek");
        assert_eq!(events[0].model.as_deref(), Some("deepseek-chat"));
        assert_eq!(sink.tokens(), [(400.0, 40.0)]);
    });
}

// ── a call no run owns is booked to the cost ledger under its source (task #71) ──

#[test]
fn books_one_row_priced_like_a_tasks_with_the_purpose_as_its_trigger_and_bills_the_counters() {
    run(async {
        let harness = Harness::install();
        let provider = Scripted::new("deepseek", vec![reply("summary", 10_000.0, 2_000.0)]);
        chat(provider, ownerless("test-background-call", None))
            .await
            .unwrap();

        let amount = estimate_cost_with_cache(
            &CacheableTokenUsage {
                input_tokens: 10_000.0,
                output_tokens: 2_000.0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                model: None,
            },
            "deepseek",
        );
        assert_eq!(
            *harness.booked.borrow(),
            [BookedCost {
                amount,
                source: BudgetSource::Daemon,
                metadata: CostMetadata {
                    model: Some("deepseek".to_owned()),
                    tokens_in: Some(10_000.0),
                    tokens_out: Some(2_000.0),
                    trigger_name: Some("test-background-call".to_owned()),
                    ..CostMetadata::default()
                },
            }]
        );
        assert!(harness.booked.borrow()[0].amount > 0.0);
        assert_eq!(harness.counted(), counted(10_000, 2_000, 12_000));
    });
}

#[test]
fn a_free_model_books_no_dollars_but_its_tokens_still_count_against_the_daily_token_quota() {
    run(async {
        let harness = Harness::install();
        let served = response(
            "ok",
            usage(3_000.0, 300.0),
            Some(("opencode", Some("big-pickle-free"))),
        );
        let provider = Scripted::new("opencode", vec![Ok(served)]);
        chat(provider, ownerless("test-background-call", None))
            .await
            .unwrap();

        assert!(harness.booked.borrow().is_empty());
        assert_eq!(harness.counted().daily_tokens, 3_300);
    });
}

// ── retries and failover count each spend exactly once (task #71) ──

#[test]
fn a_caller_that_retries_makes_two_calls_and_is_billed_twice_each_reply_once() {
    run(async {
        let harness = Harness::install();
        let provider = Scripted::new(
            "deepseek",
            vec![reply("not json", 1000.0, 100.0), reply("{}", 1100.0, 120.0)],
        );
        let sink = RunSink::default();
        chat(provider.clone(), sink.billing("test-run-call"))
            .await
            .unwrap();
        chat(provider, sink.billing("test-run-call")).await.unwrap();

        assert_eq!(sink.tokens(), [(1000.0, 100.0), (1100.0, 120.0)]);
        assert_eq!(harness.counted(), counted(2100, 220, 2320));
    });
}

#[test]
fn a_failover_to_the_chains_second_member_bills_that_member_once_and_the_member_that_refused_nothing()
 {
    run(async {
        let harness = Harness::install();
        let first = Scripted::new(
            "primary",
            vec![Err(AppError::new(
                "Invalid request: model is not supported on this plan".to_owned(),
            ))],
        );
        let second = Scripted::new("backup", vec![reply("ok", 1700.0, 450.0)]);
        let chain = Chain::new(vec![first, second.clone()], &[]);
        let sink = RunSink::default();
        chat(chain, sink.billing("test-run-call")).await.unwrap();

        assert_eq!(second.chats.borrow().len(), 1);
        let events = sink.events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].provider, "backup");
        assert_eq!(sink.tokens(), [(1700.0, 450.0)]);
        assert_eq!(harness.counted().daily_tokens, 2150);
    });
}

#[test]
fn an_empty_answer_the_chain_fell_over_from_is_billed_beside_the_reply_that_replaced_it() {
    run(async {
        let harness = Harness::install();
        let empty = Scripted::new("primary", vec![reply("", 1600.0, 20.0)]);
        let backup = Scripted::new("backup", vec![reply("ok", 1700.0, 450.0)]);
        let chain = Chain::new(vec![empty, backup], &[]);
        let sink = RunSink::default();
        chat(chain, sink.billing("test-run-call")).await.unwrap();

        assert_eq!(sink.events().len(), 2);
        assert_eq!(harness.counted(), counted(1600 + 1700, 20 + 450, 3770));
    });
}

#[test]
fn a_call_that_threw_after_spending_bills_what_was_hung_on_the_error_once_and_rethrows_it() {
    run(async {
        let harness = Harness::install();
        let spent = spent_error("upstream 503 Service Unavailable", usage(1400.0, 30.0));
        let provider = Scripted::new("deepseek", vec![Err(spent.clone())]);
        let sink = RunSink::default();

        let thrown = chat(provider, sink.billing("test-run-call"))
            .await
            .unwrap_err();
        assert_eq!(thrown, spent);
        assert_eq!(sink.tokens(), [(1400.0, 30.0)]);
        assert_eq!(harness.counted().daily_tokens, 1430);
    });
}

#[test]
fn a_chain_that_threw_with_no_member_answering_bills_each_members_spend_under_that_member_once_never_under_the_chain_task_90()
 {
    run(async {
        let harness = Harness::install();
        let first = Scripted::new("DeepSeek (display label)", vec![reply("", 2_000.0, 0.0)]);
        let second = Scripted::new("OpenCode (display label)", vec![reply("", 3_000.0, 0.0)]);
        let chain = Chain::new(
            vec![first, second],
            &[("deepseek", "deepseek-chat"), ("opencode", "glm-5.3")],
        );
        let sink = RunSink::default();

        let thrown = chat(chain.clone(), sink.billing("test-run-call"))
            .await
            .unwrap_err();
        let spent = thrown
            .spend
            .and_then(|s| s.usage)
            .map_or(0.0, |u| u.input_tokens);

        assert!(spent > 0.0);
        let events = sink.events();
        let who: Vec<(&str, Option<&str>)> = events
            .iter()
            .map(|e| (e.provider.as_str(), e.model.as_deref()))
            .collect();
        assert_eq!(
            who,
            [
                ("deepseek", Some("deepseek-chat")),
                ("opencode", Some("glm-5.3"))
            ]
        );
        assert_eq!(events.iter().map(|e| e.input_tokens).sum::<f64>(), spent);
        assert!(!events.iter().any(|e| e.provider == chain.name()));
        assert_eq!(harness.counted(), counted(spent as u64, 0, spent as u64));
    });
}

#[test]
fn a_call_that_threw_with_nothing_recorded_is_logged_as_not_measured_bills_nothing_and_rethrows() {
    run(async {
        let harness = Harness::install();
        let failure = AppError::new("connect ECONNREFUSED".to_owned());
        let provider = Scripted::new("deepseek", vec![Err(failure.clone())]);
        let sink = RunSink::default();
        let purpose = "test-run-call-threw-unmeasured";

        let thrown = chat(provider, sink.billing(purpose)).await.unwrap_err();
        assert_eq!(thrown, failure);
        assert!(sink.events().is_empty());
        assert_eq!(harness.counted(), counted(0, 0, 0));
        assert_eq!(
            logs::metas_where(
                "Provider call usage not measured — the call threw before a reply",
                "purpose",
                purpose
            ),
            [logs::object(&[
                ("purpose", purpose),
                ("provider", "deepseek")
            ])]
        );
    });
}

// ── an unmeasured reply writes no zero (task #71) ──

/// `ProviderResponse.usage` is not optional in Rust, so a reply without the field cannot come
/// out of a provider: it goes through `report_served_usage`, which `billed_chat` uses, and the
/// line `billed_chat` would log takes its `reason` from the value returned here.
#[test]
fn a_reply_with_no_usage_field_is_logged_as_not_measured_and_bills_nothing() {
    let billed: Rc<RefCell<Vec<ServedUsage>>> = Rc::default();
    let into = billed.clone();
    let sink: Rc<dyn Fn(ServedUsage)> = Rc::new(move |s| into.borrow_mut().push(s));
    let unmeasured =
        report_served_usage(Some(&sink), ServedReply::default(), "deepseek", None).unwrap();

    assert!(billed.borrow().is_empty());
    assert_eq!(unmeasured.provider, "deepseek");
    assert_eq!(unmeasured.model, None);
    assert_eq!(unmeasured.reason, "the provider returned no usage field");
}

#[test]
fn a_reply_reading_0_in_and_0_out_is_not_measured_either_and_books_no_ledger_row() {
    run(async {
        let harness = Harness::install();
        let provider = Scripted::new("deepseek", vec![reply("ok", 0.0, 0.0)]);
        let purpose = "test-background-call-zero";
        chat(provider, ownerless(purpose, None)).await.unwrap();

        assert!(harness.booked.borrow().is_empty());
        assert_eq!(harness.counted().daily_tokens, 0);
        assert_eq!(
            logs::metas_where(NOT_BILLED_UNMEASURED, "purpose", purpose),
            [logs::object(&[
                ("purpose", purpose),
                ("provider", "deepseek"),
                (
                    "reason",
                    "the provider reported 0 input and 0 output tokens"
                ),
            ])]
        );
    });
}

// ── with no ledger installed (task #71) ──

#[test]
fn the_call_still_answers_and_says_its_usage_was_not_billed() {
    run(async {
        let harness = Harness::install();
        harness.uninstall();
        let provider = Scripted::new("deepseek", vec![reply("ok", 700.0, 70.0)]);
        let purpose = "test-background-call-no-ledger";
        let response = chat(provider, ownerless(purpose, None)).await.unwrap();

        assert_eq!(response.text, text("ok"));
        assert_eq!(harness.counted().daily_tokens, 0);
        let lines = logs::metas_where(
            "Provider call not billed — no usage ledger is installed",
            "purpose",
            purpose,
        );
        assert_eq!(lines.len(), 1);
        assert_eq!(
            logs::text(&lines[0], "provider").as_deref(),
            Some("deepseek")
        );
        let Some(Value::Object(logged)) = lines[0].get("usage") else {
            panic!("no usage on the line: {:?}", lines[0]);
        };
        assert_eq!(logged.get("inputTokens"), Some(&Value::Number(700.0)));
        assert_eq!(logged.get("outputTokens"), Some(&Value::Number(70.0)));
        assert_eq!(logged.get("totalTokens"), Some(&Value::Number(770.0)));
        assert_eq!(logged.iter().count(), 3);
    });
}

// ── a direct call on a bare provider names who is billed (design section 3) ──

fn probe() -> ProviderCallBilling {
    ownerless(
        "test-probe",
        Some(AskedModel {
            provider: "opencode".to_owned(),
            model: Some("some-model-free".to_owned()),
        }),
    )
}

/// A ledger that records what each billing was handed.
#[derive(Default)]
struct Recording(RefCell<Vec<(String, Option<String>)>>);

impl ProviderUsageLedger for Recording {
    fn record(&self, served: ServedUsage, _: &ProviderCallBilling) -> Result<(), AppError> {
        self.0.borrow_mut().push((served.provider, served.model));
        Ok(())
    }
}

fn recording_ledger() -> Rc<Recording> {
    let ledger = Rc::new(Recording::default());
    install_provider_usage_ledger(Some(ledger.clone()));
    ledger
}

fn seat(provider: &str, model: &str) -> (String, Option<String>) {
    (provider.to_owned(), Some(model.to_owned()))
}

#[test]
fn a_reply_is_booked_under_the_seat_and_exact_model_a_free_model_costs_nothing() {
    run(async {
        let harness = Harness::install();
        let provider = Scripted::new("OpenCode (Zen/Go)", vec![reply("ok", 1000.0, 2000.0)]);

        chat(provider.clone(), probe()).await.unwrap();

        assert_eq!(harness.counted(), counted(1000, 2000, 3000));
        assert!(harness.booked.borrow().is_empty());

        let ledger = recording_ledger();
        chat(provider, probe()).await.unwrap();
        assert_eq!(*ledger.0.borrow(), [seat("opencode", "some-model-free")]);
    });
}

#[test]
fn a_call_that_throws_after_spending_is_booked_the_same_way() {
    run(async {
        let harness = Harness::install();
        let thrown = spent_error("upstream 500", usage(1000.0, 2000.0));
        let provider = Scripted::new("OpenCode (Zen/Go)", vec![Err(thrown)]);

        let error = chat(provider.clone(), probe()).await.unwrap_err();
        assert!(error.message.contains("upstream 500"));

        assert_eq!(harness.counted(), counted(1000, 2000, 3000));
        assert!(harness.booked.borrow().is_empty());

        let ledger = recording_ledger();
        let error = chat(provider, probe()).await.unwrap_err();
        assert!(error.message.contains("upstream 500"));
        assert_eq!(*ledger.0.borrow(), [seat("opencode", "some-model-free")]);
    });
}

#[test]
fn a_reply_that_names_who_served_it_is_billed_under_that_name_not_the_asked_one() {
    run(async {
        let _harness = Harness::install();
        let served = response(
            "ok",
            usage(10.0, 1.0),
            Some(("kimi", Some("kimi-for-coding"))),
        );
        let provider = Scripted::new("chain(a→b)", vec![Ok(served), reply("ok", 10.0, 1.0)]);
        let ledger = recording_ledger();

        chat(provider, probe()).await.unwrap();

        assert_eq!(*ledger.0.borrow(), [seat("kimi", "kimi-for-coding")]);
    });
}
