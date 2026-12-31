//! `bootstrap-spend-counters.test.ts`: the real wiring over a real `MetricsCollector` and
//! `RateLimiter` and a recording cost ledger, then a billed call.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::bootstrap_spend_counters::{
    RateLimitedDashboard, SpendCountersParams, wire_spend_counters,
};
use sb_budget::agents::providers::billed_call::{
    OwnerlessBilling, ProviderCallBilling, billed_chat, install_provider_usage_ledger,
};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage,
    ToolDefinition, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_engine::agent_core::engine::accounting::CostBook;
use sb_js::JsString;
use sb_log::Level;
use sb_log::logger::{create_logger, get_log_ring_buffer, get_logger};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_replay::TempDir;
use sb_security::security::rate_limiter::{
    RateLimitOptions, RateLimitOverrideSource, RateLimiter, SpendLedgerReader,
};

/// `scriptedProvider("deepseek", [{ text: "ok", usage }])`.
struct Scripted {
    input: f64,
    output: f64,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        "deepseek".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Ok(ProviderResponse {
            text: "ok".into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: self.input,
                output_tokens: self.output,
                total_tokens: self.input + self.output,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

#[derive(Default)]
struct Ledger(RefCell<Vec<(f64, BudgetSource, CostMetadata)>>);

impl SpendLedgerReader for Ledger {
    fn recorded_spend_since(&self, _window_start: f64) -> Result<f64, String> {
        Ok(0.0)
    }
}

impl CostBook for Ledger {
    fn record_cost(
        &self,
        amount: f64,
        source: BudgetSource,
        metadata: CostMetadata,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push((amount, source, metadata));
        Ok(())
    }
}

struct NoOverrides;

impl RateLimitOverrideSource for NoOverrides {
    fn get_settings_override(&self, _key: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
}

#[derive(Default)]
struct Dashboard(RefCell<Vec<Rc<RateLimiter>>>);

impl RateLimitedDashboard for Dashboard {
    fn set_rate_limiter(&self, limiter: Rc<RateLimiter>) {
        self.0.borrow_mut().push(limiter);
    }
}

struct Wired {
    metrics: Rc<MetricsCollector>,
    ledger: Rc<Ledger>,
    dashboard: Dashboard,
}

/// The process's logger, which the billing and the limiter write to. One for this binary.
fn process_logger() -> &'static sb_log::logger::Logger {
    static FOLDER: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let folder = FOLDER.get_or_init(|| TempDir::new().unwrap());
    create_logger("warn", &format!("{}/log.txt", folder.path())).unwrap();
    get_logger().unwrap()
}

fn wire(rate_limiter: Option<Rc<RateLimiter>>) -> Wired {
    let wired = Wired {
        metrics: Rc::new(MetricsCollector::new()),
        ledger: Rc::default(),
        dashboard: Dashboard::default(),
    };
    wire_spend_counters(SpendCountersParams {
        rate_limiter,
        metrics: wired.metrics.clone(),
        overrides: &NoOverrides,
        ledger: wired.ledger.clone(),
        dashboard: Some(&wired.dashboard),
        logger: process_logger(),
    })
    .unwrap();
    wired
}

fn call(input: f64, output: f64, purpose: &str) {
    let billing = ProviderCallBilling::Ownerless(OwnerlessBilling {
        purpose: purpose.to_owned(),
        ownerless: BudgetSource::Daemon,
        campaign_id: None,
        served: None,
    });
    let provider = Rc::new(Scripted { input, output });
    sb_rt::run(async move {
        billed_chat(
            provider,
            billing,
            JsString::from("s"),
            vec![ConversationMessage::User(UserMessage {
                content: UserContent::Text("Summarize the greenhouse log.".into()),
            })],
            Vec::new(),
            None,
        )
        .await
        .unwrap();
    })
    .unwrap();
}

#[test]
fn wire_spend_counters_installs_the_provider_usage_ledger_task_71_a_background_call_then_reaches_api_metrics_the_rate_limiter_s_daily_total_and_the_cost_ledger()
 {
    process_logger();
    let rate_limiter = Rc::new(RateLimiter::new(RateLimitOptions::default(), None).unwrap());
    let wired = wire(Some(rate_limiter.clone()));
    call(6_000.0, 500.0, "session-summary");

    let total = wired.metrics.get_snapshot(None).total_tokens;
    assert_eq!((total.input, total.output), (6_000.0, 500.0));
    assert_eq!(rate_limiter.get_snapshot().tokens_today, 6_500.0);
    let booked = wired.ledger.0.borrow();
    assert_eq!(booked.len(), 1);
    let (_, source, metadata) = &booked[0];
    assert_eq!(*source, BudgetSource::Daemon);
    assert_eq!(metadata.trigger_name.as_deref(), Some("session-summary"));
    assert_eq!(metadata.tokens_in, Some(6_000.0));
    assert_eq!(metadata.tokens_out, Some(500.0));
    // The block it was moved with still runs: the live limiter is handed to the dashboard.
    let handed = wired.dashboard.0.borrow();
    assert_eq!(handed.len(), 1);
    assert!(Rc::ptr_eq(&handed[0], &rate_limiter));
    install_provider_usage_ledger(None);
}

#[test]
fn wire_spend_counters_installs_the_provider_usage_ledger_task_71_with_the_rate_limiter_off_the_default_metrics_and_the_cost_ledger_still_see_the_call()
 {
    process_logger();
    let wired = wire(None);
    call(1_000.0, 100.0, "chain-synthesis");

    let total = wired.metrics.get_snapshot(None).total_tokens;
    assert_eq!((total.input, total.output), (1_000.0, 100.0));
    assert_eq!(wired.ledger.0.borrow().len(), 1);
    assert!(wired.dashboard.0.borrow().is_empty());
    assert!(!get_log_ring_buffer().iter().any(|e| {
        e.level == Level::Warn
            && e.message.to_string_lossy()
                == "Provider call not billed — no usage ledger is installed"
    }));
    install_provider_usage_ledger(None);
}
