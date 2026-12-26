//! `module-decomposition`, `project-context-workspace`, `prompt-creation-directive`,
//! `rag-context-budget`, `runtime-artifact-prompt-ownership`, `tool-schema-budget` and
//! `unknown-tool-hint` `.test.ts`.

use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::ToolDefinition;
use sb_contracts::learning::types::Instinct;
use sb_js::JsString;
use sb_js::json::{Object, Value, parse};
use sb_js::jsre::RegExp;
use sb_learning::learning::runtime_artifact_manager::{
    RuntimeArtifactEvaluationInput, RuntimeArtifactManager, Verdict,
};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_prompt::agents::context::strada_knowledge as sk;
use sb_prompt::agents::orchestrator_context_builder as cb;
use sb_prompt::agents::{paor_prompts, tool_schema_budget, unknown_tool_hint};
use sb_replay::TempDir;
use sb_sqlite::Db;
use sb_verify::agents::prompt_targets::{
    build_creation_execution_directive, build_explicit_target_execution_directive,
};

use crate::support;

pub fn matches(text: &str, pattern: &str, flags: &str) -> bool {
    RegExp::from_str(pattern, flags)
        .unwrap()
        .try_test(JsString::from(text).units())
        .unwrap()
}

mod module_decomposition_guidance {
    use super::*;

    fn preamble(pattern: &str) {
        assert!(matches(sk::STRADA_AGENT_PREAMBLE, pattern, ""), "{pattern}");
    }

    #[test]
    fn states_that_a_project_is_many_modules_not_one() {
        preamble("Module Decomposition");
        preamble("MANY modules");
        preamble(r"not one\s+module for the whole game");
    }

    #[test]
    fn gives_a_usable_test_for_where_a_boundary_falls() {
        preamble("change for unrelated reasons");
        preamble("one concern end to end");
    }

    #[test]
    fn names_concrete_concerns_rather_than_abstractions() {
        let lower = sb_js::to_lower_case(sk::STRADA_AGENT_PREAMBLE);
        for concern in ["input", "camera", "patrol", "inventory"] {
            assert!(lower.contains(concern), "{concern} not named");
        }
    }

    #[test]
    fn says_what_a_module_must_carry_to_exist() {
        preamble(r"own `\.asmdef`");
        preamble(r"\*ModuleConfig");
        preamble("Tests/Runtime");
    }

    #[test]
    fn rules_out_the_layer_folder_substitute_explicitly() {
        preamble("Layer folders inside a single module");
        preamble(r"one assembly boundary wearing\s+five names");
    }

    #[test]
    fn keeps_the_multi_module_file_tree_it_is_describing() {
        assert!(sk::STRADA_AGENT_PREAMBLE.contains("CoreModule/"));
        assert!(sk::STRADA_AGENT_PREAMBLE.contains("CombatModule/"));
    }

    #[test]
    fn allows_a_submodule_that_genuinely_belongs_to_its_parent() {
        preamble("Nest a submodule only when it is genuinely PART OF");
        preamble("WaypointModule");
    }

    #[test]
    fn gives_the_test_for_when_a_submodule_should_be_top_level_instead() {
        preamble("another module could equally depend on");
    }

    #[test]
    fn rejects_a_wrapper_named_after_the_game() {
        preamble("named after the game or the feature set");
        preamble("<Game>Module/PatrolModule");
        preamble(r"<Game> is the game,\s+not a concern");
    }
}

mod project_context_under_a_workspace {
    use super::*;

    const PATH: &str = "/tmp/strada-workspaces/task-abc/MarshSurvey";

    fn says(pattern: &str) {
        assert!(
            matches(&sk::build_project_context(PATH), pattern, "i"),
            "{pattern}"
        );
    }

    #[test]
    fn still_states_the_active_path() {
        assert!(sk::build_project_context(PATH).contains(PATH));
    }

    #[test]
    fn says_this_path_wins_over_any_path_in_the_task_text() {
        says("task|instructions|request");
        says("different (absolute )?path");
    }

    #[test]
    fn says_the_agents_work_exists_only_under_this_path() {
        says("only.*(tree|copy|directory).*(work|changes|edits)|work.*only exists");
    }

    #[test]
    fn extends_the_rule_to_shell_commands_and_compiles() {
        says("shell|command");
        says("compil|verif|build");
    }
}

mod creation_directive {
    use super::*;

    const GREENFIELD: &str = "Bir aricilik yonetim oyunu gelistir. Kovan denetimi, cicek takvimi ve bal satis defteri kur.";
    const WITH_TARGET: &str =
        "Assets/Scripts altina Apiary namespace'inde HiveLedger.cs adli tek bir C# dosyasi yaz.";

    fn creation(prompt: &str) -> String {
        build_creation_execution_directive(&prompt.into())
            .unwrap()
            .to_string()
    }

    fn planning(task: &str) -> String {
        paor_prompts::build_planning_prompt(&task.into(), None, false)
            .unwrap()
            .to_string_lossy()
    }

    #[test]
    fn fires_for_a_creation_request_that_names_no_files() {
        let directive = creation(GREENFIELD);
        assert!(directive.contains("Execution Priority"));
        assert!(matches(&directive, "deliverable is new source files", "i"));
    }

    #[test]
    fn tells_the_agent_not_to_validate_architecture_that_does_not_exist_yet() {
        assert!(matches(
            &creation(GREENFIELD),
            "not.*(analysis|architecture validation).*not written yet|nothing there to validate",
            "i"
        ));
    }

    #[test]
    fn defers_to_the_explicit_target_directive_when_the_user_named_a_path() {
        assert_eq!(creation(WITH_TARGET), "");
        let explicit = build_explicit_target_execution_directive(&WITH_TARGET.into()).unwrap();
        assert!(!explicit.is_empty());
    }

    #[test]
    fn stays_silent_when_nothing_is_being_created() {
        assert_eq!(creation("Bu projede kac tane script var?"), "");
        assert_eq!(creation("Explain how the honey ledger is kept"), "");
    }

    #[test]
    fn recognises_creation_verbs_in_both_languages_the_assistant_is_driven_in() {
        for prompt in [
            "Build a pollen forecast for the meadow",
            "Bir kovan takvimi olustur",
            "Implement swarm alerts",
            "Bal fiyat kurallarini yaz",
        ] {
            assert_ne!(creation(prompt), "", "{prompt}");
        }
    }

    #[test]
    fn carries_the_creation_directive_for_a_greenfield_task() {
        assert!(matches(
            &planning(GREENFIELD),
            "deliverable is new source files",
            "i"
        ));
    }

    #[test]
    fn carries_the_target_directive_and_only_that_one_when_a_path_is_named() {
        let prompt = planning(WITH_TARGET);
        assert!(prompt.contains("The user named explicit targets"));
        assert!(!matches(&prompt, "deliverable is new source files", "i"));
    }
}

mod rag_context_budget {
    use super::*;

    /// The `maxTokens` the pipeline was asked to format within.
    fn asked(cap: f64, window: f64) -> Vec<Value> {
        support::start_logger();
        let input = format!(
            r#"{{"world":{{"analysis":"absent","memories":"absent","rag":{{"max":{cap},"spans":true,"include":1,"text":"rag context","results":[{{"content":"public class IrrigationScheduler {{}}","score":0.9}}]}}}},
            "params":{{"chatId":"chat-1","conversationScope":"chat-1","identityKey":"user-1","prompt":"how does the irrigation scheduler pick a valve","providerContextWindow":{window}}}}}"#
        );
        let built = support::prompt(&parse(&input).unwrap()).unwrap();
        support::items(support::at(&built, "calls"))
            .iter()
            .map(support::items)
            .filter(|call| support::text_of(&call[0]) == "format")
            .map(|call| support::at(&call[2], "maxTokens").clone())
            .collect()
    }

    #[test]
    fn injects_up_to_the_configured_cap_when_the_context_window_has_room() {
        assert_eq!(asked(12_000.0, 1_000_000.0), [Value::Number(12_000.0)]);
    }

    #[test]
    fn still_keeps_retrieved_context_inside_5_of_a_small_context_window() {
        assert_eq!(asked(12_000.0, 32_000.0), [Value::Number(1_600.0)]);
    }
}

mod a_private_rules_artifact_guidance_does_not_reach_another_persons_prompt {
    use super::*;

    const PROJECT: &str = "/projects/widget-shop";

    struct World {
        storage: LearningStorage,
        manager: Rc<RuntimeArtifactManager>,
        _dir: TempDir,
    }

    fn world() -> World {
        let dir = TempDir::new().unwrap();
        let home = std::path::Path::new(&dir.path()).join("home");
        let storage = LearningStorage::with_strada_home(
            Db::spawn().unwrap(),
            ":memory:",
            home.to_str().unwrap(),
        );
        storage.initialize().unwrap();
        let manager = Rc::new(RuntimeArtifactManager::new(storage.clone()));
        World {
            storage,
            manager,
            _dir: dir,
        }
    }

    fn instinct(id: &str, scope: &str, user: Option<&str>) -> Instinct {
        let now = sb_rt::date_now();
        let mut stats = Object::new();
        for (key, value) in [
            ("timesSuggested", 9.0),
            ("timesApplied", 9.0),
            ("timesFailed", 0.0),
            ("successRate", 1.0),
            ("averageExecutionMs", 10.0),
        ] {
            stats.insert(key, value);
        }
        Instinct {
            id: id.into(),
            name: "pooling compile rule".into(),
            r#type: "tool_usage".into(),
            status: "active".into(),
            confidence: 0.95,
            trigger_pattern: "pooling compile error in the build".into(),
            action: "Read the compile output, inspect the pooling files, rerun the build".into(),
            context_conditions: Vec::new(),
            stats: sb_contracts::learning::types::InstinctStats {
                times_suggested: 9.0,
                times_applied: 9.0,
                times_failed: 0.0,
                success_rate: 1.0,
                average_execution_ms: 10.0,
                ..Default::default()
            },
            created_at: now,
            updated_at: now,
            evolved_to: None,
            source_trajectory_ids: Vec::new(),
            tags: Vec::new(),
            embedding: None,
            bayesian_alpha: None,
            bayesian_beta: None,
            cooling_started_at: None,
            cooling_failures: None,
            origin_session_id: None,
            origin_boot_count: None,
            cross_session_hit_count: None,
            migrated_at: None,
            factor_recency: None,
            factor_consistency: None,
            factor_scope_breadth: None,
            factor_user_validation: None,
            factor_cross_session: None,
            trust_level: None,
            seed: None,
            scope_type: Some(scope.into()),
            user_id: user.map(str::to_owned),
        }
    }

    /// The artifact of `instinct`, taken through to 'active'.
    fn promote(world: &World, instinct: &Instinct) -> JsString {
        let made = world
            .manager
            .materialize_shadow_artifact(instinct, None)
            .unwrap();
        let id = made.artifact.id.to_string();
        for _ in 0..5 {
            world
                .manager
                .record_evaluation(&RuntimeArtifactEvaluationInput {
                    artifact_ids: vec![id.clone()],
                    exposed_artifact_ids: Vec::new(),
                    presented_instinct_ids: vec![instinct.id.to_string()],
                    identity_key: None,
                    verdict: Verdict::Clean,
                    blocker: false,
                    reason: "Verifier clean with the guidance in the prompt.".into(),
                    failure_fingerprint: None,
                })
                .unwrap();
        }
        let promoted = world.storage.get_runtime_artifact(&id).unwrap().unwrap();
        assert_eq!(
            promoted.state.as_str(),
            "active",
            "fixture did not reach 'active'"
        );
        promoted.guidance
    }

    async fn prompt_for(world: &World, user: Option<&str>) -> String {
        let mut deps = support::bare_deps();
        deps.project_path = PROJECT.to_owned();
        deps.get_task_execution_context = Some(Box::new(|| {
            Some(cb::TaskExecutionContext {
                chat_id: "chat-1".to_owned(),
                task_run_id: None,
            })
        }));
        deps.runtime_artifact_manager = Some(world.manager.clone());
        let layers = cb::build_context_layers(
            Rc::new(deps),
            "goal-scope".to_owned(),
            "exec-scope".to_owned(),
            "Fix the pooling compile error and rerun the build".into(),
            None,
            None,
            user.map(|user| cb::RecallIdentity {
                user_id: Some(user.to_owned()),
                project_id: Some(PROJECT.to_owned()),
            }),
        );
        layers.await.unwrap().context.to_string_lossy()
    }

    #[test]
    fn proof_alices_promoted_private_rule_is_written_into_her_prompt_and_nobody_elses() {
        sb_rt::run(async {
            let world = world();
            let alices = instinct("instinct_alice_prompt", "user", Some("alice"));
            let storage = &world.storage;
            storage.create_instinct(&alices, Some(PROJECT)).unwrap();
            let guidance = promote(&world, &alices).to_string_lossy();

            assert!(prompt_for(&world, Some("alice")).await.contains(&guidance));
            assert!(!prompt_for(&world, Some("bob")).await.contains(&guidance));
            assert!(!prompt_for(&world, None).await.contains(&guidance));
        })
        .unwrap();
    }

    #[test]
    fn guard_shared_project_guidance_still_reaches_every_prompt_identified_or_not() {
        sb_rt::run(async {
            let world = world();
            let shared = instinct("instinct_shared_prompt", "project", None);
            let storage = &world.storage;
            storage.create_instinct(&shared, Some(PROJECT)).unwrap();
            let guidance = promote(&world, &shared).to_string_lossy();

            for user in [Some("alice"), Some("bob"), None] {
                assert!(
                    prompt_for(&world, user).await.contains(&guidance),
                    "{user:?}"
                );
            }
        })
        .unwrap();
    }
}

mod tool_schema_budget_cases {
    use super::*;

    fn def(name: &str, length: usize) -> ToolDefinition {
        let schema = parse(r#"{"type":"object","properties":{}}"#).unwrap();
        ToolDefinition {
            name: name.to_owned(),
            description: "d".repeat(length),
            input_schema: schema.as_object().unwrap().clone(),
        }
    }

    #[test]
    fn sizes_each_definition_as_the_provider_sees_it_and_ranks_the_largest_first() {
        let defs = [def("small", 10), def("big", 1000), def("mid", 100)];
        let chars = |d| tool_schema_budget::tool_schema_chars(d).unwrap();
        let budget = tool_schema_budget::summarize_tool_schema_sizes(&defs, Some(2)).unwrap();
        assert_eq!(budget.tools, 3.0);
        assert_eq!(budget.total_chars, defs.iter().map(chars).sum::<f64>());
        let names: Vec<_> = budget.largest.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["big", "mid"]);
        assert_eq!(budget.largest[0].chars, chars(&defs[1]));
        let share = (chars(&defs[1]) + chars(&defs[2])) / budget.total_chars;
        assert!((budget.largest_share - share).abs() < 5e-7);
    }

    #[test]
    fn an_empty_list_is_zero_not_nan() {
        let budget = tool_schema_budget::summarize_tool_schema_sizes(&[], None).unwrap();
        assert_eq!(budget.tools, 0.0);
        assert_eq!(budget.total_chars, 0.0);
        assert!(budget.largest.is_empty());
        assert_eq!(budget.largest_share, 0.0);
    }
}

mod unknown_tool_hint_cases {
    use super::*;

    fn tools() -> Vec<String> {
        [
            "shell_exec",
            "file_read",
            "file_write",
            "grep_search",
            "glob_search",
            "unity_generate_sprite",
            "unity_bind_sprite",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    fn suggest(name: &str, registered: &[String]) -> Option<String> {
        unknown_tool_hint::suggest_tool(name, registered).unwrap()
    }

    #[test]
    fn names_shell_exec_for_bash() {
        assert_eq!(suggest("bash", &tools()).as_deref(), Some("shell_exec"));
        assert_eq!(
            unknown_tool_hint::unknown_tool_message("bash", &tools()).unwrap(),
            "Error: unknown tool 'bash' — did you mean shell_exec? Only the tools in this request's tool list exist; call one of those by its exact name."
        );
    }

    #[test]
    fn matches_by_shared_tokens_when_no_alias_applies() {
        assert_eq!(
            suggest("generate_sprite", &tools()).as_deref(),
            Some("unity_generate_sprite")
        );
        assert_eq!(
            suggest("unity_sprite_bind", &tools()).as_deref(),
            Some("unity_bind_sprite")
        );
    }

    #[test]
    fn suggests_nothing_for_a_name_that_resembles_nothing_and_never_an_unregistered_tool() {
        assert_eq!(suggest("frobnicate", &tools()), None);
        assert_eq!(suggest("bash", &["file_read".to_owned()]), None);
        let message = unknown_tool_hint::unknown_tool_message("frobnicate", &tools()).unwrap();
        assert!(message.contains("unknown tool 'frobnicate'"));
        assert!(!message.contains("did you mean"));
    }
}

mod skill_knowledge_selection {
    use super::*;
    use sb_learning::agents::skill_knowledge_selection::{
        MAX_MEMORY_ENTRY_CHARS, clamp_memory_entry,
    };

    #[test]
    fn keys_on_the_clamped_text_when_the_entry_was_cut_on_the_entry_when_it_was_shown_whole() {
        let key = |full: &JsString| {
            let shown = clamp_memory_entry(full, MAX_MEMORY_ENTRY_CHARS);
            (cb::memory_dedup_key(full, &shown).unwrap(), shown)
        };
        let long = JsString::from("decision: ".repeat(300).as_str());
        let (cut_key, shown) = key(&long);
        assert!(shown.len() < long.len());
        assert_eq!(cut_key, shown);
        let short = JsString::from("decision: ship the swarm-alarm module first");
        assert_eq!(key(&short).0, short);
    }
}
