//! `src/learning/chains/composite-tool.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn4_mock;

use std::rc::Rc;

use lrn4_mock::*;
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolExecutionResult};
use sb_contracts::learning::chains::chain_types::ChainMetadataV2;
use sb_js::json::Value;
use sb_learning::learning::chains::CompositeTool;
use sb_learning::learning::chains::tool::AnyChainMetadata;
use sb_verify::agents::autonomy::batch_write_gate::ChainDispatchTool;

const RESILIENCE: &str = r#"{"rollbackEnabled":true,"parallelEnabled":true,
  "maxParallelBranches":4,"compensationTimeoutMs":5000}"#;

/// A V1 chain of `tools`.
fn chain(tools: &[&str], mappings: &str) -> AnyChainMetadata {
    let tools = tools
        .iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(",");
    v1(&format!(
        r#"{{"toolSequence":[{tools}],"parameterMappings":{mappings},"successRate":0.9,"occurrences":5}}"#
    ))
}

fn execute(tool: CompositeTool, given: &'static str) -> ToolExecutionResult {
    run(async move { tool.execute(input(given), context()).await.unwrap() })
}

/// The result of the chain of `metadata` over `registry`, and what it emitted.
fn run_chain(
    metadata: AnyChainMetadata,
    resilience: Option<&str>,
    registry: &Rc<Registry>,
) -> (ToolExecutionResult, Rc<Bus>) {
    let bus: Rc<Bus> = Rc::default();
    let tool = chain_tool("test_chain", metadata, resilience, registry, &bus);
    (execute(tool, "{}"), bus)
}

fn text(result: &ToolExecutionResult) -> String {
    result.content.to_string_lossy()
}

fn is_error(result: &ToolExecutionResult) -> bool {
    result.is_error == Some(true)
}

fn given(registry: &Registry, call: usize, key: &str) -> Option<Value> {
    registry.executed.borrow()[call].1.get(key).cloned()
}

/// Every tool answering "ok" the first time and `fail` the second.
fn failing_second(first: &'static str) -> Registry {
    let calls = std::cell::Cell::new(0);
    Registry::with(move |name, _| {
        if name.starts_with("undo") {
            return ok("undone");
        }
        calls.set(calls.get() + 1);
        if calls.get() == 1 {
            ok(first)
        } else {
            failed("fail")
        }
    })
}

const REVERSIBLE: &str = r#"{"version":2,"toolSequence":["tool_a","tool_b"],"steps":[
  {"stepId":"step_0","toolName":"tool_a","dependsOn":[],"reversible":true,
   "compensatingAction":{"toolName":"undo_a","inputMappings":{}}},
  {"stepId":"step_1","toolName":"tool_b","dependsOn":["step_0"],"reversible":true}],
  "parameterMappings":[],"isFullyReversible":true,"successRate":0.9,"occurrences":5}"#;

fn reversible() -> AnyChainMetadata {
    AnyChainMetadata::V2(Rc::new(v2_metadata(REVERSIBLE)))
}

fn two_steps(second_depends: &[&str]) -> AnyChainMetadata {
    AnyChainMetadata::V2(Rc::new(v2_steps(
        &[
            ("step_0", "tool_a", &[]),
            ("step_1", "tool_b", second_depends),
        ],
        "[]",
    )))
}

fn both_results() -> Rc<Registry> {
    Rc::new(Registry::of([
        ("tool_a", ok(r#"{"result": "a_out"}"#)),
        ("tool_b", ok(r#"{"result": "b_out"}"#)),
    ]))
}

mod composite_tool {
    mod properties {
        use crate::*;

        #[test]
        fn should_implement_itool_interface_with_name_description_inputschema() {
            let registry = Rc::new(Registry::of([("tool_a", ok("ok")), ("tool_b", ok("ok"))]));
            let tool = CompositeTool::new(
                sb_learning::learning::chains::CompositeToolMetadata {
                    name: "my_chain".into(),
                    description: "A test chain".into(),
                    input_schema: input(r#"{"type":"object"}"#),
                    chain_metadata: chain(&["tool_a", "tool_b"], "[]"),
                    resilience_config: None,
                },
                registry,
                Rc::new(Bus::default()),
            );

            assert_eq!(tool.name(), "my_chain");
            assert_eq!(tool.description(), "A test chain");
            assert_eq!(tool.input_schema(), input(r#"{"type":"object"}"#));
        }
    }

    mod execute {
        use crate::*;

        #[test]
        fn should_execute_a_2_step_chain_and_return_combined_output() {
            let registry = Rc::new(Registry::of([
                ("tool_a", ok(r#"{"result": "step1_output"}"#)),
                ("tool_b", ok(r#"{"final": "done"}"#)),
            ]));

            let (result, _) = run_chain(chain(&["tool_a", "tool_b"], "[]"), None, &registry);

            assert!(!is_error(&result));
            assert!(text(&result).contains("tool_a"));
            assert!(text(&result).contains("tool_b"));
        }

        #[test]
        fn should_pass_mapped_output_from_step_1_to_step_2_previousoutput_source() {
            let registry = Rc::new(Registry::of([
                ("tool_a", ok(r#"{"filePath": "/test/file.ts"}"#)),
                ("tool_b", ok(r#"{"written": true}"#)),
            ]));
            let mappings = r#"[{"stepIndex":1,"parameterName":"path","source":"previousOutput","sourceKey":"filePath"}]"#;

            run_chain(chain(&["tool_a", "tool_b"], mappings), None, &registry);

            assert_eq!(registry.names_executed()[1], "tool_b");
            assert_eq!(given(&registry, 1, "path"), Some(s("/test/file.ts")));
        }

        #[test]
        fn should_make_original_user_input_available_to_all_steps_userinput_source() {
            let registry = Rc::new(Registry::of([("tool_a", ok("ok")), ("tool_b", ok("ok"))]));
            let mappings = r#"[
              {"stepIndex":0,"parameterName":"query","source":"userInput","sourceKey":"searchTerm"},
              {"stepIndex":1,"parameterName":"query","source":"userInput","sourceKey":"searchTerm"}]"#;
            let tool = chain_tool(
                "test_chain",
                chain(&["tool_a", "tool_b"], mappings),
                None,
                &registry,
                &Rc::default(),
            );

            execute(tool, r#"{"searchTerm":"hello"}"#);

            assert_eq!(given(&registry, 0, "query"), Some(s("hello")));
            assert_eq!(given(&registry, 1, "query"), Some(s("hello")));
        }

        #[test]
        fn should_handle_constant_parameter_mapping() {
            let registry = Rc::new(Registry::of([("tool_a", ok("ok"))]));
            let mappings = r#"[{"stepIndex":0,"parameterName":"format","source":"constant","defaultValue":"json"}]"#;

            run_chain(chain(&["tool_a", "tool_a"], mappings), None, &registry);

            assert_eq!(given(&registry, 0, "format"), Some(s("json")));
        }

        #[test]
        fn should_return_error_if_a_tool_is_missing_at_execution_time_tool_05() {
            let registry = Rc::new(Registry::with(|_, _| ok("ok")).only(&["tool_a"]));

            let (result, _) = run_chain(chain(&["tool_a", "tool_b"], "[]"), None, &registry);

            assert!(is_error(&result));
            assert!(text(&result).contains("tool_b"));
            assert!(text(&result).to_lowercase().contains("no longer exists"));
        }

        #[test]
        fn should_fail_immediately_if_any_step_fails_and_return_step_info() {
            let registry = Rc::new(failing_second("ok"));
            // The failure text is the tool's own.
            let (result, _) = run_chain(chain(&["tool_a", "tool_b"], "[]"), None, &registry);

            assert!(is_error(&result));
            assert!(text(&result).contains("tool_b"));
            assert_eq!(registry.executed.borrow().len(), 2);
        }

        #[test]
        fn should_emit_chain_executed_event_on_success() {
            let registry = Rc::new(Registry::of([("tool_a", ok("ok")), ("tool_b", ok("ok"))]));

            let (_, bus) = run_chain(chain(&["tool_a", "tool_b"], "[]"), None, &registry);

            let payload = bus.executed();
            assert_eq!(payload.chain_name, "test_chain");
            assert!(payload.success);
            assert_eq!(payload.step_results.len(), 2);
        }

        #[test]
        fn should_emit_chain_executed_event_with_success_false_on_failure() {
            let registry = Rc::new(failing_second("ok"));

            let (_, bus) = run_chain(chain(&["tool_a", "tool_b"], "[]"), None, &registry);

            assert!(!bus.executed().success);
        }
    }

    mod v2_chain_execution {
        use crate::*;

        #[test]
        fn should_execute_v2_chain_with_2_sequential_steps_successfully() {
            let (result, _) = run_chain(two_steps(&["step_0"]), Some(RESILIENCE), &both_results());

            assert!(!is_error(&result));
            assert!(text(&result).contains("tool_a"));
            assert!(text(&result).contains("tool_b"));
        }

        #[test]
        fn should_trigger_rollback_on_failure_when_isfullyreversible_true() {
            let registry = Rc::new(failing_second(r#"{"result": "a_out"}"#));

            let (result, bus) = run_chain(reversible(), Some(RESILIENCE), &registry);

            assert!(is_error(&result));
            assert!(bus.executed().rollback_report.is_some());
        }

        #[test]
        fn should_emit_forwardrecovery_when_isfullyreversible_false() {
            let registry = Rc::new(failing_second(r#"{"result": "a_out"}"#));

            let (result, bus) = run_chain(two_steps(&["step_0"]), Some(RESILIENCE), &registry);

            assert!(is_error(&result));
            let payload = bus.executed();
            assert_eq!(payload.forward_recovery, Some(true));
            assert!(payload.rollback_report.is_none());
        }

        #[test]
        fn should_use_sequential_v1_path_when_chain_has_no_steps_array() {
            let (result, _) = run_chain(chain(&["tool_a", "tool_b"], "[]"), None, &both_results());

            assert!(!is_error(&result));
            assert!(text(&result).contains("tool_a"));
            assert!(text(&result).contains("tool_b"));
        }

        #[test]
        fn should_skip_rollback_when_chain_rollback_enabled_false_even_if_isfullyreversible() {
            let registry = Rc::new(failing_second(r#"{"result": "a_out"}"#));
            let off = r#"{"rollbackEnabled":false,"parallelEnabled":true,"maxParallelBranches":4,
              "compensationTimeoutMs":5000}"#;

            let (result, bus) = run_chain(reversible(), Some(off), &registry);

            assert!(is_error(&result));
            let payload = bus.executed();
            assert_eq!(payload.forward_recovery, Some(true));
            assert!(payload.rollback_report.is_none());
        }

        #[test]
        fn should_run_v2_steps_sequentially_when_chain_parallel_enabled_false() {
            let registry = both_results();
            let off = r#"{"rollbackEnabled":true,"parallelEnabled":false,"maxParallelBranches":4,
              "compensationTimeoutMs":5000}"#;

            let (result, _) = run_chain(two_steps(&[]), Some(off), &registry);

            assert!(!is_error(&result));
            assert!(registry.names_executed().contains(&"tool_a".to_owned()));
            assert!(registry.names_executed().contains(&"tool_b".to_owned()));
        }
    }
}

mod composite_tool_plannedoperations {
    use crate::*;

    fn planned(tool: &CompositeTool, given: &str) -> Vec<(String, String, Vec<String>)> {
        tool.planned_operations(&Value::Object(input(given)))
            .expect("planned")
            .into_iter()
            .map(|op| {
                (
                    op.tool.to_string(),
                    sb_js::json::stringify(&Value::Object(op.input)).unwrap(),
                    op.unresolved.iter().map(ToString::to_string).collect(),
                )
            })
            .collect()
    }

    fn op(tool: &str, known: &str, unresolved: &[&str]) -> (String, String, Vec<String>) {
        (
            tool.to_owned(),
            known.to_owned(),
            unresolved.iter().map(|&u| u.to_owned()).collect(),
        )
    }

    #[test]
    fn plans_each_step_with_the_input_the_run_gives_it_and_names_what_an_earlier_step_supplies() {
        let registry = Rc::new(Registry::of([
            ("file_read", ok(r#"{"path": "B.cs"}"#)),
            ("file_write", ok("written")),
        ]));
        let mappings = r#"[
          {"stepIndex":0,"parameterName":"path","source":"userInput","sourceKey":"target"},
          {"stepIndex":1,"parameterName":"path","source":"previousOutput","sourceKey":"path"},
          {"stepIndex":1,"parameterName":"content","source":"constant","defaultValue":"x"},
          {"stepIndex":1,"parameterName":"mode","source":"userInput","sourceKey":"absent","defaultValue":"w"}]"#;
        let tool = chain_tool(
            "read_then_write",
            chain(&["file_read", "file_write"], mappings),
            None,
            &registry,
            &Rc::default(),
        );

        assert_eq!(
            planned(&tool, r#"{"target":"A.cs"}"#),
            [
                op("file_read", r#"{"path":"A.cs"}"#, &[]),
                op("file_write", r#"{"content":"x","mode":"w"}"#, &["path"]),
            ]
        );

        // The plan's known fields are what the run passes; only `path` was left to the run.
        execute(tool, r#"{"target":"A.cs"}"#);
        let executed = registry.executed.borrow();
        assert_eq!(
            executed[0],
            ("file_read".to_owned(), input(r#"{"path":"A.cs"}"#))
        );
        assert_eq!(
            executed[1],
            (
                "file_write".to_owned(),
                input(r#"{"path":"B.cs","content":"x","mode":"w"}"#)
            )
        );
    }

    #[test]
    fn plans_a_compensation_only_when_a_failure_can_trigger_one_with_all_of_its_input_unresolved() {
        let metadata: ChainMetadataV2 = v2_metadata(
            r#"{"version":2,"toolSequence":["file_write","file_read"],"steps":[
              {"stepId":"step_0","toolName":"file_write","dependsOn":[],"reversible":true,
               "compensatingAction":{"toolName":"file_delete","inputMappings":{"path":"path"}}},
              {"stepId":"step_1","toolName":"file_read","dependsOn":["step_0"],"reversible":true}],
              "parameterMappings":[{"stepIndex":0,"parameterName":"path","source":"userInput","sourceKey":"path"}],
              "isFullyReversible":true,"successRate":0.9,"occurrences":5}"#,
        );
        let metadata = Rc::new(metadata);
        let build = |rollback_enabled: bool| {
            chain_tool(
                "write_then_read",
                AnyChainMetadata::V2(metadata.clone()),
                Some(&format!(
                    r#"{{"rollbackEnabled":{rollback_enabled},"parallelEnabled":false,
                      "maxParallelBranches":4,"compensationTimeoutMs":5000}}"#
                )),
                &Rc::new(Registry::of([])),
                &Rc::default(),
            )
        };

        let mut steps = vec![
            op("file_write", r#"{"path":"A.txt"}"#, &[]),
            op("file_read", "{}", &[]),
        ];
        assert_eq!(planned(&build(false), r#"{"path":"A.txt"}"#), steps);
        steps.push(op("file_delete", "{}", &["path"]));
        assert_eq!(planned(&build(true), r#"{"path":"A.txt"}"#), steps);
    }
}
