//! `agents/style/style-analysis-usage.test.ts`. The process ledger (`createProviderUsageLedger`,
//! agent-core's) is a later unit: a stand-in books what it books for a call no run owns, taking
//! the source and trigger from the billing this unit's call hands it.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    ProviderCallBilling, ProviderUsageLedger, ServedUsage, install_provider_usage_ledger,
};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use sb_budget::campaign::campaign_billing::for_campaign;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, StreamCallback,
    TokenUsage, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_unity::agents::style::style_analysis::{Source, StyleAnalysis};

const PURPOSE: &str = "style-analysis";
const PROVIDER: &str = "deepseek";
const UNMEASURED_WARNING: &str = "Provider call usage not measured — nothing billed for this call";
const PROFILE: &str = r##"{"family":"realistic","pipeline":"realtime-3d","palette":["#334455"],"shading":"pbr-realistic"}"##;
const GDD: &str = "A quiet game about tending a lighthouse. The art should feel grounded.";

struct Row {
    amount: f64,
    source: BudgetSource,
    metadata: CostMetadata,
}

#[derive(Default)]
struct Harness {
    input: Cell<f64>,
    output: Cell<f64>,
    booked: RefCell<Vec<Row>>,
}

impl ProviderUsageLedger for Harness {
    fn record(&self, served: ServedUsage, billing: &ProviderCallBilling) -> Result<(), AppError> {
        let usage = &served.usage;
        self.input.set(self.input.get() + usage.input_tokens);
        self.output.set(self.output.get() + usage.output_tokens);
        let ProviderCallBilling::Ownerless(owner) = billing else {
            panic!("the analysis belongs to no run");
        };
        let cost = estimate_cost_with_cache(
            &CacheableTokenUsage {
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cache_creation_input_tokens: usage.cache_creation_input_tokens,
                cache_read_input_tokens: usage.cache_read_input_tokens,
                model: served.model.clone(),
            },
            &served.provider,
        );
        if cost > 0.0 {
            self.booked.borrow_mut().push(Row {
                amount: cost,
                source: owner.ownerless,
                metadata: CostMetadata {
                    tokens_in: Some(usage.input_tokens),
                    tokens_out: Some(usage.output_tokens),
                    trigger_name: Some(owner.purpose.clone()),
                    campaign_id: owner.campaign_id.clone(),
                    ..CostMetadata::default()
                },
            });
        }
        Ok(())
    }
}

/// A scripted provider: the replies in order, the last one repeating.
struct Scripted {
    text: &'static str,
    replies: Vec<Option<(f64, f64)>>,
    streaming: bool,
    calls: Cell<usize>,
    chats: Cell<usize>,
}

impl Scripted {
    fn new(replies: Vec<Option<(f64, f64)>>, streaming: bool) -> Rc<Self> {
        Rc::new(Scripted {
            text: PROFILE,
            replies,
            streaming,
            calls: Cell::new(0),
            chats: Cell::new(0),
        })
    }

    fn next(&self) -> ProviderResponse {
        let at = self.calls.get();
        self.calls.set(at + 1);
        let usage = self.replies[at.min(self.replies.len() - 1)];
        ProviderResponse {
            text: JsString::from(self.text),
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
            max_tokens: 8192.0,
            streaming: self.streaming,
            vision: true,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.chats.set(self.chats.get() + 1);
        if self.streaming {
            return Err(AppError::new(
                "chat() must not run when the provider streams",
            ));
        }
        Ok(self.next())
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        self.streaming.then_some(self as Rc<dyn IStreamingProvider>)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Scripted {
    async fn chat_stream(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let response = self.next();
        on_chunk(response.text.clone());
        Ok(response)
    }
}

fn logger() {
    static DIR: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = TempDir::new().unwrap();
        sb_log::create_logger("warn", &dir.join("log.txt")).unwrap();
        dir
    });
}

/// Installs the ledger on this test's thread and analyzes `times` times.
fn analyze(
    provider: Rc<Scripted>,
    streaming_enabled: Option<bool>,
    times: usize,
) -> (Rc<Harness>, Vec<Source>) {
    logger();
    let harness = Rc::new(Harness::default());
    install_provider_usage_ledger(Some(harness.clone()));
    let analysis = StyleAnalysis::new(Some(provider), streaming_enabled);
    let sources = sb_rt::run(async move {
        let mut sources = Vec::new();
        for _ in 0..times {
            let found = analysis.analyze(&JsString::from(GDD)).await.unwrap();
            sources.push(found.source);
        }
        sources
    })
    .unwrap();
    install_provider_usage_ledger(None);
    (harness, sources)
}

/// `expectBilledAsCampaignWork`: one row per call, in call order; the counters hold the sum.
fn billed_as_campaign_work(harness: &Harness, calls: &[(f64, f64)]) {
    let input: f64 = calls.iter().map(|c| c.0).sum();
    let output: f64 = calls.iter().map(|c| c.1).sum();
    assert_eq!((harness.input.get(), harness.output.get()), (input, output));
    let booked = harness.booked.borrow();
    assert_eq!(booked.len(), calls.len());
    for (row, &(input, output)) in booked.iter().zip(calls) {
        let price = estimate_cost_with_cache(
            &CacheableTokenUsage {
                input_tokens: input,
                output_tokens: output,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                model: None,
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

#[test]
fn a_streaming_call_books_its_tokens_once() {
    let provider = Scripted::new(vec![Some((2400.0, 120.0))], true);
    let (harness, sources) = analyze(provider.clone(), None, 1);
    assert_eq!(sources, [Source::Llm]);
    assert_eq!(provider.calls.get(), 1);
    billed_as_campaign_work(&harness, &[(2400.0, 120.0)]);
}

#[test]
fn with_streaming_disabled_the_chat_path_bills_the_same_way() {
    let provider = Scripted::new(vec![Some((2300.0, 110.0))], false);
    let (harness, sources) = analyze(provider.clone(), Some(false), 1);
    assert_eq!(sources, [Source::Llm]);
    assert_eq!(provider.chats.get(), 1);
    assert_eq!(provider.calls.get(), 1);
    billed_as_campaign_work(&harness, &[(2300.0, 110.0)]);
}

#[test]
fn two_analyses_bill_two_rows() {
    let provider = Scripted::new(vec![Some((2400.0, 120.0)), Some((2410.0, 118.0))], true);
    let (harness, _) = analyze(provider.clone(), None, 2);
    assert_eq!(provider.calls.get(), 2);
    billed_as_campaign_work(&harness, &[(2400.0, 120.0), (2410.0, 118.0)]);
}

#[test]
fn a_reply_with_no_usage_books_nothing_and_says_so() {
    let provider = Scripted::new(vec![None], false);
    let (harness, sources) = analyze(provider.clone(), Some(false), 1);
    assert_eq!(sources, [Source::Llm]);
    assert_eq!(provider.calls.get(), 1);
    assert!(harness.booked.borrow().is_empty());
    assert_eq!((harness.input.get(), harness.output.get()), (0.0, 0.0));
    assert!(sb_log::get_log_ring_buffer().iter().any(|e| {
        e.level.name() == "warn"
            && e.message.to_string_lossy() == UNMEASURED_WARNING
            && e.meta
                .as_ref()
                .and_then(|m| m.get("purpose"))
                .and_then(Value::as_str)
                .is_some_and(|p| p.to_string_lossy() == PURPOSE)
    }));
}

/// `campaign-billing.test.ts`, "the real callers bill the campaign in scope".
#[test]
fn a_style_analysis_inside_forcampaign_books_its_row_to_that_campaign() {
    const STYLE: &str = r##"{"family":"painterly","pipeline":"sprite-native","proportions":{"widthScale":1,"headScale":1},"palette":["#204060","#e0c080","#f0f0f0"],"outline":{"width":0,"color":"#000000"},"shading":"flat","references":[],"notes":"Watercolour sea."}"##;
    const BUOY_GDD: &str = "# Tide Courier\n## Sailing\nThe courier boat sails between buoys; its speed stays between 3 and 6 knots.\n## Storms\nA storm wave knocks one parcel overboard.";
    logger();
    let harness = Rc::new(Harness::default());
    install_provider_usage_ledger(Some(harness.clone()));
    let provider = Rc::new(Scripted {
        text: STYLE,
        replies: vec![Some((900.0, 120.0))],
        streaming: false,
        calls: Cell::new(0),
        chats: Cell::new(0),
    });
    let analysis = StyleAnalysis::new(Some(provider), Some(false));
    sb_rt::run(async move {
        for_campaign("cmp_reef", || {
            sb_rt::start(async move { analysis.analyze(&JsString::from(BUOY_GDD)).await.unwrap() })
        })
        .await;
    })
    .unwrap();
    install_provider_usage_ledger(None);

    let booked = harness.booked.borrow();
    assert_eq!(booked.len(), 1);
    assert_eq!(booked[0].metadata.trigger_name.as_deref(), Some(PURPOSE));
    assert_eq!(booked[0].metadata.campaign_id.as_deref(), Some("cmp_reef"));
}
