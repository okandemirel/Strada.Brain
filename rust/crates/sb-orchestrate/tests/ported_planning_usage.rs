//! `src/agents/supervisor-planning-usage.test.ts`: real admission, real brain, real decomposer;
//! only the provider and the node executor are seams.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod sup1_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::{Orchestrator, SupervisorAdmissionRequest};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_js::JsString;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_rt::start;
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use sup1_support::admission::*;
use sup1_support::*;

const PLAN: &str = r#"{"nodes":[
 {"id":"a","task":"Write the parser for the recipe file format","dependsOn":[]},
 {"id":"b","task":"Add a test that loads three sample recipe files","dependsOn":["a"]}]}"#;

/// Long enough for the real classifier to call it complex.
const PROMPT: &str = "Import recipes from three file formats, validate them, and show the import report, which spans the parser, the validation rules and the report view";

#[test]
fn bills_the_plan_calls_tokens_once_to_the_tasks_usage_record_the_rate_limiter_and_the_metrics() {
    run(async {
        let planner = Fixed::new("planner", false, PLAN, (1800.0, 600.0));
        let decomposer = decomposer(planner.clone());
        let brain = brain(decomposer.clone(), 2.0, None);
        brain.set_execute_node(Rc::new(|node, _, _| start(async move { Ok(ok(&node.id)) })));
        let metrics = Rc::new(MetricsCollector::new());
        let limiter = Rc::new(RateLimiter::new(RateLimitOptions::default(), None).unwrap());
        let mut opts = admission_options(Providers {
            provider: Fixed::new("mock", false, "", (0.0, 0.0)),
            active: "mock",
        });
        opts.supervisor_brain = Some(Rc::new(brain));
        opts.goal_decomposer = Some(decomposer);
        opts.metrics = Some(metrics.clone());
        opts.rate_limiter = Some(limiter.clone());
        let orchestrator = Orchestrator::new(opts).unwrap();
        let billed = Rc::new(RefCell::new(Vec::new()));
        let seen = billed.clone();
        let request = SupervisorAdmissionRequest {
            prompt: JsString::from(PROMPT),
            chat_id: "chat-1".to_string(),
            channel_type: Some("cli".to_string()),
            on_usage: Some(Rc::new(move |usage: TaskUsageEvent| {
                seen.borrow_mut()
                    .push((usage.provider, usage.input_tokens, usage.output_tokens));
                Ok(())
            })),
            ..SupervisorAdmissionRequest::default()
        };

        let decision = orchestrator
            .evaluate_supervisor_admission(request)
            .await
            .unwrap();

        assert_eq!(decision.path(), "supervisor");
        assert_eq!(planner.calls.get(), 1);
        assert_eq!(*billed.borrow(), [("planner".to_string(), 1800.0, 600.0)]);
        let limited = limiter.get_snapshot();
        assert_eq!(limited.tokens_today, 2400.0);
        let measured = metrics.get_snapshot(None);
        assert_eq!(measured.total_tokens.input, 1800.0);
        assert_eq!(measured.total_tokens.output, 600.0);
        assert_eq!(measured.provider_name, "planner");
    });
}
