//! Edges of the chain runs that `record.ts` does not draw; the expected values are the original's.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn4_mock;

use std::rc::Rc;

use lrn4_mock::*;
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolExecutionResult};
use sb_contracts::learning::chains::chain_types::ChainResilienceConfig;
use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_learning::learning::chains::mapping::StepOutputs;
use sb_learning::learning::chains::tool::AnyChainMetadata;
use sb_learning::learning::chains::{CompositeTool, CompositeToolMetadata, execute_rollback};

/// Runs `steps` in parallel batches of `branches`.
fn execute(
    steps: &[(&str, &str, &[&str])],
    branches: f64,
    registry: &Rc<Registry>,
    bus: &Rc<Bus>,
) -> ToolExecutionResult {
    let tool = CompositeTool::new(
        CompositeToolMetadata {
            name: "chain".into(),
            description: "A test chain".into(),
            input_schema: input("{}"),
            chain_metadata: AnyChainMetadata::V2(Rc::new(v2_steps(steps, "[]"))),
            resilience_config: Some(ChainResilienceConfig {
                rollback_enabled: false,
                parallel_enabled: true,
                max_parallel_branches: branches,
                compensation_timeout_ms: 5000.0,
            }),
        },
        registry.clone(),
        bus.clone(),
    );
    run(async move { tool.execute(input("{}"), context()).await.unwrap() })
}

#[test]
fn a_branch_count_that_is_not_a_number_runs_no_step() {
    let registry = Rc::new(Registry::with(|_, _| ok("ok")));
    let bus: Rc<Bus> = Rc::default();

    let result = execute(
        &[("s0", "tool_a", &[]), ("s1", "tool_b", &[])],
        f64::NAN,
        &registry,
        &bus,
    );

    assert!(registry.names_executed().is_empty());
    assert_eq!(result.is_error, None);
    assert_eq!(result.content, JsString::new());
    let event = bus.executed();
    assert!(event.success);
    assert_eq!(event.parallel_branches, Some(2.0));
}

/// A failed step called `""` does not end the run, but its wave is aborted: the later batches of
/// that wave are cancelled, and the next wave runs.
#[test]
fn a_failed_step_without_an_id_cancels_the_later_batches_of_its_wave() {
    let registry = Rc::new(Registry::with(|name, _| match name {
        "tool_b" => ok("ok"),
        _ => failed("fail"),
    }));
    let bus: Rc<Bus> = Rc::default();

    let result = execute(
        &[
            ("", "tool_a", &[]),
            ("s1", "tool_b", &[]),
            ("s2", "tool_c", &["s1"]),
        ],
        1.0,
        &registry,
        &bus,
    );

    assert_eq!(registry.names_executed(), ["tool_a", "tool_c"]);
    assert!(
        result
            .content
            .to_string_lossy()
            .starts_with("Chain 'chain' failed at step 's2'. Forward-recovery")
    );
    let event = bus.executed();
    assert_eq!(event.cancelled_steps, Some(vec!["s1".into()]));
    assert_eq!(event.step_results.len(), 2);
}

/// `{}["__proto__"]` is an object, and it prints as `{}`.
#[test]
fn a_completed_step_without_an_output_is_compensated_from_an_empty_one() {
    let seen: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
    let calls = seen.clone();
    let registry = Rc::new(Registry::with(move |_, given| {
        let given = stringify(&Value::Object(given.clone())).unwrap();
        calls.borrow_mut().push(given);
        ok("undone")
    }));
    let metadata = v2_metadata(
        r#"{"version":2,"toolSequence":["tool_a","tool_b"],"steps":[
          {"stepId":"step_0","toolName":"tool_a","dependsOn":[],"reversible":true,
           "compensatingAction":{"toolName":"undo_a","inputMappings":{"p":"__proto__","q":"path"}}},
          {"stepId":"step_1","toolName":"tool_b","dependsOn":["step_0"],"reversible":true}],
          "parameterMappings":[],"isFullyReversible":true,"successRate":0.9,"occurrences":5}"#,
    );

    run(async move {
        execute_rollback(
            "chain".to_owned(),
            vec!["step_0".into()],
            StepOutputs::default(),
            Rc::new(metadata),
            registry,
            context(),
            5000.0,
            Rc::new(Bus::default()),
        )
        .await
    });

    assert_eq!(*seen.borrow(), [r#"{"p":{}}"#]);
}
