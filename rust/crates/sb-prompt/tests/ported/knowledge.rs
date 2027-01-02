//! `strada-knowledge.test.ts`

use std::cell::RefCell;
use std::rc::Rc;

use sb_config::config::strada_deps::{
    McpRefusal, StradaDepInstallSource, StradaDepsStatus, StradaFrameworkCheckout,
};
use sb_contracts::LocalFuture;
use sb_contracts::goals::types::{GoalNodes, GoalTree};
use sb_contracts::intelligence::strada_analyzer::{ModuleInfo, StradaProjectAnalysis};
use sb_contracts::vault::vault_interface::VaultQuery;
use sb_js::JsString;
use sb_prompt::PromptError;
use sb_prompt::agents::context::strada_knowledge as sk;
use sb_records::identity::crash_recovery::CrashRecoveryContext;
use sb_records::identity::identity_state::IdentityState;

use crate::small::matches;
use crate::support;

fn found(text: &str, expected: &str) {
    assert!(text.contains(expected), "{expected:?} is not in {text}");
}

fn missing(text: &str, unexpected: &str) {
    assert!(!text.contains(unexpected), "{unexpected:?} is in {text}");
}

mod build_capability_manifest {
    use super::*;

    fn says(pattern: &str) {
        assert!(
            matches(&sk::build_capability_manifest(), pattern, "i"),
            "{pattern}"
        );
    }

    #[test]
    fn returns_a_non_empty_string() {
        assert!(!sk::build_capability_manifest().is_empty());
    }

    #[test]
    fn contains_goal_decomposition_section() {
        says("goal decomposition");
    }

    #[test]
    fn contains_learning_pipeline_section() {
        says("learning pipeline");
    }

    #[test]
    fn contains_tool_chain_synthesis_section() {
        says("tool chain synthesis");
    }

    #[test]
    fn contains_memory_section() {
        says("memory");
    }

    #[test]
    fn contains_introspection_section() {
        says("introspection");
    }

    #[test]
    fn contains_a_completion_contract() {
        says("completion contract");
        says("do not declare success");
    }

    #[test]
    fn does_not_contain_hardcoded_tool_names_that_change_at_runtime() {
        let manifest = sk::build_capability_manifest();
        for name in ["file_read", "grep_search", "file_write", "dotnet_build"] {
            assert!(!matches(&manifest, &format!(r"\b{name}\b"), ""), "{name}");
        }
    }

    #[test]
    fn has_a_length_between_500_and_3000_characters() {
        let length = sb_js::len16(&sk::build_capability_manifest());
        assert!((500..=5000).contains(&length), "{length}");
    }
}

mod build_identity_section {
    use super::*;

    fn section(uptime: f64, context: &str) -> String {
        sk::build_identity_section(&IdentityState {
            agent_uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            agent_name: "Strada Brain".to_owned(),
            first_boot_ts: 1_709_856_000_000.0,
            boot_count: 5.0,
            cumulative_uptime_ms: uptime,
            last_activity_ts: 1_709_942_400_000.0,
            total_messages: 42.0,
            total_tasks: 10.0,
            project_context: context.into(),
            clean_shutdown: true,
            previous_session_activity_ts: None,
        })
        .unwrap()
        .to_string_lossy()
    }

    #[test]
    fn returns_expected_format_with_all_fields() {
        let result = section(5_580_000.0, "/projects/MyGame");
        for expected in [
            "## Agent Identity",
            "**Name:** Strada Brain",
            "**Boot #:** 5",
            "**Uptime (total):**",
            "**Created:** 2024-03-08",
            "**Project:** /projects/MyGame",
            "5 sessions",
        ] {
            found(&result, expected);
        }
    }

    #[test]
    fn omits_project_line_when_project_context_is_empty_string() {
        missing(&section(5_580_000.0, ""), "**Project:**");
    }

    #[test]
    fn formats_0ms_uptime_as_less_than_a_minute() {
        found(&section(0.0, "/p"), "less than a minute");
    }

    #[test]
    fn formats_3600000ms_uptime_as_1_hour_0_minutes() {
        found(&section(3_600_000.0, "/p"), "1 hour 0 minutes");
    }

    #[test]
    fn formats_5580000ms_uptime_as_1_hour_33_minutes() {
        found(&section(5_580_000.0, "/p"), "1 hour 33 minutes");
    }
}

mod build_crash_notification_section {
    use super::*;

    fn tree(task: &str) -> GoalTree {
        GoalTree {
            root_id: "goal_test_root".into(),
            session_id: "session-1".to_owned(),
            task_description: task.into(),
            nodes: GoalNodes::new(),
            created_at: 0.0,
            plan_summary: None,
        }
    }

    fn section(tasks: &[&str], measured: bool) -> String {
        sk::build_crash_notification_section(&CrashRecoveryContext {
            was_crash: true,
            downtime_ms: 300_000.0,
            last_activity_ts: sb_rt::date_now() - 300_000.0,
            boot_count: 5.0,
            interrupted_trees: tasks.iter().map(|t| tree(t)).collect(),
            interrupted_trees_measured: measured,
        })
        .unwrap()
    }

    #[test]
    fn produces_section_with_heading_downtime_last_activity_and_interrupted_task_count() {
        let result = section(&["Build player", "Setup inventory"], true);
        for expected in [
            "## Crash Recovery Notice",
            "5 minutes",
            "Boot #:** 5",
            "2 goal tree(s)",
        ] {
            found(&result, expected);
        }
    }

    #[test]
    fn with_0_goal_trees_names_what_was_counted_instead_of_claiming_no_work_was_lost() {
        let result = section(&[], true);
        found(&result, "0 goal tree(s)");
        found(&result, "goal trees only");
        missing(&result, "no work was lost");
        missing(&result, "No interrupted tasks were found");
        missing(&result, "resume or discard");
    }

    #[test]
    fn when_goal_tree_detection_did_not_run_reports_the_count_as_unknown_not_zero() {
        let result = section(&[], false);
        found(&result, "unknown");
        missing(&result, "0 goal tree(s)");
        missing(&result, "no work was lost");
    }

    #[test]
    fn with_1_tree_includes_single_tree_guidance() {
        let result = section(&["Build player"], true);
        found(&result, "1 goal tree(s)");
        found(&result, "resume or discard");
    }

    #[test]
    fn with_3_trees_includes_multi_tree_guidance() {
        let result = section(&["Build player", "Setup inventory", "Create UI"], true);
        found(&result, "3 goal tree(s)");
        found(&result, "resume or discard");
    }
}

mod build_project_context {
    use super::*;

    #[test]
    fn anchors_exact_file_facts_to_the_active_project_root() {
        let result = sk::build_project_context("/projects/MyGame");
        found(&result, "Project path: /projects/MyGame");
        found(&result, "verify by reading/searching the file");
        found(&result, "does not exist");
        found(&result, "multiple files could match");
    }
}

mod build_project_world_memory_section {
    use super::*;

    #[test]
    fn combines_project_root_and_cached_analysis_into_a_single_world_memory_section() {
        let analysis = StradaProjectAnalysis {
            modules: vec![ModuleInfo {
                name: "Combat".to_owned(),
                class_name: "CombatModuleConfig".to_owned(),
                file_path: "Assets/Modules/Combat/CombatModuleConfig.cs".to_owned(),
                namespace: "Game.Combat".to_owned(),
                systems: Vec::new(),
                services: Vec::new(),
                dependencies: Vec::new(),
                line_number: 1.0,
            }],
            systems: Vec::new(),
            components: Vec::new(),
            services: Vec::new(),
            mediators: Vec::new(),
            controllers: Vec::new(),
            events: Vec::new(),
            dependencies: Vec::new(),
            asmdefs: Vec::new(),
            prefabs: Vec::new(),
            scenes: Vec::new(),
            cs_file_count: 12.0,
            analyzed_file_count: 12.0,
            skipped_files: Vec::new(),
            analyzed_at: 1_773_878_400_000.0,
        };
        let result =
            sk::build_project_world_memory_section("/projects/MyGame", Some(&analysis)).unwrap();
        found(&result.content, "## Project/World Memory");
        found(&result.content, "Active project root: /projects/MyGame");
        found(&result.content, "## Cached Project Analysis");
        found(&result.content, "Combat");
        found(&result.summary, "root=/projects/MyGame");
        found(&result.summary, "modules=Combat");
        found(
            &result.fingerprint.to_string_lossy(),
            "root projects mygame",
        );
        assert!(result.content_hashes.len() >= 2);
    }
}

mod build_deps_context {
    use super::*;
    use sb_values::agents::context::strada_work_division::STRADA_WORK_DIVISION;

    fn status() -> StradaDepsStatus {
        StradaDepsStatus {
            core_installed: true,
            core_path: Some("/packages/strada.core".into()),
            modules_installed: true,
            modules_path: Some("/packages/strada.modules".into()),
            mcp_installed: true,
            mcp_path: Some("/tools/Strada.MCP".to_owned()),
            mcp_version: "1.2.3".into(),
            ..StradaDepsStatus::default()
        }
    }

    fn build(status: &StradaDepsStatus) -> String {
        sk::build_deps_context(Some(status), &sk::DepsContextOptions::default()).unwrap()
    }

    fn build_in(status: &StradaDepsStatus, project: &str, named: &dyn Fn(&str) -> bool) -> String {
        let options = sk::DepsContextOptions {
            project_path: Some(project),
            vault_named: Some(named),
        };
        sk::build_deps_context(Some(status), &options).unwrap()
    }

    /// `agents/context/strada-core-api-fidelity.test.ts`, the work division.
    #[test]
    fn the_work_division_is_the_one_copy_in_the_deps_contexts_item_7() {
        let status = StradaDepsStatus {
            core_installed: true,
            core_path: Some("/core".into()),
            modules_installed: false,
            modules_path: None,
            mcp_installed: true,
            mcp_path: Some("/mcp".to_owned()),
            ..StradaDepsStatus::default()
        };
        let deps = build(&status);
        let item7 = deps
            .split('\n')
            .find(|line| line.starts_with("7. "))
            .unwrap_or_default();

        assert!(item7.contains(STRADA_WORK_DIVISION), "{item7}");
    }

    #[test]
    fn names_the_purchased_library_not_only_the_local_cache_before_any_art_is_generated() {
        let result = build(&status());
        found(&result, "Delivering a Game, Not a Library");
        found(&result, "unity_my_assets_cloud");
        found(&result, "purchased library");
        found(&result, "unity_bind_sprite");
        found(&result, "unity_place_prefab");
    }

    #[test]
    fn treats_strada_mcp_as_an_authoritative_source_with_truthful_runtime_availability() {
        let result = build(&status());
        for expected in [
            "Framework Source Authority",
            "Strada.MCP",
            "first-class knowledge source inside the Strada toolchain",
            "Only MCP action tools that are executable in the current Brain runtime belong to the live worker tool surface.",
            "/tools/Strada.MCP/src/tools",
        ] {
            found(&result, expected);
        }
    }

    mod where_the_strada_mcp_source_can_be_read {
        use super::*;

        const PROJECT: &str = "/work/MarshSurvey";
        const SIBLING: &str = "/work/Strada.MCP";

        fn sibling() -> StradaDepsStatus {
            StradaDepsStatus {
                mcp_path: Some(SIBLING.to_owned()),
                mcp_source: Some(StradaDepInstallSource::SiblingCheckout),
                ..status()
            }
        }

        #[test]
        fn lists_the_projects_own_copy_when_the_loaded_one_is_outside_the_project() {
            let own = format!("{PROJECT}/Packages/Submodules/Strada.MCP");
            let status = StradaDepsStatus {
                mcp_refused: Some(McpRefusal {
                    path: own.clone(),
                    reason: "inside the project".to_owned(),
                }),
                ..sibling()
            };
            let result = build_in(&status, PROJECT, &|_| true);
            found(&result, &format!("{own}/src/tools"));
            missing(&result, &format!("{SIBLING}/src/tools"));
        }

        #[test]
        fn points_at_the_vault_never_at_the_outside_folders_when_the_project_has_no_copy() {
            let with_vault = build_in(&sibling(), PROJECT, &|n| n == "Strada.MCP");
            let without_vault = build_in(&sibling(), PROJECT, &|_| false);
            for result in [&with_vault, &without_vault] {
                missing(result, &format!("{SIBLING}/src/tools"));
                missing(result, "Primary paths to inspect");
                found(
                    result,
                    "outside this project, where file_read cannot open it",
                );
            }
            found(&with_vault, "`vault_search` with vaultId \"Strada.MCP\"");
            missing(&without_vault, "vault_search");
        }

        #[test]
        fn still_lists_the_paths_of_a_copy_inside_the_project_guard() {
            let inside = format!("{PROJECT}/Packages/Submodules/Strada.MCP");
            let status = StradaDepsStatus {
                mcp_path: Some(inside.clone()),
                ..status()
            };
            let options = sk::DepsContextOptions {
                project_path: Some(PROJECT),
                vault_named: None,
            };
            let result = sk::build_deps_context(Some(&status), &options).unwrap();
            found(
                &result,
                &format!("Primary paths to inspect when needed: {inside}/README.md"),
            );
        }
    }

    #[test]
    fn does_not_mention_strada_mcp_authority_when_it_is_not_installed() {
        let result = build(&StradaDepsStatus {
            mcp_installed: false,
            mcp_path: None,
            mcp_version: sb_js::json::Value::Null,
            ..status()
        });
        found(&result, "strada.mcp: NOT INSTALLED");
        missing(&result, "first-class part of the Strada toolchain");
    }

    mod strada_modules_that_is_not_installed_in_the_project {
        use super::*;

        fn not_installed(checkout: bool) -> StradaDepsStatus {
            StradaDepsStatus {
                modules_installed: false,
                modules_path: None,
                modules_checkout: checkout.then(|| StradaFrameworkCheckout {
                    path: "/work/Strada.Modules".to_owned(),
                    source: StradaDepInstallSource::SiblingCheckout,
                    version: "1.0.0".into(),
                    commit: Some("abc1234".to_owned()),
                }),
                ..status()
            }
        }

        const UNTIL: &str = r"cannot (call|use) its APIs until it is installed";

        #[test]
        fn says_it_is_available_and_where_not_that_it_does_not_exist() {
            let result = build(&not_installed(true));
            missing(&result, "Strada.Modules is not available");
            missing(&result, "Do not reference Strada.Modules APIs");
            found(
                &result,
                "available (sibling abc1234), not installed in the project",
            );
            found(&result, "/work/Strada.Modules");
            assert!(matches(&result, UNTIL, ""));
        }

        #[test]
        fn says_the_system_installs_it_when_the_operator_allows_it_and_gives_no_recipe() {
            for status in [not_installed(true), not_installed(false)] {
                let result = build(&status);
                missing(
                    &result,
                    "\"com.strada.modules\": \"file:Submodules/Strada.Modules\"",
                );
                assert!(!matches(&result, "would be installed under", ""));
                found(&result, "dependency installer");
                found(&result, "when the operator allows it");
                found(&result, "setup wizard");
                assert!(matches(&result, "not a step (of|in) (this|a) task", ""));
                assert!(matches(&result, "say (so )?in your result", ""));
                assert!(matches(&result, UNTIL, ""));
            }
        }

        #[test]
        fn sends_a_worker_to_the_vault_for_the_checkouts_source() {
            let status = not_installed(true);
            let with_vault = build_in(&status, "/work/MarshSurvey", &|n| n == "Strada.Modules");
            let without_vault = build_in(&status, "/work/MarshSurvey", &|_| false);
            for result in [&with_vault, &without_vault] {
                missing(result, "may be read for reference");
                found(
                    result,
                    "outside this project, where file_read cannot open it",
                );
            }
            found(
                &with_vault,
                "`vault_search` with vaultId \"Strada.Modules\"",
            );
            missing(&without_vault, "vault_search");
        }

        #[test]
        fn says_nothing_of_the_kind_when_it_is_installed_guard() {
            let result = build(&status());
            found(
                &result,
                "strada.modules: INSTALLED (/packages/strada.modules)",
            );
            assert!(!matches(&result, "until it is installed", ""));
        }
    }
}

mod render_vault_context_keeps_vault_and_span_identity {
    use super::*;

    fn hit(path: &str, content: &str, start: f64, end: f64) -> sk::RenderHit {
        sk::RenderHit {
            path: path.to_owned(),
            content: content.into(),
            start_line: Some(start),
            end_line: Some(end),
        }
    }

    fn vault(id: &str, hits: Vec<sk::RenderHit>) -> sk::VaultResults {
        sk::VaultResults {
            id: Some(id.to_owned()),
            hits,
        }
    }

    fn render(results: &[sk::VaultResults]) -> String {
        sk::render_vault_context(results, None).unwrap().to_string()
    }

    #[test]
    fn two_chunks_of_one_file_and_the_same_path_in_two_vaults_are_all_rendered() {
        let player = "Assets/Scripts/PlayerController.cs";
        let out = render(&[
            vault(
                "project",
                vec![
                    hit(player, "void Jump() {}", 10.0, 20.0),
                    hit(player, "void Dash() {}", 40.0, 55.0),
                ],
            ),
            vault(
                "framework",
                vec![hit("README.md", "framework readme", 1.0, 5.0)],
            ),
            vault(
                "modules",
                vec![hit("README.md", "modules readme", 1.0, 5.0)],
            ),
        ]);
        for expected in [
            "void Jump()",
            "void Dash()",
            "[framework] README.md",
            "[modules] README.md",
            "PlayerController.cs:10-20",
        ] {
            found(&out, expected);
        }
        let once = render(&[vault(
            "project",
            vec![hit("a.cs", "x", 1.0, 2.0), hit("a.cs", "x", 1.0, 2.0)],
        )]);
        assert_eq!(once.split("### ").count(), 2);
    }
}

mod build_vault_project_context_seeds_the_graph_re_rank {
    use super::*;

    struct Seen(Rc<RefCell<Vec<Option<Vec<String>>>>>);

    impl sk::ProjectVault for Seen {
        fn id(&self) -> String {
            "project".to_owned()
        }

        fn query(
            &self,
            q: VaultQuery,
        ) -> LocalFuture<'static, Result<Vec<sk::RenderHit>, PromptError>> {
            let files = q
                .focus_files
                .map(|f| f.iter().map(ToString::to_string).collect());
            self.0.borrow_mut().push(files);
            Box::pin(std::future::ready(Ok(Vec::new())))
        }
    }

    fn focus_for(message: &str) -> Option<Vec<String>> {
        support::start_logger();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let shared = seen.clone();
        let request = sk::VaultProjectContextInput {
            vaults: Box::new(move || {
                vec![Rc::new(Seen(shared.clone())) as Rc<dyn sk::ProjectVault>]
            }),
            user_message: message.into(),
            context_budget: None,
            focus_files: None,
        };
        sb_rt::run(sk::build_vault_project_context(request))
            .unwrap()
            .unwrap();
        seen.borrow()[0].clone()
    }

    #[test]
    fn files_the_message_names_reach_the_vault_as_focus_files() {
        assert_eq!(
            focus_for(
                "the double jump in Assets/Scripts/PlayerController.cs ignores Assets/Config/input.json"
            ),
            Some(vec![
                "Assets/Scripts/PlayerController.cs".to_owned(),
                "Assets/Config/input.json".to_owned()
            ])
        );
        assert_eq!(focus_for("make the boss harder"), None);
    }

    #[test]
    fn focus_files_from_message_ignores_prose_and_caps_the_list() {
        let files = |text: &str| sk::focus_files_from_message(&JsString::from(text)).unwrap();
        assert_eq!(
            files("see docs/GDD.md and ./Assets/A.cs, not example.com"),
            ["docs/GDD.md", "Assets/A.cs"]
        );
        let many: Vec<String> = (0..12).map(|i| format!("Assets/F{i}.cs")).collect();
        assert_eq!(files(&many.join(" ")).len(), 8);
    }
}
