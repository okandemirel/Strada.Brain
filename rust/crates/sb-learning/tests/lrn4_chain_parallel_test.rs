//! `src/learning/chains/chain-parallel.test.ts`. The time is virtual, so the elapsed times are
//! exact where the original allows for a slow machine.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn4_mock;

use std::cell::RefCell;
use std::rc::Rc;

use lrn4_mock::*;
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolExecutionResult};
use sb_contracts::learning::chains::chain_types::ChainMetadataV2;
use sb_learning::learning::chains::tool::AnyChainMetadata;

const RESILIENCE: &str = r#"{"rollbackEnabled":true,"parallelEnabled":true,
  "maxParallelBranches":4,"compensationTimeoutMs":5000}"#;

/// Runs the chain of `metadata` and returns its result and how long it took.
fn execute(
    metadata: ChainMetadataV2,
    resilience: &'static str,
    registry: Rc<Registry>,
    bus: Rc<Bus>,
) -> (ToolExecutionResult, f64) {
    run(async move {
        let metadata = AnyChainMetadata::V2(Rc::new(metadata));
        let tool = chain_tool("chain", metadata, Some(resilience), &registry, &bus);
        let started = sb_rt::date_now();
        let result = tool.execute(input("{}"), context()).await.unwrap();
        (result, sb_rt::date_now() - started)
    })
}

const THREE: &[(&str, &str, &[&str])] = &[
    ("s0", "tool_a", &[]),
    ("s1", "tool_b", &[]),
    ("s2", "tool_c", &[]),
];

const DIAMOND: &[(&str, &str, &[&str])] = &[
    ("A", "tool_a", &[]),
    ("B", "tool_b", &["A"]),
    ("C", "tool_c", &["A"]),
    ("D", "tool_d", &["B", "C"]),
];

fn succeeded(result: &ToolExecutionResult) -> bool {
    result.is_error != Some(true)
}

mod composite_tool_parallel_execution {
    use crate::*;

    #[test]
    fn should_execute_3_independent_parallel_steps_faster_than_sequential_sum() {
        let registry = Registry::of([
            ("tool_a", after(50.0, ok(r#"{"out": "a"}"#))),
            ("tool_b", after(50.0, ok(r#"{"out": "b"}"#))),
            ("tool_c", after(50.0, ok(r#"{"out": "c"}"#))),
        ]);

        let (result, elapsed) = execute(
            v2_steps(THREE, "[]"),
            RESILIENCE,
            Rc::new(registry),
            Rc::default(),
        );

        assert!(succeeded(&result));
        assert!(elapsed < 130.0, "{elapsed}");
    }

    #[test]
    fn should_execute_diamond_dag_a_b_c_d_with_b_and_c_in_parallel() {
        let registry = Rc::new(Registry::with(|name, _| {
            ok(&format!(r#"{{"result": "{name}_out"}}"#))
        }));

        let (result, _) = execute(
            v2_steps(DIAMOND, "[]"),
            RESILIENCE,
            registry.clone(),
            Rc::default(),
        );

        assert!(succeeded(&result));
        let order = registry.names_executed();
        assert_eq!(order.first().unwrap(), "tool_a");
        assert_eq!(order.last().unwrap(), "tool_d");
        let at = |name: &str| order.iter().position(|n| n == name).unwrap();
        assert!(at("tool_b") < at("tool_d"));
        assert!(at("tool_c") < at("tool_d"));
    }

    #[test]
    fn should_cancel_sibling_steps_via_abortcontroller_on_failure() {
        let registry = Registry::of([
            ("tool_b", failed("fail")),
            ("tool_c", after(100.0, ok(r#"{"out": "c"}"#))),
        ]);
        let bus: Rc<Bus> = Rc::default();

        let (result, _) = execute(
            v2_steps(&[("B", "tool_b", &[]), ("C", "tool_c", &[])], "[]"),
            RESILIENCE,
            Rc::new(registry),
            bus.clone(),
        );

        assert_eq!(result.is_error, Some(true));
        assert!(!bus.executed().cancelled_steps.unwrap().is_empty());
    }

    #[test]
    fn should_merge_parallel_outputs_and_make_them_available_to_downstream_step() {
        let registry = Rc::new(Registry::with(|name, _| {
            ok(match name {
                "tool_a" => r#"{"initData": "hello"}"#,
                "tool_b" => r#"{"bResult": "fromB"}"#,
                "tool_c" => r#"{"cResult": "fromC"}"#,
                _ => r#"{"final": "done"}"#,
            })
        }));
        let mappings = r#"[
          {"stepIndex":3,"parameterName":"bData","source":"previousOutput","sourceKey":"B.bResult"},
          {"stepIndex":3,"parameterName":"cData","source":"previousOutput","sourceKey":"C.cResult"}]"#;

        let (result, _) = execute(
            v2_steps(DIAMOND, mappings),
            RESILIENCE,
            registry.clone(),
            Rc::default(),
        );

        assert!(succeeded(&result));
        let executed = registry.executed.borrow();
        let (_, given) = executed.iter().find(|(n, _)| n == "tool_d").unwrap();
        assert_eq!(given.get("bData"), Some(&s("fromB")));
        assert_eq!(given.get("cData"), Some(&s("fromC")));
    }

    #[test]
    fn should_force_serial_execution_when_chain_max_parallel_branches_1() {
        let started: Rc<RefCell<Vec<(String, f64)>>> = Rc::default();
        let seen = started.clone();
        let registry = Registry::with(move |name, _| {
            seen.borrow_mut().push((name.to_owned(), sb_rt::date_now()));
            after(30.0, ok(&format!(r#"{{"result": "{name}_out"}}"#)))
        });

        let (result, _) = execute(
            v2_steps(&[("s0", "tool_a", &[]), ("s1", "tool_b", &[])], "[]"),
            r#"{"rollbackEnabled":true,"parallelEnabled":true,"maxParallelBranches":1,
              "compensationTimeoutMs":5000}"#,
            Rc::new(registry),
            Rc::default(),
        );

        assert!(succeeded(&result));
        let started = started.borrow();
        assert_eq!(started.len(), 2);
        assert!(started[1].1 >= started[0].1 + 30.0);
    }

    #[test]
    fn should_include_parallelbranches_count_and_cancelledsteps_in_chain_executed_event() {
        let registry = Registry::of([
            ("tool_a", ok(r#"{"out": "a"}"#)),
            ("tool_b", ok(r#"{"out": "b"}"#)),
            ("tool_c", ok(r#"{"out": "c"}"#)),
        ]);
        let bus: Rc<Bus> = Rc::default();

        let (result, _) = execute(
            v2_steps(THREE, "[]"),
            RESILIENCE,
            Rc::new(registry),
            bus.clone(),
        );

        assert!(succeeded(&result));
        let payload = bus.executed();
        assert_eq!(payload.parallel_branches, Some(3.0));
        assert!(payload.success);
    }
}
