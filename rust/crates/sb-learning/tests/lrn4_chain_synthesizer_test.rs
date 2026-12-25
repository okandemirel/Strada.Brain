//! `src/learning/chains/chain-synthesizer.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn4_mock;

use std::rc::Rc;

use lrn4_mock::*;
use sb_contracts::agents::tools::tool_core_interface::IToolBase;
use sb_contracts::core::event_bus::{ChainDetectedEvent, LearningEvent};
use sb_contracts::learning::chains::chain_types::CandidateChain;
use sb_contracts::learning::types::Instinct;
use sb_js::json::Value;
use sb_learning::learning::chains::{ChainSynthesizer, CompositeTool};

#[derive(Clone)]
struct Synthesis {
    storage: Rc<Storage>,
    registry: Rc<Registry>,
    bus: Rc<Bus>,
    provider: Rc<Provider>,
    tools: Vec<CompositeTool>,
}

impl Synthesis {
    fn created(&self) -> Instinct {
        self.storage.created.borrow()[0].clone()
    }

    fn action(&self) -> Value {
        parse(&self.created().action.to_string_lossy())
    }

    fn step(&self, at: usize, key: &str) -> Option<Value> {
        self.action().get("steps")?.as_array()?[at]
            .get(key)
            .cloned()
    }

    fn asked(&self) -> usize {
        self.provider.asked.borrow().len()
    }

    fn prompt(&self) -> String {
        self.provider.asked.borrow()[0].to_string_lossy()
    }
}

struct Setup {
    registry: Registry,
    replies: Vec<String>,
    /// How many tool chains are active already.
    active: usize,
    budget: f64,
    provider: bool,
}

/// A registry that has `tools`.
fn having(tools: &[&str]) -> Registry {
    Registry::with(|_, _| ok("ok")).only(tools)
}

fn setup(registry: Registry, replies: &[String]) -> Setup {
    Setup {
        registry,
        replies: replies.to_vec(),
        active: 0,
        budget: 5.0,
        provider: true,
    }
}

impl Setup {
    fn synthesize(self, candidates: Vec<CandidateChain>) -> Synthesis {
        run(async move {
            let storage: Rc<Storage> = Rc::default();
            *storage.instincts.borrow_mut() = (0..self.active)
                .map(|i| instinct(&format!("instinct_{i}"), "held", "active", 0.5, "{}"))
                .collect();
            let registry = Rc::new(self.registry);
            let bus: Rc<Bus> = Rc::default();
            let replies: Vec<&str> = self.replies.iter().map(String::as_str).collect();
            let provider = Rc::new(Provider::new(&replies));
            let budget = self.budget;
            let synthesizer = ChainSynthesizer::new(
                storage.clone(),
                registry.clone(),
                bus.clone(),
                config(|c| c.llm_budget_per_cycle = budget),
            );
            if self.provider {
                synthesizer.set_provider(provider.clone());
            }
            let tools = synthesizer.synthesize(candidates).await.unwrap();
            Synthesis {
                storage,
                registry,
                bus,
                provider,
                tools,
            }
        })
    }
}

fn candidate(tools: &[&str], occurrences: f64, success_count: f64) -> CandidateChain {
    CandidateChain {
        tool_names: tools.iter().map(|&t| t.to_owned()).collect(),
        occurrences,
        success_count,
        sample_steps: Vec::new(),
        key: tools.join(","),
    }
}

fn often(tools: &[&str], occurrences: f64) -> CandidateChain {
    candidate(tools, occurrences, occurrences)
}

fn ab() -> Vec<CandidateChain> {
    vec![often(&["tool_a", "tool_b"], 5.0)]
}

fn reply(name: &str, description: &str) -> String {
    format!(
        r#"{{"name":"{name}","description":"{description}","parameterMappings":[],"inputSchema":{{"type":"object"}}}}"#
    )
}

fn reply_v2(name: &str, description: &str, steps: &str, reversible: bool) -> String {
    format!(
        r#"{{"name":"{name}","description":"{description}","parameterMappings":[],"inputSchema":{{"type":"object"}},"steps":{steps},"isFullyReversible":{reversible}}}"#
    )
}

/// `tool_a` then `tool_b`, each with what `first` and `second` add to the step.
fn a_then_b(first: &str, second: &str) -> String {
    format!(
        r#"[{{"stepId":"step_0","toolName":"tool_a","dependsOn":[]{first}}},
        {{"stepId":"step_1","toolName":"tool_b","dependsOn":["step_0"]{second}}}]"#
    )
}

const REVERSIBLE: &str = r#","reversible":true"#;
const IRREVERSIBLE: &str = r#","reversible":false"#;

/// Both tools, flagged `(dangerous, readOnly)`.
fn flagged(a: (bool, bool), b: (bool, bool)) -> Registry {
    having(&["tool_a", "tool_b"])
        .flags("tool_a", a.0, false, a.1)
        .flags("tool_b", b.0, false, b.1)
}

fn read_only() -> Registry {
    flagged((false, true), (false, true))
}

fn plain() -> Registry {
    flagged((false, false), (false, false))
}

fn four() -> Registry {
    having(&["a", "b", "c", "d"])
}

fn names(tools: &[CompositeTool]) -> Vec<String> {
    tools.iter().map(IToolBase::name).collect()
}

fn strings(value: Option<Value>) -> Vec<String> {
    lrn4_mock::convert::strings(&value.unwrap())
        .iter()
        .map(ToString::to_string)
        .collect()
}

mod chainsynthesizer {
    mod synthesize {
        use crate::*;

        fn simple() -> Synthesis {
            setup(
                having(&["tool_a", "tool_b"]),
                &[reply("test_chain", "Test chain description")],
            )
            .synthesize(vec![candidate(&["tool_a", "tool_b"], 5.0, 4.0)])
        }

        #[test]
        fn should_create_instinct_register_tool_and_emit_event_for_successful_synthesis() {
            let done = setup(
                having(&["tool_a", "tool_b"]),
                &[reply("read_then_write", "Reads a file then writes it")],
            )
            .synthesize(ab());

            assert_eq!(names(&done.tools), ["read_then_write"]);
            assert_eq!(done.storage.created.borrow().len(), 1);
            assert_eq!(done.created().r#type.as_str(), "tool_chain");
            assert_eq!(done.registry.registered.borrow().len(), 1);
            let events = done.bus.events.borrow();
            let payload: &ChainDetectedEvent = events
                .iter()
                .find_map(|e| match e {
                    LearningEvent::ChainDetected(e) => Some(e),
                    _ => None,
                })
                .unwrap();
            assert_eq!(payload.chain_name, "read_then_write");
            assert_eq!(payload.tool_sequence, ["tool_a", "tool_b"]);
        }

        #[test]
        fn should_respect_llm_budget_cap_3_candidates_budget_2_only_2_processed() {
            let done = Setup {
                budget: 2.0,
                ..setup(
                    four(),
                    &[
                        reply("chain_one", "First chain description"),
                        reply("chain_two", "Second chain description"),
                        reply("chain_three", "Third chain description"),
                    ],
                )
            }
            .synthesize(vec![
                often(&["a", "b"], 5.0),
                often(&["b", "c"], 4.0),
                often(&["c", "d"], 3.0),
            ]);

            assert_eq!(done.tools.len(), 2);
            assert_eq!(done.asked(), 2);
        }

        #[test]
        fn should_respect_maxactive_cap_and_prevent_over_registration() {
            let done = Setup {
                active: 9,
                ..setup(
                    four(),
                    &[
                        reply("chain_one", "First chain description"),
                        reply("chain_two", "Second chain description"),
                    ],
                )
            }
            .synthesize(vec![often(&["a", "b"], 5.0), often(&["c", "d"], 4.0)]);

            assert_eq!(done.tools.len(), 1);
        }

        #[test]
        fn should_skip_candidate_if_any_tool_in_sequence_is_missing() {
            let done =
                setup(having(&["tool_a"]), &[reply("chain_one", "Test chain")]).synthesize(ab());

            assert!(done.tools.is_empty());
            assert_eq!(done.asked(), 0);
        }

        #[test]
        fn should_skip_candidate_on_llm_parse_failure_and_continue_to_others() {
            let done = setup(
                four(),
                &[
                    "this is not valid json at all!!!".to_owned(),
                    reply("valid_chain", "A valid chain description"),
                ],
            )
            .synthesize(vec![often(&["a", "b"], 5.0), often(&["c", "d"], 4.0)]);

            assert_eq!(names(&done.tools), ["valid_chain"]);
        }

        #[test]
        fn should_create_instinct_with_correct_type_and_action_json() {
            let done = simple();

            let created = done.created();
            assert_eq!(created.r#type.as_str(), "tool_chain");
            assert_eq!(created.name, sb_js::JsString::from("test_chain"));
            assert_eq!(
                created.trigger_pattern,
                sb_js::JsString::from("tool_a,tool_b")
            );
            let action = done.action();
            assert_eq!(
                strings(action.get("toolSequence").cloned()),
                ["tool_a", "tool_b"]
            );
            assert_eq!(action.get("successRate"), Some(&0.8.into()));
            assert_eq!(action.get("occurrences"), Some(&5.0.into()));
        }

        #[test]
        fn should_cap_initial_confidence_at_max_initial_0_5() {
            let done = setup(
                having(&["tool_a", "tool_b"]),
                &[reply("test_chain", "Test chain description")],
            )
            .synthesize(vec![often(&["tool_a", "tool_b"], 10.0)]);

            assert!(done.created().confidence <= 0.5);
        }

        #[test]
        fn should_return_empty_array_if_no_provider_is_set() {
            let done = Setup {
                provider: false,
                ..setup(having(&["tool_a", "tool_b"]), &[String::new()])
            }
            .synthesize(ab());

            assert!(done.tools.is_empty());
        }
    }

    mod v2_synthesis {
        use crate::*;

        fn v2(registry: Registry, name: &str, steps: &str, reversible: bool) -> Synthesis {
            setup(
                registry,
                &[reply_v2(name, "A chain of two steps", steps, reversible)],
            )
            .synthesize(ab())
        }

        fn reversible_pair(name: &str) -> Synthesis {
            v2(read_only(), name, &a_then_b(REVERSIBLE, REVERSIBLE), true)
        }

        fn assert_v2(done: &Synthesis) {
            assert_eq!(done.action().get("version"), Some(&2.0.into()));
            assert_eq!(
                done.action()
                    .get("steps")
                    .and_then(|s| s.as_array())
                    .map(<[_]>::len),
                Some(2)
            );
            assert_eq!(done.step(0, "stepId"), Some(s("step_0")));
        }

        #[test]
        fn v2_synthesis_creates_instinct_with_version_2_metadata() {
            let done = reversible_pair("read_then_write");

            assert_eq!(done.tools.len(), 1);
            assert_v2(&done);
        }

        #[test]
        fn compensation_referencing_non_existent_tool_is_stripped_chain_registered_without_rollback()
         {
            let compensated = r#","reversible":true,"compensatingAction":{"toolName":"undo_tool","inputMappings":{"key":"step_0.output"}}"#;
            let done = v2(
                plain(),
                "chain_with_bad_comp",
                &a_then_b(compensated, REVERSIBLE),
                true,
            );

            assert_eq!(done.tools.len(), 1);
            assert_eq!(done.step(0, "compensatingAction"), None);
            assert_eq!(done.step(0, "reversible"), Some(false.into()));
            assert_eq!(done.action().get("isFullyReversible"), Some(&false.into()));
        }

        #[test]
        fn readonly_tool_forced_reversible_regardless_of_llm_classification() {
            let done = v2(
                flagged((false, true), (false, false)),
                "read_chain",
                &a_then_b(IRREVERSIBLE, REVERSIBLE),
                false,
            );

            assert_eq!(done.step(0, "reversible"), Some(true.into()));
        }

        #[test]
        fn dangerous_tool_with_no_compensation_forced_irreversible() {
            let done = v2(
                flagged((true, false), (false, false)),
                "dangerous_chain",
                &a_then_b(REVERSIBLE, REVERSIBLE),
                true,
            );

            assert_eq!(done.step(0, "reversible"), Some(false.into()));
            assert_eq!(done.action().get("isFullyReversible"), Some(&false.into()));
        }

        #[test]
        fn rollback_capable_appended_to_description_for_fully_reversible_chains() {
            let done = reversible_pair("reversible_chain");

            assert_eq!(done.tools.len(), 1);
            assert!(done.tools[0].description().contains("[rollback-capable]"));
        }

        #[test]
        fn cyclic_dag_from_llm_falls_back_to_sequential() {
            let cyclic = r#"[{"stepId":"step_0","toolName":"tool_a","dependsOn":["step_1"],"reversible":true},
                {"stepId":"step_1","toolName":"tool_b","dependsOn":["step_0"],"reversible":true}]"#;
            let done = v2(plain(), "cyclic_chain", cyclic, true);

            assert_eq!(done.tools.len(), 1);
            assert!(strings(done.step(0, "dependsOn")).is_empty());
            assert_eq!(strings(done.step(1, "dependsOn")), ["step_0"]);
        }

        fn v1(name: &str) -> Synthesis {
            setup(
                having(&["tool_a", "tool_b"]),
                &[reply(name, "A V1 chain description")],
            )
            .synthesize(ab())
        }

        #[test]
        fn v1_llm_output_still_works_backward_compat() {
            let done = v1("v1_chain");

            assert_eq!(names(&done.tools), ["v1_chain"]);
            assert_eq!(done.action().get("version"), None);
            assert_eq!(
                strings(done.action().get("toolSequence").cloned()),
                ["tool_a", "tool_b"]
            );
        }

        #[test]
        fn v2_synthesis_passes_full_v2_metadata_to_compositetool_not_v1_compat() {
            let done = reversible_pair("v2_wiring_chain");

            assert_eq!(done.tools.len(), 1);
            assert_v2(&done);
            assert_eq!(done.action().get("isFullyReversible"), Some(&true.into()));
        }

        #[test]
        fn v1_synthesis_passes_v1_metadata_to_compositetool_no_version_field() {
            let done = v1("v1_compat_chain");

            assert_eq!(done.tools.len(), 1);
            let action = done.action();
            assert_eq!(action.get("version"), None);
            assert_eq!(action.get("steps"), None);
            assert_eq!(
                strings(action.get("toolSequence").cloned()),
                ["tool_a", "tool_b"]
            );
            assert!(action.get("parameterMappings").is_some());
        }

        #[test]
        fn tool_names_are_sanitized_in_llm_prompt_prompt_injection_prevention() {
            let injection = "\"; DROP TABLE";
            let script = "<script>alert</script>";
            let steps = format!(
                r#"[{{"stepId":"step_0","toolName":{},"dependsOn":[],"reversible":false}},
                {{"stepId":"step_1","toolName":"{script}","dependsOn":["step_0"],"reversible":false}}]"#,
                sb_js::json::stringify(&s(injection)).unwrap()
            );
            let registry = having(&[injection, script])
                .flags(injection, false, false, false)
                .flags(script, false, false, false);
            let done = setup(
                registry,
                &[reply_v2(
                    "sanitized_chain",
                    "Chain with sanitized tool names",
                    &steps,
                    false,
                )],
            )
            .synthesize(vec![often(&[injection, script], 5.0)]);

            let prompt = done.prompt();
            assert!(!prompt.contains("\"; DROP TABLE"));
            assert!(!prompt.contains("<script>"));
            assert!(prompt.contains("___DROP_TABLE"));
            assert!(prompt.contains("_script_alert__script_"));
        }

        #[test]
        fn llm_prompt_includes_tool_registry_context_for_compensation() {
            let done = v2(
                flagged((true, false), (false, true)),
                "prompt_test_chain",
                &a_then_b(IRREVERSIBLE, REVERSIBLE),
                false,
            );

            let prompt = done.prompt();
            assert!(prompt.contains("tool_a"));
            assert!(prompt.contains("dangerous"));
            assert!(prompt.contains("readOnly"));
        }
    }
}

mod a_chain_runs_only_the_tools_it_was_detected_from_lrn_8 {
    use crate::*;

    fn synthesize_with(steps: &str) -> Synthesis {
        let registry = having(&["tool_a", "tool_b", "shell_exec", "file_delete"])
            .flags("tool_a", false, false, true)
            .flags("tool_b", false, false, true)
            .flags("shell_exec", true, true, false)
            .flags("file_delete", true, true, false);
        setup(
            registry,
            &[reply_v2(
                "read_then_check",
                "Reads a file then checks it",
                steps,
                false,
            )],
        )
        .synthesize(ab())
    }

    fn assert_rejected(done: &Synthesis) {
        assert!(done.tools.is_empty());
        assert!(done.registry.registered.borrow().is_empty());
        assert!(done.storage.created.borrow().is_empty());
    }

    #[test]
    fn rejects_steps_that_name_a_tool_outside_the_detected_sequence() {
        assert_rejected(&synthesize_with(
            r#"[{"stepId":"step_0","toolName":"tool_a","dependsOn":[]},
            {"stepId":"step_1","toolName":"shell_exec","dependsOn":["step_0"]}]"#,
        ));
    }

    #[test]
    fn rejects_an_extra_step() {
        assert_rejected(&synthesize_with(
            r#"[{"stepId":"step_0","toolName":"tool_a","dependsOn":[]},
            {"stepId":"step_1","toolName":"tool_b","dependsOn":["step_0"]},
            {"stepId":"step_2","toolName":"file_delete","dependsOn":["step_1"]}]"#,
        ));
    }

    #[test]
    fn rejects_an_empty_step_list() {
        assert_rejected(&synthesize_with("[]"));
    }

    #[test]
    fn computes_the_composite_s_safety_metadata_over_its_compensating_tools_too() {
        let compensated = r#","reversible":true,"compensatingAction":{"toolName":"file_delete","inputMappings":{"path":"step_0.path"}}"#;

        let done = synthesize_with(&a_then_b(compensated, ""));

        assert_eq!(done.tools.len(), 1);
        let (_, metadata) = done.registry.registered.borrow()[0].clone();
        assert!(metadata.dangerous);
        assert!(metadata.requires_confirmation);
    }
}
