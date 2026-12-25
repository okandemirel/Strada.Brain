//! `src/campaign/visual-conformance-usage.test.ts`: the check bills the campaign's spend. The
//! process ledger (agent-core's, a later unit) is a stand-in that does what it does as far as
//! these tests look: the token totals and, for a call no run owns, the cost-ledger row.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use sb_acceptance::campaign::visual_conformance::*;
use sb_budget::agents::providers::billed_call::{
    ProviderCallBilling, ProviderUsageLedger, ServedUsage, install_provider_usage_ledger,
};
use sb_budget::budget::budget_types::BudgetSource;
use sb_budget::budget::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use sb_budget::campaign::campaign_billing::for_campaign;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, StopReason,
    TokenUsage, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_rt::start;

const PURPOSE: &str = "visual-conformance";
const PROVIDER: &str = "deepseek";
const UNMEASURED: &str = "Provider call usage not measured — nothing billed for this call";

struct Row {
    amount: f64,
    source: BudgetSource,
    trigger: String,
    campaign: Option<String>,
    tokens: (f64, f64),
}

#[derive(Default)]
struct Ledger {
    input: Cell<f64>,
    output: Cell<f64>,
    booked: RefCell<Vec<Row>>,
}

impl ProviderUsageLedger for Ledger {
    fn record(&self, served: ServedUsage, billing: &ProviderCallBilling) -> Result<(), AppError> {
        let usage = &served.usage;
        self.input.set(self.input.get() + usage.input_tokens);
        self.output.set(self.output.get() + usage.output_tokens);
        if let ProviderCallBilling::Ownerless(owner) = billing {
            let cost = estimate_cost_with_cache(
                &CacheableTokenUsage {
                    input_tokens: usage.input_tokens,
                    output_tokens: usage.output_tokens,
                    model: served.model.clone(),
                    ..CacheableTokenUsage::default()
                },
                &served.provider,
            );
            if cost > 0.0 {
                self.booked.borrow_mut().push(Row {
                    amount: cost,
                    source: owner.ownerless,
                    trigger: owner.purpose.clone(),
                    campaign: owner.campaign_id.clone(),
                    tokens: (usage.input_tokens, usage.output_tokens),
                });
            }
        }
        Ok(())
    }
}

impl Ledger {
    fn install() -> Rc<Self> {
        let ledger = Rc::new(Self::default());
        install_provider_usage_ledger(Some(ledger.clone()));
        ledger
    }

    fn counted(&self) -> (f64, f64) {
        (self.input.get(), self.output.get())
    }

    /// One row per call, in call order; the counters hold the sum.
    fn billed_as_campaign_work(&self, calls: &[(f64, f64)]) {
        let sum = calls.iter().fold((0.0, 0.0), |a, c| (a.0 + c.0, a.1 + c.1));
        assert_eq!(self.counted(), sum);
        let booked = self.booked.borrow();
        assert_eq!(booked.len(), calls.len());
        for (row, call) in booked.iter().zip(calls) {
            let price = estimate_cost_with_cache(
                &CacheableTokenUsage {
                    input_tokens: call.0,
                    output_tokens: call.1,
                    ..CacheableTokenUsage::default()
                },
                PROVIDER,
            );
            assert!(price > 0.0);
            assert_eq!(row.source, BudgetSource::Chat);
            assert_eq!(row.trigger, PURPOSE);
            assert_eq!(row.tokens, *call);
            assert!((row.amount - price).abs() < 1e-12);
        }
    }
}

struct Scripted {
    replies: Vec<(&'static str, Option<(f64, f64)>)>,
    calls: RefCell<Vec<Vec<ConversationMessage>>>,
}

#[async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        PROVIDER.to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _: &JsString,
        messages: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let at = self.calls.borrow().len().min(self.replies.len() - 1);
        self.calls.borrow_mut().push(messages);
        let (text, usage) = self.replies[at];
        Ok(ProviderResponse {
            text: text.into(),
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
        })
    }
}

fn scripted(replies: Vec<(&'static str, Option<(f64, f64)>)>) -> Rc<Scripted> {
    Rc::new(Scripted {
        replies,
        calls: RefCell::default(),
    })
}

/// A directory holding one tiny frame.
struct Frame(PathBuf);

impl Frame {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sb-vc-usage-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut png = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        png.extend([0_u8; 32]);
        std::fs::write(dir.join("frame.png"), png).unwrap();
        Self(dir)
    }

    fn path(&self) -> String {
        self.0.join("frame.png").to_string_lossy().into_owned()
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn logs() {
    static DIR: OnceLock<()> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("sb-vc-logs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        create_logger("info", &dir.join("test.log").to_string_lossy()).unwrap();
    });
}

/// One check of the frame at `path`, as work of `campaign` if one is named.
fn judge(
    provider: &Rc<Scripted>,
    path: Option<String>,
    campaign: Option<&'static str>,
) -> VisualConformance {
    let look = LookDescription {
        found: true,
        text: Some("paper-cut lanterns in warm amber over a night sky of deep indigo".into()),
        ..LookDescription::default()
    };
    let frame = FrameSelection {
        path,
        ..FrameSelection::default()
    };
    let provider: (Rc<dyn IAIProvider>, String) = (provider.clone(), PROVIDER.to_owned());
    let out: Rc<RefCell<Option<VisualConformance>>> = Rc::default();
    let slot = out.clone();
    sb_rt::run(async move {
        let call = move || start(judge_visual_conformance(look, frame, Some(provider)));
        let task = match campaign {
            Some(id) => for_campaign(id, call),
            None => call(),
        };
        *slot.borrow_mut() = Some(task.await.unwrap());
    })
    .unwrap();
    out.take().unwrap()
}

#[test]
fn one_vision_call_books_its_tokens_once_counters_and_one_cost_row_source_chat_trigger_visual_conformance()
 {
    logs();
    let ledger = Ledger::install();
    let provider = scripted(vec![(
        "Amber lanterns over an indigo sky.\nMATCH: yes",
        Some((1700.0, 45.0)),
    )]);
    let frame = Frame::new();
    let result = judge(&provider, Some(frame.path()), None);
    assert_eq!(result.status, VisualCheckStatus::Checked);
    assert_eq!(result.matches, Some(true));
    let calls = provider.calls.borrow();
    assert_eq!(calls.len(), 1);
    let ConversationMessage::User(message) = &calls[0][0] else {
        panic!("not a user message");
    };
    let UserContent::Blocks(blocks) = &message.content else {
        panic!("not blocks");
    };
    assert!(matches!(
        &blocks[1],
        MessageContent::Image { source: ImageSource::Base64 { media_type, .. } }
            if media_type == "image/png"
    ));
    ledger.billed_as_campaign_work(&[(1700.0, 45.0)]);
}

#[test]
fn a_check_made_for_a_campaign_books_its_row_to_that_campaign_task_73() {
    logs();
    let ledger = Ledger::install();
    let provider = scripted(vec![(
        "Amber lanterns over an indigo sky.\nMATCH: yes",
        Some((1700.0, 45.0)),
    )]);
    let frame = Frame::new();
    judge(&provider, Some(frame.path()), Some("cmp_lantern"));
    let booked = ledger.booked.borrow();
    assert_eq!(booked.len(), 1);
    assert_eq!(booked[0].trigger, PURPOSE);
    assert_eq!(booked[0].campaign.as_deref(), Some("cmp_lantern"));
}

#[test]
fn two_checks_bill_two_rows_one_per_provider_call_each_at_its_own_replys_cost() {
    logs();
    let ledger = Ledger::install();
    let provider = scripted(vec![
        ("Amber lanterns.\nMATCH: yes", Some((1700.0, 45.0))),
        ("An empty sky.\nMATCH: no", Some((1650.0, 38.0))),
    ]);
    let frame = Frame::new();
    let first = judge(&provider, Some(frame.path()), None);
    let second = judge(&provider, Some(frame.path()), None);
    assert_eq!([first.matches, second.matches], [Some(true), Some(false)]);
    assert_eq!(provider.calls.borrow().len(), 2);
    ledger.billed_as_campaign_work(&[(1700.0, 45.0), (1650.0, 38.0)]);
}

#[test]
fn a_check_that_never_reaches_the_provider_no_frame_bills_nothing() {
    logs();
    let ledger = Ledger::install();
    let provider = scripted(vec![("unused", Some((1.0, 1.0)))]);
    let result = judge(&provider, None, None);
    assert_eq!(result.status, VisualCheckStatus::NotChecked);
    assert!(provider.calls.borrow().is_empty());
    assert!(ledger.booked.borrow().is_empty());
    assert_eq!(ledger.counted(), (0.0, 0.0));
}

#[test]
fn a_reply_with_no_usage_books_nothing_counts_nothing_and_says_it_was_not_measured() {
    logs();
    let ledger = Ledger::install();
    let provider = scripted(vec![("Amber lanterns.\nMATCH: yes", None)]);
    let frame = Frame::new();
    let result = judge(&provider, Some(frame.path()), None);
    assert_eq!(result.status, VisualCheckStatus::Checked);
    assert_eq!(provider.calls.borrow().len(), 1);
    assert!(ledger.booked.borrow().is_empty());
    assert_eq!(ledger.counted(), (0.0, 0.0));
    assert!(get_log_ring_buffer().iter().any(|e| {
        e.message.to_string_lossy() == UNMEASURED
            && e.meta.as_ref().is_some_and(|m| {
                m.get("purpose").and_then(sb_js::json::Value::as_str)
                    == Some(&JsString::from(PURPOSE))
            })
    }));
}
