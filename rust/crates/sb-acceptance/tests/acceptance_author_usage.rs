//! `campaign/acceptance-author-usage.test.ts`: every writer call bills the campaign's spend, over
//! the real process ledger of `sb-testkit`'s usage harness.

#![allow(clippy::unwrap_used)]

#[path = "author/fakes.rs"]
mod fakes;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use fakes::{NUNIT, asked_rids, many_rows, reply, run};
use sb_acceptance::campaign::acceptance_author::*;
use sb_acceptance::campaign::acceptance_files::harness_api_doc;
use sb_acceptance::campaign::scope_types::*;
use sb_budget::budget::budget_types::BudgetSource;
use sb_budget::budget::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use sb_budget::campaign::campaign_billing::for_campaign;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::*;
use sb_js::JsString;
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_providers::agents::providers::selection::model_selector::{
    AvailableProvider, PickedProviders,
};
use sb_replay::TempDir;
use sb_testkit::tests::helpers::usage_ledger_harness::{
    Counted, UsageLedgerHarness, install_usage_ledger_harness,
};

const PURPOSE: &str = "acceptance-author";
const PROVIDER: &str = "deepseek";
const UNMEASURED_WARNING: &str = "Provider call usage not measured — nothing billed for this call";
const SURFACE: &str = "public interface global::Glow.ILives\n  int Count { get; }";

/// The logger and its ring are the process's.
static ONE: Mutex<()> = Mutex::new(());

/// A scripted provider: the usage of each call in order, the last one repeating; an honest reply
/// for whatever rows the call asks about.
struct Scripted {
    replies: Vec<Option<(f64, f64)>>,
    streaming: bool,
    calls: Cell<usize>,
    chats: Cell<usize>,
}

impl Scripted {
    fn new(replies: Vec<Option<(f64, f64)>>, streaming: bool) -> Rc<Self> {
        Rc::new(Scripted {
            replies,
            streaming,
            calls: Cell::new(0),
            chats: Cell::new(0),
        })
    }

    fn next(&self, messages: &[ConversationMessage]) -> ProviderResponse {
        let at = self.calls.get();
        self.calls.set(at + 1);
        let usage = self.replies[at.min(self.replies.len() - 1)];
        let Some(ConversationMessage::User(message)) = messages.last() else {
            panic!("a user message");
        };
        let UserContent::Text(user) = &message.content else {
            panic!("a text message");
        };
        let checks: Vec<_> = asked_rids(&user.to_string_lossy())
            .into_iter()
            .map(|rid| AcceptanceCheckBody {
                rid,
                body: Some(format!("{NUNIT}.Assert.That(Service<global::Glow.ILives>().Count, {NUNIT}.Is.EqualTo(2));").as_str().into()),
                ..AcceptanceCheckBody::default()
            })
            .collect();
        ProviderResponse {
            text: reply(&checks, &[]).as_str().into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: usage.map(|(input, output)| TokenUsage {
                input_tokens: input,
                output_tokens: output,
                total_tokens: input + output,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        PROVIDER.to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: self.streaming,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.chats.set(self.chats.get() + 1);
        Ok(self.next(&messages))
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        if self.streaming { Some(self) } else { None }
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Scripted {
    async fn chat_stream(
        &self,
        _system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _on_chunk: StreamCallback,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Ok(self.next(&messages))
    }
}

struct Source(Rc<Scripted>);

impl PickedProviders for Source {}

impl WriterProviderSource for Source {
    fn list_execution_candidates(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(vec![AvailableProvider {
            name: PROVIDER.to_owned(),
            default_model: Some("writer-model".to_owned()),
        }])
    }

    fn get_provider_by_name(
        &self,
        _name: &str,
        _model: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(self.0.clone()))
    }
}

/// Writes `rows` rows with the writer over `provider`, the ledger installed.
fn write(
    provider: &Rc<Scripted>,
    streaming: bool,
    rows: usize,
    campaign: Option<&'static str>,
) -> (UsageLedgerHarness, AcceptanceWriteResult) {
    let harness = install_usage_ledger_harness().unwrap();
    let author = AcceptanceAuthor::new(AcceptanceAuthorOptions {
        providers: Rc::new(Source(provider.clone())),
        configured: None,
        is_healthy: Rc::new(|_| true),
        streaming: Some(streaming),
    });
    let rows = many_rows(rows);
    let ctx = AcceptanceWriteContext {
        milestone_id: "m2".to_owned(),
        worker_models: vec!["worker-model".to_owned()],
        harness_doc: harness_api_doc(None).as_str().into(),
        surface_digest: SURFACE.into(),
        max_calls: None,
        rows: None,
    };
    let result = run(async move {
        let writing = async move { author.write(&rows, &ctx).await.unwrap() };
        match campaign {
            Some(campaign) => for_campaign(campaign, || sb_rt::start(Box::pin(writing))),
            None => sb_rt::start(Box::pin(writing)),
        }
        .await
    });
    harness.uninstall();
    (harness, result)
}

/// `expectBilledAsCampaignWork`: one row per call, in call order; the counters hold the sum.
fn billed_as_campaign_work(harness: &UsageLedgerHarness, calls: &[(f64, f64)]) {
    let input: f64 = calls.iter().map(|c| c.0).sum();
    let output: f64 = calls.iter().map(|c| c.1).sum();
    assert_eq!(
        harness.counted(),
        Counted {
            input,
            output,
            daily_tokens: input + output
        }
    );
    let booked = harness.booked();
    assert_eq!(booked.len(), calls.len());
    for (row, &(input, output)) in booked.iter().zip(calls) {
        let price = estimate_cost_with_cache(
            &CacheableTokenUsage {
                input_tokens: input,
                output_tokens: output,
                ..CacheableTokenUsage::default()
            },
            PROVIDER,
        );
        assert!(price > 0.0);
        assert_eq!(row.source, BudgetSource::Chat);
        assert_eq!(row.metadata.trigger_name.as_deref(), Some(PURPOSE));
        assert_eq!(row.metadata.tokens_in, Some(input));
        assert_eq!(row.metadata.tokens_out, Some(output));
        assert!((row.amount - price).abs() < 1e-12);
    }
}

fn quietly() -> std::sync::MutexGuard<'static, ()> {
    let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let log = TempDir::new().unwrap();
    create_logger("warn", &log.join("log.txt")).unwrap();
    one
}

#[test]
fn a_batch_books_its_tokens_once_on_the_streaming_path() {
    let _one = quietly();
    let provider = Scripted::new(vec![Some((2100.0, 640.0))], true);
    let (harness, result) = write(&provider, true, 2, None);
    assert_eq!(result.checks.len(), 2);
    assert_eq!((provider.calls.get(), provider.chats.get()), (1, 0));
    billed_as_campaign_work(&harness, &[(2100.0, 640.0)]);
}

#[test]
fn a_batch_written_for_a_campaign_books_its_row_to_that_campaign() {
    let _one = quietly();
    let provider = Scripted::new(vec![Some((2100.0, 640.0))], false);
    let (harness, _) = write(&provider, false, 2, Some("cmp_glow"));
    let booked = harness.booked();
    assert_eq!(booked.len(), 1);
    assert_eq!(booked[0].metadata.trigger_name.as_deref(), Some(PURPOSE));
    assert_eq!(booked[0].metadata.campaign_id.as_deref(), Some("cmp_glow"));
}

#[test]
fn with_streaming_off_the_chat_path_bills_the_same_way() {
    let _one = quietly();
    let provider = Scripted::new(vec![Some((1800.0, 500.0))], false);
    let (harness, result) = write(&provider, false, 2, None);
    assert_eq!(result.checks.len(), 2);
    assert_eq!(provider.chats.get(), 1);
    billed_as_campaign_work(&harness, &[(1800.0, 500.0)]);
}

#[test]
fn a_request_over_several_batches_bills_one_row_per_provider_call() {
    let _one = quietly();
    let replies = [(3000.0, 900.0), (2900.0, 880.0), (400.0, 60.0)];
    let provider = Scripted::new(replies.iter().copied().map(Some).collect(), false);
    let (harness, result) = write(&provider, false, WRITER_BATCH_ROWS * 2 + 1, None);
    assert_eq!(result.calls, 3.0);
    assert_eq!(provider.calls.get(), 3);
    billed_as_campaign_work(&harness, &replies);
}

#[test]
fn a_reply_with_no_usage_books_nothing_and_says_it_was_not_measured() {
    let _one = quietly();
    let provider = Scripted::new(vec![None], false);
    let before = get_log_ring_buffer().len();
    let (harness, result) = write(&provider, false, 1, None);
    assert_eq!(result.checks.len(), 1);
    assert_eq!(provider.calls.get(), 1);
    assert!(harness.booked().is_empty());
    assert_eq!(
        harness.counted(),
        Counted {
            input: 0.0,
            output: 0.0,
            daily_tokens: 0.0
        }
    );
    assert!(get_log_ring_buffer().iter().skip(before).any(|e| {
        e.message == UNMEASURED_WARNING
            && e.meta.as_ref().is_some_and(|m| {
                m.get("purpose").and_then(sb_js::json::Value::as_str) == Some(&PURPOSE.into())
            })
    }));
}
