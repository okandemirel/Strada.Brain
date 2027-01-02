//! `src/campaign/visual-conformance-usage.test.ts`: the check bills the campaign's spend, over
//! the real process ledger of `sb-testkit`'s usage harness.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use sb_acceptance::campaign::visual_conformance::*;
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
use sb_testkit::tests::helpers::usage_ledger_harness::{
    Counted, UsageLedgerHarness, install_usage_ledger_harness,
};

const PURPOSE: &str = "visual-conformance";
const PROVIDER: &str = "deepseek";
const UNMEASURED: &str = "Provider call usage not measured — nothing billed for this call";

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
    let harness = install_usage_ledger_harness().unwrap();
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
    billed_as_campaign_work(&harness, &[(1700.0, 45.0)]);
}

#[test]
fn a_check_made_for_a_campaign_books_its_row_to_that_campaign_task_73() {
    logs();
    let harness = install_usage_ledger_harness().unwrap();
    let provider = scripted(vec![(
        "Amber lanterns over an indigo sky.\nMATCH: yes",
        Some((1700.0, 45.0)),
    )]);
    let frame = Frame::new();
    judge(&provider, Some(frame.path()), Some("cmp_lantern"));
    let booked = harness.booked();
    assert_eq!(booked.len(), 1);
    assert_eq!(booked[0].metadata.trigger_name.as_deref(), Some(PURPOSE));
    assert_eq!(
        booked[0].metadata.campaign_id.as_deref(),
        Some("cmp_lantern")
    );
}

#[test]
fn two_checks_bill_two_rows_one_per_provider_call_each_at_its_own_replys_cost() {
    logs();
    let harness = install_usage_ledger_harness().unwrap();
    let provider = scripted(vec![
        ("Amber lanterns.\nMATCH: yes", Some((1700.0, 45.0))),
        ("An empty sky.\nMATCH: no", Some((1650.0, 38.0))),
    ]);
    let frame = Frame::new();
    let first = judge(&provider, Some(frame.path()), None);
    let second = judge(&provider, Some(frame.path()), None);
    assert_eq!([first.matches, second.matches], [Some(true), Some(false)]);
    assert_eq!(provider.calls.borrow().len(), 2);
    billed_as_campaign_work(&harness, &[(1700.0, 45.0), (1650.0, 38.0)]);
}

#[test]
fn a_check_that_never_reaches_the_provider_no_frame_bills_nothing() {
    logs();
    let harness = install_usage_ledger_harness().unwrap();
    let provider = scripted(vec![("unused", Some((1.0, 1.0)))]);
    let result = judge(&provider, None, None);
    assert_eq!(result.status, VisualCheckStatus::NotChecked);
    assert!(provider.calls.borrow().is_empty());
    assert!(harness.booked().is_empty());
    assert_eq!(
        harness.counted(),
        Counted {
            input: 0.0,
            output: 0.0,
            daily_tokens: 0.0
        }
    );
}

#[test]
fn a_reply_with_no_usage_books_nothing_counts_nothing_and_says_it_was_not_measured() {
    logs();
    let harness = install_usage_ledger_harness().unwrap();
    let provider = scripted(vec![("Amber lanterns.\nMATCH: yes", None)]);
    let frame = Frame::new();
    let result = judge(&provider, Some(frame.path()), None);
    assert_eq!(result.status, VisualCheckStatus::Checked);
    assert_eq!(provider.calls.borrow().len(), 1);
    assert!(harness.booked().is_empty());
    assert_eq!(
        harness.counted(),
        Counted {
            input: 0.0,
            output: 0.0,
            daily_tokens: 0.0
        }
    );
    assert!(get_log_ring_buffer().iter().any(|e| {
        e.message.to_string_lossy() == UNMEASURED
            && e.meta.as_ref().is_some_and(|m| {
                m.get("purpose").and_then(sb_js::json::Value::as_str)
                    == Some(&JsString::from(PURPOSE))
            })
    }));
}
