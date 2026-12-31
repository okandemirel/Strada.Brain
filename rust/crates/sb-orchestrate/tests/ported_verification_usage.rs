//! `src/supervisor/supervisor-verification-usage.test.ts`: the real verifier billing through the
//! real process ledger; only the provider is scripted.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod sup1_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::install_provider_usage_ledger;
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_contracts::agents::supervisor::supervisor_types::WorkerUsageEvent;
use sb_contracts::supervisor::supervisor_types::SupervisorContext;
use sb_contracts::{AppError, CarriedUsage};
use sb_engine::agent_core::engine::accounting::{
    CostBook, ProviderUsageLedgerDeps, create_provider_usage_ledger,
};
use sb_goals::supervisor::supervisor_types::{Verdict, VerificationVerdict};
use sb_log::logger::get_log_ring_buffer;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use sup1_support::verifier::*;
use sup1_support::*;

const APPROVE: &str = r#"{"verdict":"approve"}"#;

#[derive(Default)]
struct Book(RefCell<usize>);

impl CostBook for Book {
    fn record_cost(&self, _: f64, _: BudgetSource, _: CostMetadata) -> Result<(), AppError> {
        *self.0.borrow_mut() += 1;
        Ok(())
    }
}

struct Harness {
    metrics: Rc<MetricsCollector>,
    limiter: Rc<RateLimiter>,
    booked: Rc<Book>,
    events: Rc<RefCell<Vec<WorkerUsageEvent>>>,
}

impl Harness {
    fn install() -> Self {
        let metrics = Rc::new(MetricsCollector::new());
        let limiter = Rc::new(RateLimiter::new(RateLimitOptions::default(), None).unwrap());
        let booked = Rc::new(Book::default());
        install_provider_usage_ledger(Some(create_provider_usage_ledger(
            ProviderUsageLedgerDeps {
                metrics: Some(metrics.clone()),
                rate_limiter: Some(limiter.clone()),
                budget: Some(booked.clone()),
            },
        )));
        Self {
            metrics,
            limiter,
            booked,
            events: Rc::default(),
        }
    }

    /// A chat of this run, its `onUsage` recorded.
    fn context(&self) -> SupervisorContext {
        let mut context = chat_context();
        let events = self.events.clone();
        context.envelope.on_usage = Some(Rc::new(move |event| {
            events.borrow_mut().push(event);
            Ok(())
        }));
        context
    }

    fn counted(&self) -> (f64, f64, f64) {
        let totals = self.metrics.get_snapshot(None).total_tokens;
        (
            totals.input,
            totals.output,
            self.limiter.get_snapshot().tokens_today,
        )
    }

    /// The `(provider, model, input, output)` of every event.
    fn events(&self) -> Vec<(String, Option<String>, f64, f64)> {
        self.events
            .borrow()
            .iter()
            .map(|e| {
                (
                    e.provider.clone(),
                    e.model.clone(),
                    e.input_tokens,
                    e.output_tokens,
                )
            })
            .collect()
    }

    fn booked(&self) -> usize {
        *self.booked.0.borrow()
    }
}

fn kimi(reviewer: &Rc<Reviewer>) -> Manager {
    Manager {
        candidates: Some(vec![
            ("Claude", "model-a"),
            ("Kimi (Moonshot)", "invented-coder"),
        ]),
        available: vec![("Kimi (Moonshot)", "invented-coder")],
        builds: Some(("kimi", reviewer.clone())),
        any_name: false,
    }
}

fn approves(usage: Option<(f64, f64)>) -> Reply {
    Reply {
        chunks: vec![APPROVE],
        result: Ok(response(APPROVE, usage)),
    }
}

async fn review(
    harness: &Harness,
    reviewer: &Rc<Reviewer>,
    streaming: Option<bool>,
) -> VerificationVerdict {
    let verify = verifier(kimi(reviewer), streaming);
    verify(worker_node(), harness.context()).await.unwrap()
}

fn event(input: f64, output: f64) -> (String, Option<String>, f64, f64) {
    (
        "kimi".to_string(),
        Some("invented-coder".to_string()),
        input,
        output,
    )
}

#[test]
fn a_streamed_review_reaches_the_runs_on_usage_once_and_the_counters_once_and_books_no_ledger_row_of_its_own()
 {
    run(async {
        let harness = Harness::install();
        let reviewer = Reviewer::new("kimi", true, approves(Some((1200.0, 300.0))));
        let verdict = review(&harness, &reviewer, None).await;
        assert_eq!(verdict.verdict, Verdict::Approve);
        assert_eq!(reviewer.streams.get(), 1);
        assert_eq!(harness.events(), [event(1200.0, 300.0)]);
        assert_eq!(harness.counted(), (1200.0, 300.0, 1500.0));
        assert_eq!(harness.booked(), 0);
    });
}

#[test]
fn bills_the_review_to_the_model_that_was_asked_which_a_bare_reviewers_reply_does_not_name() {
    run(async {
        let harness = Harness::install();
        let reviewer = Reviewer::new("kimi", false, approves(Some((10.0, 5.0))));
        review(&harness, &reviewer, None).await;
        assert_eq!(harness.events(), [event(10.0, 5.0)]);
    });
}

#[test]
fn a_non_streamed_review_streaming_enabled_false_bills_the_same_way() {
    run(async {
        let harness = Harness::install();
        let reviewer = Reviewer::new("kimi", false, approves(Some((1200.0, 300.0))));
        let verdict = review(&harness, &reviewer, Some(false)).await;
        assert_eq!(verdict.verdict, Verdict::Approve);
        assert_eq!(reviewer.chats.get(), 1);
        assert_eq!(harness.events(), [event(1200.0, 300.0)]);
        assert_eq!(harness.counted(), (1200.0, 300.0, 1500.0));
        assert_eq!(harness.booked(), 0);
    });
}

#[test]
fn a_review_that_came_back_with_no_usage_bills_nothing_and_says_it_was_not_measured() {
    run(async {
        let harness = Harness::install();
        let reviewer = Reviewer::new("kimi", true, approves(None));
        let verdict = review(&harness, &reviewer, None).await;
        assert_eq!(verdict.verdict, Verdict::Approve);
        assert!(harness.events().is_empty());
        assert_eq!(harness.counted(), (0.0, 0.0, 0.0));
        let warned = get_log_ring_buffer().into_iter().any(|line| {
            let says = |key: &str, value: &str| {
                line.meta
                    .as_ref()
                    .and_then(|meta| meta.get(key))
                    .and_then(sb_js::json::Value::as_str)
                    .is_some_and(|found| found.to_string_lossy() == value)
            };
            line.level.name() == "warn"
                && line.message.to_string_lossy()
                    == "Provider call usage not measured — nothing billed for this call"
                && says("purpose", "supervisor-verification")
                && says("provider", "kimi")
        });
        assert!(warned);
    });
}

#[test]
fn a_reviewer_that_throws_having_spent_tokens_is_skipped_and_what_it_spent_is_billed_once() {
    run(async {
        let harness = Harness::install();
        let mut error = AppError::new("the reviewer fell over mid-reply");
        error.spend = Some(Box::new(CarriedUsage {
            usage: response("", Some((900.0, 10.0))).usage,
            usage_by: Vec::new(),
        }));
        let reply = Reply {
            chunks: Vec::new(),
            result: Err(error),
        };
        let reviewer = Reviewer::new("kimi", true, reply);
        let verdict = review(&harness, &reviewer, None).await;
        assert_eq!(verdict.verdict, Verdict::Skipped);
        assert_eq!(harness.events(), [event(900.0, 10.0)]);
        assert_eq!(harness.counted(), (900.0, 10.0, 910.0));
    });
}
