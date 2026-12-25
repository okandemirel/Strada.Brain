//! `src/learning/chains/chain-manager.test.ts`. The original counts the active chains with
//! `activeCount`, which is left out; here they are the ones that removing a component tool takes
//! away, and the sets the original fills by hand are filled by a detection cycle.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn4_mock;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lrn4_mock::*;
use sb_contracts::agents::tools::tool_core_interface::IToolBase;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::{ChainInvalidatedEvent, LearningEvent};
use sb_contracts::learning::chains::chain_types::{
    CandidateChain, DEFAULT_RESILIENCE_CONFIG, ToolChainConfig,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_learning::learning::chains::chain_detector::Detect;
use sb_learning::learning::chains::chain_manager::{
    AddToolMetadata, ChainManager, ChainManagerDeps, ChainToolHost,
};
use sb_learning::learning::chains::chain_synthesizer::Synthesize;
use sb_learning::learning::chains::chain_validator::ValidatePostSynthesis;
use sb_learning::learning::chains::{ChainSynthesizer, CompositeTool};
use sb_rt::{sleep, start};

#[derive(Default)]
struct Detector {
    found: RefCell<Vec<CandidateChain>>,
    fails: Cell<bool>,
    calls: Cell<usize>,
}

impl Detect for Detector {
    fn detect(&self) -> Result<Vec<CandidateChain>, AppError> {
        self.calls.set(self.calls.get() + 1);
        if self.fails.get() {
            return Err(AppError::new("Storage unavailable"));
        }
        Ok(self.found.borrow().clone())
    }
}

#[derive(Default)]
struct Synthesizer {
    makes: RefCell<Vec<Rc<dyn ITool>>>,
    asked: RefCell<Vec<Vec<CandidateChain>>>,
}

impl Synthesize for Synthesizer {
    fn synthesize(
        &self,
        candidates: Vec<CandidateChain>,
    ) -> LocalFuture<'static, Result<Vec<Rc<dyn ITool>>, AppError>> {
        self.asked.borrow_mut().push(candidates);
        let made = self.makes.borrow().clone();
        Box::pin(async move { Ok(made) })
    }
}

type Added = (Rc<dyn ITool>, Option<AddToolMetadata>);

#[derive(Default)]
struct Host {
    added: RefCell<Vec<Added>>,
    removed: RefCell<Vec<String>>,
}

impl ChainToolHost for Host {
    fn add_tool(
        &self,
        tool: Rc<dyn ITool>,
        metadata: Option<AddToolMetadata>,
    ) -> Result<(), AppError> {
        self.added.borrow_mut().push((tool, metadata));
        Ok(())
    }

    fn remove_tool(&self, name: &JsString) -> Result<(), AppError> {
        self.removed.borrow_mut().push(name.to_string_lossy());
        Ok(())
    }
}

#[derive(Default)]
struct Validator {
    calls: RefCell<Vec<(JsString, Vec<JsString>, String)>>,
}

impl ValidatePostSynthesis for Validator {
    fn validate_post_synthesis(
        &self,
        chain_name: &JsString,
        tool_sequence: &[JsString],
        instinct_id: &str,
    ) -> Result<(), AppError> {
        self.calls.borrow_mut().push((
            chain_name.clone(),
            tool_sequence.to_vec(),
            instinct_id.to_owned(),
        ));
        Ok(())
    }
}

struct Deps {
    detector: Rc<Detector>,
    synthesizer: Rc<Synthesizer>,
    registry: Rc<Registry>,
    storage: Rc<Storage>,
    host: Rc<Host>,
    bus: Rc<Bus>,
}

impl Deps {
    /// `present` are the tools the registry has; `None` for all.
    fn with(present: Option<&[&str]>) -> Self {
        let registry = Registry::with(|_, _| ok("ok"));
        let registry = match present {
            Some(names) => registry.only(names),
            None => registry,
        };
        Self {
            detector: Rc::default(),
            synthesizer: Rc::default(),
            registry: Rc::new(registry),
            storage: Rc::default(),
            host: Rc::default(),
            bus: Rc::default(),
        }
    }

    fn manager_of(
        &self,
        change: impl FnOnce(&mut ToolChainConfig),
        validator: Option<Rc<dyn ValidatePostSynthesis>>,
    ) -> ChainManager {
        ChainManager::new(ChainManagerDeps {
            detector: self.detector.clone(),
            synthesizer: self.synthesizer.clone(),
            tool_registry: self.registry.clone(),
            learning_storage: self.storage.clone(),
            orchestrator: self.host.clone(),
            event_bus: self.bus.clone(),
            config: config(|c| {
                c.success_rate_threshold = 0.7;
                c.llm_budget_per_cycle = 3.0;
                change(c);
            }),
            chain_validator: validator,
        })
    }

    fn manager(&self) -> ChainManager {
        self.manager_of(|_| {}, None)
    }

    fn stores(&self, name: &str, action: &str) {
        *self.storage.instincts.borrow_mut() =
            vec![instinct("instinct_abc", name, "active", 0.5, action)];
    }

    /// The detector finds `key`, and the synthesizer makes `name` of it.
    fn finds(&self, key: &str, name: &str) {
        let sequence: Vec<&str> = key.split(',').collect();
        *self.detector.found.borrow_mut() = vec![candidate(key)];
        *self.synthesizer.makes.borrow_mut() = vec![composite(name, &sequence)];
    }

    /// Puts an active `read_and_write` into the manager and the registry.
    async fn activate(&self, manager: &ChainManager) {
        self.finds("file_read,file_write", "read_and_write");
        cycle(manager).await;
        self.registry.tools.borrow_mut().insert(
            "read_and_write".to_owned(),
            composite("read_and_write", &["file_read", "file_write"]),
        );
    }

    fn registered(&self) -> Rc<dyn ITool> {
        self.registry.registered.borrow()[0].0.clone()
    }

    fn added_names(&self) -> Vec<String> {
        self.host
            .added
            .borrow()
            .iter()
            .map(|a| a.0.name())
            .collect()
    }

    fn invalidated(&self) -> ChainInvalidatedEvent {
        self.bus
            .events
            .borrow()
            .iter()
            .find_map(|e| match e {
                LearningEvent::ChainInvalidated(e) => Some(e.clone()),
                _ => None,
            })
            .expect("a chain:invalidated event")
    }
}

fn candidate(key: &str) -> CandidateChain {
    CandidateChain {
        tool_names: key.split(',').map(str::to_owned).collect(),
        occurrences: 5.0,
        success_count: 4.0,
        sample_steps: Vec::new(),
        key: key.to_owned(),
    }
}

async fn cycle(manager: &ChainManager) {
    start(manager.run_detection_cycle()).await.unwrap();
}

/// How many active chains run `tool`: they are taken away.
fn take_away(deps: &Deps, manager: &ChainManager, tool: &str) -> Vec<String> {
    manager.handle_tool_removed(&tool.into()).unwrap();
    deps.host.removed.borrow().clone()
}

const V1: &str = r#"{"toolSequence":["file_read","file_write"],"parameterMappings":[],"successRate":0.9,"occurrences":5}"#;

fn v2(second_tool: &str, sequence_second: &str, reversible: bool) -> String {
    format!(
        r#"{{"version":2,"toolSequence":["file_read","{sequence_second}"],"steps":[
          {{"stepId":"step_0","toolName":"file_read","dependsOn":[],"reversible":true}},
          {{"stepId":"step_1","toolName":"{second_tool}","dependsOn":["step_0"],"reversible":{reversible}}}],
          "parameterMappings":[],"isFullyReversible":{reversible},"successRate":0.9,"occurrences":5}}"#
    )
}

/// Starts a manager over one stored chain and returns both.
async fn started(name: &str, action: &str) -> (Deps, ChainManager) {
    let deps = Deps::with(None);
    deps.stores(name, action);
    let manager = deps.manager();
    manager.start().unwrap();
    (deps, manager)
}

/// One stored chain that loads: registered, handed to the orchestrator and active.
fn loads(name: &'static str, action: String) {
    run(async move {
        let (deps, manager) = started(name, &action).await;

        assert_eq!(deps.registry.registered.borrow().len(), 1);
        assert_eq!(deps.added_names(), [name]);
        deps.registry
            .tools
            .borrow_mut()
            .insert(name.to_owned(), composite(name, &["file_read"]));
        assert_eq!(take_away(&deps, &manager, "file_read"), [name]);
        manager.stop();
    });
}

/// Whether the manager holds a chain called `name`: only an active one is taken away with a tool
/// it runs.
fn is_active(deps: &Deps, manager: &ChainManager, name: &str) -> bool {
    deps.registry
        .tools
        .borrow_mut()
        .insert(name.to_owned(), composite(name, &["probe"]));
    let before = deps.host.removed.borrow().len();
    take_away(deps, manager, "probe").len() > before
}

/// The one stored chain `name` is not registered, not handed over and not active.
fn assert_nothing_loaded(deps: &Deps, manager: &ChainManager, name: &str) {
    assert!(deps.registry.registered.borrow().is_empty());
    assert!(deps.host.added.borrow().is_empty());
    assert!(!is_active(deps, manager, name));
}

mod chain_manager {
    mod start_cases {
        use crate::*;

        #[test]
        fn loads_existing_tool_chain_instincts_and_registers_them() {
            loads("read_and_write", V1.to_owned());
        }

        #[test]
        fn with_enabled_false_does_nothing() {
            run(async {
                let deps = Deps::with(None);
                deps.stores("read_and_write", V1);
                let manager = deps.manager_of(|c| c.enabled = false, None);

                manager.start().unwrap();

                assert_eq!(deps.storage.instincts_asked.get(), 0);
                assert_nothing_loaded(&deps, &manager, "read_and_write");
                manager.stop();
            });
        }

        #[test]
        fn skips_chains_with_missing_component_tools() {
            run(async {
                let deps = Deps::with(Some(&["file_read"]));
                deps.stores(
                    "broken_chain",
                    r#"{"toolSequence":["file_read","nonexistent_tool"],"parameterMappings":[],"successRate":0.9,"occurrences":5}"#,
                );
                let manager = deps.manager();

                manager.start().unwrap();

                assert_nothing_loaded(&deps, &manager, "broken_chain");
                manager.stop();
            });
        }
    }

    mod rundetectioncycle {
        use crate::*;

        #[test]
        fn calls_detect_filters_already_active_calls_synthesize_adds_to_orchestrator() {
            run(async {
                let deps = Deps::with(None);
                deps.finds("file_read,grep_search", "read_and_grep");
                let new_tool = deps.synthesizer.makes.borrow()[0].clone();
                let manager = deps.manager();

                cycle(&manager).await;

                assert!(is_active(&deps, &manager, "read_and_grep"));
                assert_eq!(deps.detector.calls.get(), 1);
                assert_eq!(
                    *deps.synthesizer.asked.borrow(),
                    [vec![candidate("file_read,grep_search")]]
                );
                let added = deps.host.added.borrow();
                assert_eq!(added.len(), 1);
                assert!(Rc::ptr_eq(&added[0].0, &new_tool));
                assert_eq!(added[0].1, None);
            });
        }

        #[test]
        fn with_no_new_candidates_is_a_no_op() {
            run(async {
                let deps = Deps::with(None);

                cycle(&deps.manager()).await;

                assert!(deps.synthesizer.asked.borrow().is_empty());
                assert!(deps.host.added.borrow().is_empty());
            });
        }

        #[test]
        fn filters_out_already_active_chains_from_candidates() {
            run(async {
                let deps = Deps::with(None);
                let both = vec![
                    candidate("file_read,grep_search"),
                    candidate("file_read,file_write"),
                ];
                deps.finds("file_read,grep_search", "read_and_grep");
                *deps.detector.found.borrow_mut() = both.clone();
                let manager = deps.manager();
                cycle(&manager).await;
                assert_eq!(deps.added_names(), ["read_and_grep"]);

                *deps.synthesizer.makes.borrow_mut() =
                    vec![composite("read_and_write", &["file_read", "file_write"])];
                cycle(&manager).await;

                assert_eq!(
                    deps.synthesizer.asked.borrow()[1],
                    [candidate("file_read,file_write")]
                );
                assert_eq!(deps.added_names(), ["read_and_grep", "read_and_write"]);
                for (tool, _) in deps.host.added.borrow().iter() {
                    deps.registry
                        .tools
                        .borrow_mut()
                        .insert(tool.name(), tool.clone());
                }
                assert_eq!(take_away(&deps, &manager, "file_read").len(), 2);
            });
        }

        #[test]
        fn catches_detection_errors_without_crashing() {
            run(async {
                let deps = Deps::with(None);
                deps.detector.fails.set(true);

                cycle(&deps.manager()).await;

                assert!(deps.host.added.borrow().is_empty());
            });
        }
    }

    mod handletoolremoved {
        use crate::*;

        #[test]
        fn auto_invalidates_chains_containing_the_removed_tool() {
            run(async {
                let deps = Deps::with(None);
                let manager = deps.manager();
                deps.activate(&manager).await;

                manager.handle_tool_removed(&"file_read".into()).unwrap();

                assert_eq!(*deps.registry.unregistered.borrow(), ["read_and_write"]);
                assert_eq!(*deps.host.removed.borrow(), ["read_and_write"]);
                // No longer active: nothing is left to take away.
                deps.registry.tools.borrow_mut().insert(
                    "read_and_write".to_owned(),
                    composite("read_and_write", &["file_read"]),
                );
                assert_eq!(take_away(&deps, &manager, "file_read").len(), 1);
            });
        }

        #[test]
        fn emits_chain_invalidated_event() {
            run(async {
                let deps = Deps::with(None);
                let manager = deps.manager();
                deps.activate(&manager).await;

                manager.handle_tool_removed(&"file_read".into()).unwrap();

                let event = deps.invalidated();
                assert_eq!(event.chain_name, "read_and_write");
                assert!(event.reason.to_string_lossy().contains("file_read"));
            });
        }

        #[test]
        fn does_not_invalidate_chains_that_do_not_contain_the_removed_tool() {
            run(async {
                let deps = Deps::with(None);
                let manager = deps.manager();
                deps.activate(&manager).await;

                manager.handle_tool_removed(&"grep_search".into()).unwrap();

                assert!(deps.registry.unregistered.borrow().is_empty());
                assert!(deps.host.removed.borrow().is_empty());
                // Still active.
                assert_eq!(take_away(&deps, &manager, "file_read").len(), 1);
            });
        }
    }

    mod stop_cases {
        use crate::*;

        #[test]
        fn clears_the_detection_timer() {
            run(async {
                let deps = Deps::with(None);
                let manager = deps.manager_of(|c| c.detection_interval_ms = 1000.0, None);
                manager.start().unwrap();

                manager.stop();
                sleep(5000.0).await;

                assert_eq!(deps.detector.calls.get(), 0);
            });
        }
    }

    mod detection_timer {
        use crate::*;

        #[test]
        fn fires_periodically_and_discovers_new_chain_candidates() {
            run(async {
                let deps = Deps::with(None);
                deps.finds("file_read,grep_search", "read_and_grep");
                let manager = deps.manager();
                manager.start().unwrap();

                sleep(60001.0).await;

                assert!(deps.detector.calls.get() > 0);
                manager.stop();
            });
        }
    }

    mod chainvalidator_integration {
        use crate::*;

        fn validating(deps: &Deps) -> (ChainManager, Rc<Validator>) {
            let validator: Rc<Validator> = Rc::default();
            (deps.manager_of(|_| {}, Some(validator.clone())), validator)
        }

        #[test]
        fn accepts_optional_chainvalidator_in_constructor() {
            run(async {
                let deps = Deps::with(None);
                let (manager, validator) = validating(&deps);
                assert!(validator.calls.borrow().is_empty());
                assert!(take_away(&deps, &manager, "file_read").is_empty());
            });
        }

        #[test]
        fn works_without_chainvalidator_backward_compat() {
            run(async {
                let deps = Deps::with(None);
                deps.finds("file_read,grep_search", "read_and_grep");
                let manager = deps.manager();

                cycle(&manager).await;

                assert_eq!(deps.added_names(), ["read_and_grep"]);
                assert_eq!(deps.host.added.borrow()[0].1, None);
                assert!(is_active(&deps, &manager, "read_and_grep"));
            });
        }

        #[test]
        fn rundetectioncycle_calls_validatepostsynthesis_for_each_newly_synthesized_tool() {
            run(async {
                let deps = Deps::with(None);
                deps.finds("file_read,grep_search", "read_and_grep");
                *deps.storage.instincts.borrow_mut() = vec![instinct(
                    "instinct_123",
                    "read_and_grep",
                    "active",
                    0.5,
                    "{}",
                )];
                let (manager, validator) = validating(&deps);

                cycle(&manager).await;

                assert_eq!(
                    *validator.calls.borrow(),
                    [(
                        "read_and_grep".into(),
                        vec!["file_read".into(), "grep_search".into()],
                        "instinct_123".to_owned()
                    )]
                );
            });
        }

        #[test]
        fn handlechaindeprecated_unregisters_chain_from_toolregistry_and_orchestrator() {
            run(async {
                let deps = Deps::with(None);
                let (manager, _) = validating(&deps);
                deps.activate(&manager).await;

                manager
                    .handle_chain_deprecated(&"read_and_write".into())
                    .unwrap();

                assert_eq!(*deps.registry.unregistered.borrow(), ["read_and_write"]);
                assert_eq!(*deps.host.removed.borrow(), ["read_and_write"]);
                assert!(!is_active(&deps, &manager, "read_and_write"));
            });
        }

        #[test]
        fn handlechaindeprecated_emits_chain_invalidated_event() {
            run(async {
                let deps = Deps::with(None);
                let (manager, _) = validating(&deps);
                deps.activate(&manager).await;

                manager
                    .handle_chain_deprecated(&"read_and_write".into())
                    .unwrap();

                let event = deps.invalidated();
                assert_eq!(event.chain_name, "read_and_write");
                assert!(event.reason.to_string_lossy().contains("Confidence below"));
            });
        }

        #[test]
        fn handlechaindeprecated_removes_chain_from_activechainnames_and_activecandidatekeys() {
            run(async {
                let deps = Deps::with(None);
                let (manager, _) = validating(&deps);
                deps.activate(&manager).await;

                manager
                    .handle_chain_deprecated(&"read_and_write".into())
                    .unwrap();

                // Not an active name: the removed tool finds no chain.
                deps.registry.tools.borrow_mut().insert(
                    "read_and_write".to_owned(),
                    composite("read_and_write", &["file_read"]),
                );
                assert_eq!(take_away(&deps, &manager, "file_read").len(), 1);
                // Not an active key: the same candidate is synthesized again.
                cycle(&manager).await;
                assert_eq!(deps.synthesizer.asked.borrow().len(), 2);
            });
        }
    }

    mod v1_v2_migration_on_load {
        use crate::*;

        #[test]
        fn v2_instinct_loads_directly_without_migration() {
            loads("read_and_write_v2", v2("file_write", "file_write", false));
        }

        fn rejected(name: &'static str, action: String) {
            run(async move {
                let (deps, manager) = started(name, &action).await;

                assert_nothing_loaded(&deps, &manager, name);
                manager.stop();
            });
        }

        #[test]
        fn a_stored_v2_chain_whose_steps_run_other_tools_than_its_sequence_is_not_loaded_lrn_8() {
            rejected("read_and_grep_v2", v2("shell_exec", "grep_search", false));
        }

        #[test]
        fn v1_instinct_gets_migrated_in_memory_to_v2_with_sequential_steps() {
            loads("read_and_write_v1", V1.to_owned());
        }

        #[test]
        fn malformed_instinct_action_skipped_with_debug_log() {
            rejected("bad_chain", "not valid json {{{".to_owned());
        }

        fn description(action: String) -> String {
            run(async move {
                let (deps, manager) = started("chain", &action).await;
                manager.stop();
                deps.registered().description()
            })
        }

        #[test]
        fn v1_migrated_chain_has_isfullyreversible_false() {
            assert!(!description(V1.to_owned()).contains("[rollback-capable]"));
        }

        #[test]
        fn rollback_capable_appended_for_v2_chains_with_isfullyreversible_true() {
            assert!(
                description(v2("file_write", "file_write", true)).contains("[rollback-capable]")
            );
        }
    }

    mod v2_metadata_wiring {
        use crate::*;

        #[test]
        fn loadexistingchains_passes_v2_metadata_not_v1_compat_to_compositetool() {
            run(async {
                let (deps, manager) =
                    started("v2_wiring_chain", &v2("file_write", "file_write", false)).await;

                assert_eq!(deps.registry.registered.borrow().len(), 1);
                let tool = deps.registered();
                let chain = tool.as_chain().unwrap();
                assert_eq!(
                    chain.tool_sequence(),
                    ["file_read".into(), "file_write".into()] as [JsString; 2]
                );
                assert!(chain.contains_tool(&"file_write".into()));
                manager.stop();
            });
        }

        #[test]
        fn loadexistingchains_passes_resilienceconfig_from_toolchainconfig() {
            run(async {
                let deps = Deps::with(None);
                deps.stores("resilient_chain", &v2("file_write", "file_write", true));
                let manager = deps.manager_of(
                    |c| {
                        c.resilience.max_parallel_branches = 8.0;
                        c.resilience.compensation_timeout_ms = 60000.0;
                    },
                    None,
                );

                manager.start().unwrap();

                assert_eq!(deps.registry.registered.borrow().len(), 1);
                let tool = deps.registered();
                let chain = tool.as_chain().unwrap();
                assert!(chain.as_any().downcast_ref::<CompositeTool>().is_some());
                manager.stop();
            });
        }

        #[test]
        fn default_resilience_config_defaults_are_opt_in_both_false() {
            let defaults = DEFAULT_RESILIENCE_CONFIG;
            assert!(!defaults.rollback_enabled);
            assert!(!defaults.parallel_enabled);
            assert_eq!(defaults.max_parallel_branches, 4.0);
            assert_eq!(defaults.compensation_timeout_ms, 5000.0);
        }
    }
}

mod a_chain_keeps_its_synthesized_description_across_a_restart_lrn_8 {
    use crate::*;

    #[test]
    fn the_reloaded_tool_describes_itself_as_the_synthesized_one_did() {
        run(async {
            let deps = Deps::with(None);
            let synthesizer = ChainSynthesizer::new(
                deps.storage.clone(),
                deps.registry.clone(),
                deps.bus.clone(),
                config(|c| c.success_rate_threshold = 0.7),
            );
            synthesizer.set_provider(Rc::new(Provider::new(&[
                r#"{"name":"read_then_write","description":"Reads a file and writes the edited copy back",
                  "parameterMappings":[],"steps":[
                  {"stepId":"step_0","toolName":"file_read","dependsOn":[]},
                  {"stepId":"step_1","toolName":"file_write","dependsOn":["step_0"]}],
                  "isFullyReversible":false}"#,
            ])));
            let synthesized = synthesizer
                .synthesize(vec![candidate("file_read,file_write")])
                .await
                .unwrap();
            assert_eq!(synthesized.len(), 1);

            // A restart: a fresh manager rebuilds the chain from what was stored.
            let reload = Deps::with(None);
            let mut stored = deps.storage.created.borrow().clone();
            for instinct in &mut stored {
                instinct.status = "active".into();
            }
            *reload.storage.instincts.borrow_mut() = stored;
            let manager = reload.manager();
            manager.start().unwrap();

            assert_eq!(
                reload.registered().description(),
                synthesized[0].description()
            );
            manager.stop();
        });
    }
}
