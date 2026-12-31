//! A cost record that fails comes back from each sink of the accounting, as the original's throw
//! does.

#![allow(clippy::unwrap_used)]

mod common_eng2;

use std::rc::Rc;

use common_eng2::deps::routing;
use sb_budget::agents::providers::billed_call::{
    OnUsage, ProviderCallBilling, RunBilling, ServedUsage,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_engine::agent_core::engine::accounting::*;
use sb_engine::agent_core::engine::engine_deps::RoutingContextSource;
use sb_turn::agents::orchestrator_supervisor_routing::accounting::{
    UsageMetrics, UsageRateLimiter,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorRoutingContext;

const LOCKED: &str = "database is locked";

struct Nothing;

impl RoutingContextSource for Nothing {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        routing()
    }
}

impl AccountingDeps for Nothing {
    fn resolve_task_run_id(&self, _: Option<&str>, _: Option<&str>) -> Option<String> {
        None
    }
    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        None
    }
    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>> {
        None
    }
    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>> {
        None
    }
    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>> {
        None
    }
}

fn refusing() -> OnUsage {
    Rc::new(|_| Err(AppError::new(LOCKED)))
}

fn usage() -> TokenUsage {
    TokenUsage {
        input_tokens: 10.0,
        output_tokens: 5.0,
        total_tokens: 15.0,
        ..TokenUsage::default()
    }
}

#[test]
fn a_consensus_reviewers_cost_that_cannot_be_recorded_fails_the_consensus_sink() {
    let sink = consensus_usage_sink(Rc::new(Nothing), Some(refusing()));
    let failed = sink(TaskUsageEvent {
        provider: "p".to_owned(),
        model: None,
        input_tokens: 10.0,
        output_tokens: 5.0,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
    });
    assert_eq!(failed.unwrap_err().message, LOCKED);
}

#[test]
fn an_auxiliary_calls_cost_that_cannot_be_recorded_is_the_callers_failure() {
    let sink = refusing();
    let failed = record_auxiliary_usage(&Nothing, "p", Some(&usage()), Some(&*sink), None);
    assert_eq!(failed.unwrap_err().message, LOCKED);
}

#[test]
fn a_run_billed_call_whose_cost_cannot_be_recorded_fails_at_the_process_ledger() {
    let ledger = create_provider_usage_ledger(ProviderUsageLedgerDeps::default());
    let failed = ledger.record(
        ServedUsage {
            provider: "p".to_owned(),
            model: None,
            usage: usage(),
        },
        &ProviderCallBilling::Run(RunBilling {
            purpose: "a-purpose".to_owned(),
            on_usage: Some(refusing()),
            served: None,
        }),
    );
    assert_eq!(failed.unwrap_err().message, LOCKED);
}
