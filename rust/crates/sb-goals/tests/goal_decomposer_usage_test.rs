//! `goals/goal-decomposer-usage.test.ts`: every decomposition reply bills the run that asked for
//! the plan, once. The failover cases drive the ported `FallbackChainProvider`.

#![allow(clippy::unwrap_used)]

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::goals::types::{GoalStatus, GoalTree};
use sb_contracts::{AppError, CarriedUsage, LostUsagePart};
use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_goals::goals::decomposition_usage::{
    DecompositionUsage, DecompositionUsageSink, report_failed_attempt_usage,
};
use sb_js::json::Value;
use sb_providers::agents::providers::fallback_chain::{
    FallbackChainOptions, FallbackChainProvider,
};
use support::kit::{
    Logs, Mock, Reply, fails, goal, goal_tree, health, planner, planner_backoff, propose, replan,
    says, usage,
};

/// A plan with no `needsFurtherDecomposition` flag: exactly one call when it parses.
const FLAT_PLAN: &str = r#"{"nodes":[
  {"id":"a","task":"Write the parser for the recipe file format","dependsOn":[]},
  {"id":"b","task":"Add a test that loads three sample recipe files","dependsOn":["a"]}]}"#;

/// A plan whose first node asks for a depth-2 expansion: two calls.
const FLAGGED_PLAN: &str = r#"{"nodes":[
  {"id":"a","task":"Build the recipe importer end to end","dependsOn":[],"needsFurtherDecomposition":true},
  {"id":"b","task":"Write the importer's user guide page","dependsOn":["a"]}]}"#;

const TASK: &str =
    "Import recipes from three file formats, validate them, and show the import report";

fn with_usage(text: &str, input: f64, output: f64) -> Reply {
    Reply {
        usage: Some(usage(input, output)),
        ..says(text)
    }
}

fn provider(name: &str, replies: Vec<Reply>) -> Rc<Mock> {
    Mock::new(name, false, replies)
}

type Records = Rc<RefCell<Vec<DecompositionUsage>>>;

fn sink() -> (DecompositionUsageSink, Records) {
    let records = Records::default();
    let into = records.clone();
    let sink: DecompositionUsageSink = Rc::new(move |u| {
        into.borrow_mut().push(u);
        Ok(())
    });
    (sink, records)
}

fn record(provider: &str, input: f64, output: f64) -> DecompositionUsage {
    DecompositionUsage {
        provider: provider.to_owned(),
        model: None,
        usage: usage(input, output),
    }
}

fn plan(decomposer: &support::kit::Planner, on_usage: DecompositionUsageSink) -> GoalTree {
    let options = DecomposeOptions {
        signal: None,
        on_usage: Some(on_usage),
    };
    propose(decomposer, "s1", TASK, options).unwrap()
}

/// A chain logs its failover through `getLogger`, which throws before a logger was made.
fn chain(first: Rc<Mock>, second: Rc<Mock>) -> Rc<dyn IAIProvider> {
    if sb_log::logger().is_none() {
        drop(Logs::start());
    }
    let members: Vec<Rc<dyn IAIProvider>> = vec![first, second];
    let options = FallbackChainOptions {
        attempt_timeout_ms: Some(5000.0),
        ..FallbackChainOptions::default()
    };
    Rc::new(FallbackChainProvider::new(members, options, &health()).unwrap())
}

fn total(records: &Records, pick: fn(&TokenUsage) -> f64) -> f64 {
    records.borrow().iter().map(|r| pick(&r.usage)).sum()
}

fn text(meta: &Value, key: &str) -> String {
    meta.get(key)
        .and_then(Value::as_str)
        .map(sb_js::JsString::to_string_lossy)
        .unwrap_or_default()
}

#[test]
fn a_non_streamed_plan_call_reaches_the_sink_once_with_the_tokens_the_provider_billed() {
    let planner_provider = provider("planner", vec![with_usage(FLAT_PLAN, 1800.0, 600.0)]);
    let (on_usage, records) = sink();
    let tree = plan(&planner(planner_provider.clone(), 1.0), on_usage);

    assert_eq!(tree.nodes.len(), 3);
    assert_eq!(planner_provider.chats(), 1);
    assert_eq!(*records.borrow(), [record("planner", 1800.0, 600.0)]);
}

#[test]
fn a_streamed_plan_call_reaches_the_sink_once_with_the_tokens_the_provider_billed() {
    let streaming = Mock::new(
        "planner-stream",
        true,
        vec![with_usage(FLAT_PLAN, 2100.0, 350.0)],
    );
    let (on_usage, records) = sink();
    plan(&planner(streaming.clone(), 1.0), on_usage);

    assert_eq!(streaming.streams(), 1);
    assert_eq!(*records.borrow(), [record("planner-stream", 2100.0, 350.0)]);
}

#[test]
fn a_round_that_threw_and_a_round_that_answered_count_once_the_reply_not_the_attempt() {
    let logs = Logs::start();
    let p = provider(
        "planner",
        vec![
            fails("upstream 503 Service Unavailable"),
            with_usage(FLAT_PLAN, 1500.0, 400.0),
        ],
    );
    let (on_usage, records) = sink();
    plan(&planner_backoff(p.clone(), 1.0, &[0.0, 0.0]), on_usage);

    assert_eq!(p.chats(), 2);
    assert_eq!(*records.borrow(), [record("planner", 1500.0, 400.0)]);
    let warned = logs
        .warning("Goal decomposition attempt 1/2 failed")
        .unwrap();
    assert!(text(&warned.meta, "usage").contains("not measured"));
}

#[test]
fn a_failover_to_the_chains_second_member_bills_that_member_once_and_the_failed_one_not_at_all() {
    let first = provider(
        "primary",
        vec![fails(
            "Invalid request: model is not supported on this plan",
        )],
    );
    let second = provider("backup", vec![with_usage(FLAT_PLAN, 1700.0, 450.0)]);
    let (on_usage, records) = sink();
    plan(
        &planner_backoff(chain(first, second.clone()), 1.0, &[0.0]),
        on_usage,
    );

    assert_eq!(second.chats(), 1);
    assert_eq!(records.borrow().len(), 1);
    let billed = records.borrow()[0].clone();
    assert_eq!(billed.provider, "backup");
    assert_eq!(billed.usage, usage(1700.0, 450.0));
}

#[test]
fn an_empty_answer_the_chain_fell_over_from_is_billed_beside_the_reply_that_replaced_it() {
    let empty = provider("primary", vec![with_usage("", 1600.0, 20.0)]);
    let backup = provider("backup", vec![with_usage(FLAT_PLAN, 1700.0, 450.0)]);
    let (on_usage, records) = sink();
    plan(
        &planner_backoff(chain(empty.clone(), backup.clone()), 1.0, &[0.0]),
        on_usage,
    );

    assert_eq!(empty.chats(), 1);
    assert_eq!(backup.chats(), 1);
    assert_eq!(total(&records, |u| u.input_tokens), 1600.0 + 1700.0);
    assert_eq!(total(&records, |u| u.output_tokens), 20.0 + 450.0);
    assert_eq!(records.borrow().len(), 2);
}

#[test]
fn a_call_that_threw_after_spending_tokens_bills_what_the_chain_hung_on_the_error_once() {
    let logs = Logs::start();
    let mut spent = fails("upstream 503 Service Unavailable");
    spent.error.as_mut().unwrap().spend = Some(Box::new(CarriedUsage {
        usage: Some(usage(1400.0, 30.0)),
        usage_by: Vec::new(),
    }));
    let p = provider("planner", vec![spent, with_usage(FLAT_PLAN, 1500.0, 400.0)]);
    let (on_usage, records) = sink();
    plan(&planner_backoff(p.clone(), 1.0, &[0.0, 0.0]), on_usage);

    assert_eq!(p.chats(), 2);
    assert_eq!(
        *records.borrow(),
        [
            record("planner", 1400.0, 30.0),
            record("planner", 1500.0, 400.0)
        ]
    );
    let warned = logs
        .warning("Goal decomposition attempt 1/2 failed")
        .unwrap();
    assert_eq!(
        text(&warned.meta, "usage"),
        "billed from the chain's record of the lost attempts"
    );
}

#[test]
fn a_refused_plan_and_its_retry_are_two_replies_and_both_are_billed() {
    let p = provider(
        "planner",
        vec![
            with_usage("I could not decide on a plan.", 1200.0, 900.0),
            with_usage(FLAT_PLAN, 1300.0, 500.0),
        ],
    );
    let (on_usage, records) = sink();
    plan(&planner(p.clone(), 1.0), on_usage);

    assert_eq!(p.chats(), 2);
    assert_eq!(total(&records, |u| u.input_tokens), 2500.0);
    assert_eq!(total(&records, |u| u.output_tokens), 1400.0);
    assert_eq!(records.borrow().len(), 2);
}

#[test]
fn a_depth_2_expansion_is_its_own_call_and_is_billed_beside_the_root_plan() {
    let p = provider(
        "planner",
        vec![
            with_usage(FLAGGED_PLAN, 1800.0, 600.0),
            with_usage(FLAT_PLAN, 900.0, 300.0),
        ],
    );
    let (on_usage, records) = sink();
    plan(&planner(p.clone(), 3.0), on_usage);

    assert_eq!(p.chats(), 2);
    let inputs: Vec<f64> = records
        .borrow()
        .iter()
        .map(|r| r.usage.input_tokens)
        .collect();
    assert_eq!(inputs, [1800.0, 900.0]);
}

#[test]
fn a_reactive_re_plan_is_billed_too() {
    let p = provider("planner", vec![with_usage(FLAT_PLAN, 1100.0, 250.0)]);
    let tree = goal_tree(
        "root",
        TASK,
        vec![
            goal("root", None, TASK, 0.0, GoalStatus::Executing),
            goal(
                "n1",
                Some("root"),
                "Parse the files",
                1.0,
                GoalStatus::Executing,
            ),
        ],
    );
    let (on_usage, records) = sink();
    let decomposer = planner(p, 3.0);
    let updated = replan(&decomposer, tree, "n1", "the parser threw", Some(on_usage));

    assert!(updated.is_some());
    assert_eq!(*records.borrow(), [record("planner", 1100.0, 250.0)]);
}

fn not_measured(name: &str, reply: Reply, reason: &str) {
    let logs = Logs::start();
    let p = provider(name, vec![reply]);
    let (on_usage, records) = sink();
    plan(&planner(p, 1.0), on_usage);

    assert!(records.borrow().is_empty());
    let warned = logs
        .warning("Goal decomposition usage not measured — nothing billed for this call")
        .unwrap();
    let expected = support::record(vec![("provider", name.into()), ("reason", reason.into())]);
    assert_eq!(warned.meta, expected);
}

#[test]
fn a_reply_with_no_usage_field_is_logged_as_not_measured_and_writes_no_zero() {
    let reply = Reply {
        usage: None,
        ..says(FLAT_PLAN)
    };
    not_measured("silent", reply, "the provider returned no usage field");
}

#[test]
fn a_reply_whose_usage_reads_0_in_and_0_out_is_not_measured_either_the_parsers_default_for_a_missing_field()
 {
    not_measured(
        "zeroes",
        with_usage(FLAT_PLAN, 0.0, 0.0),
        "the provider reported 0 input and 0 output tokens",
    );
}

#[test]
fn bills_each_usage_by_part_under_its_own_provider_and_model_not_the_chains_name() {
    let (on_usage, records) = sink();
    let part = LostUsagePart {
        provider: "member-a".to_owned(),
        model: Some("model-a".to_owned()),
        usage: usage(300.0, 0.0),
    };
    let mut error = AppError::new("all failed");
    error.spend = Some(Box::new(CarriedUsage {
        usage: Some(usage(300.0, 0.0)),
        usage_by: vec![part],
    }));

    assert!(report_failed_attempt_usage(Some(&on_usage), &error, "chain(a→b)", None).unwrap());
    assert_eq!(
        *records.borrow(),
        [DecompositionUsage {
            provider: "member-a".to_owned(),
            model: Some("model-a".to_owned()),
            usage: usage(300.0, 0.0),
        }]
    );
}
