//! `strada-conformance.test.ts`, `conformance-disabled.test.ts`,
//! `conformance-workspace-path.test.ts`, `conformance-spec-scope-wording.test.ts`,
//! `module-completeness.test.ts`, `duplicate-assembly.test.ts` and
//! `module-assembly-tests.test.ts` (all of `agents/autonomy/`).

#![allow(clippy::unwrap_used)]

mod conformance_common;

mod strada_conformance {
    use crate::conformance_common::*;

    fn project_deps() -> StradaDepsStatus {
        StradaDepsStatus {
            core_path: Some("/tmp/project/Packages/Strada.Core".into()),
            modules_path: Some("/tmp/project/Packages/Strada.Modules".into()),
            mcp_path: Some("/tmp/project/Packages/Strada.MCP".to_owned()),
            ..deps()
        }
    }

    fn core_only(core_path: &str) -> StradaDepsStatus {
        StradaDepsStatus {
            core_installed: true,
            core_path: Some(core_path.into()),
            ..StradaDepsStatus::default()
        }
    }

    fn new(deps: StradaDepsStatus) -> StradaConformanceGuard {
        StradaConformanceGuard::new(Some(deps), ConformanceGuardOptions::default())
    }

    fn needs(guard: &StradaConformanceGuard) -> bool {
        guard.needs_conformance_review()
    }

    #[test]
    fn does_not_trigger_conformance_review_for_generic_system_wording_alone() {
        let guard = new(project_deps());
        guard.track_prompt("Improve the system prompt and tidy the chat flow.");
        assert!(!needs(&guard));
    }

    #[test]
    fn does_not_block_pure_strada_analysis_prompts_without_framework_code_changes() {
        let guard = new(project_deps());
        guard.track_prompt("Analyze whether Strada.Core review should block completion.");
        assert!(!needs(&guard));
    }

    #[test]
    fn requires_a_successful_authoritative_source_check_before_clearing_framework_code_changes() {
        let guard = new(project_deps());

        wrote(
            &guard,
            "/tmp/project/Packages/Strada.Core/Runtime/FooSystem.cs",
        );
        assert!(needs(&guard));

        let readme = path_input("/tmp/project/Packages/Strada.Core/README.md");
        track_out(&guard, "file_read", &readme, true, "");
        assert!(needs(&guard));

        call(&guard, "file_read", &readme);
        assert!(!needs(&guard));
    }

    #[test]
    fn inspects_successful_nested_batch_operations_for_conformance_evidence() {
        let guard = new(project_deps());
        let parsed = sb_js::json::parse(
            r#"{"operations":[
                {"tool":"file_write","input":{"path":"Assets/Gameplay/CombatSystem.cs"}},
                {"tool":"file_read","input":{"path":"/tmp/project/Packages/Strada.Modules/README.md"}}
            ]}"#,
        )
        .unwrap();
        let Value::Object(input) = &parsed else {
            panic!("not an object")
        };

        track_out(
            &guard,
            "batch_execute",
            input,
            false,
            r#"{"results":[{"tool":"file_write","success":true,"content":"written"},{"tool":"file_read","success":true,"content":"docs"}]}"#,
        );

        assert!(!needs(&guard));
    }

    #[test]
    fn accepts_successful_strada_generators_as_built_in_conformance_aware_paths() {
        let guard = new(project_deps());
        guard.track_prompt("Create a Strada component for the new flow.");
        call(
            &guard,
            "strada_create_component",
            &obj([("name", "FlowComponent".into())]),
        );
        assert!(!needs(&guard));
    }

    #[test]
    fn returns_false_when_enabled_false_regardless_of_state() {
        let guard = StradaConformanceGuard::new(
            Some(core_only("Packages/strada.core")),
            ConformanceGuardOptions {
                enabled: Some(false),
                ..ConformanceGuardOptions::default()
            },
        );
        edited(&guard, "Packages/strada.core/Runtime/Foo.cs");
        assert!(!needs(&guard));
    }

    #[test]
    fn does_not_trigger_for_game_project_cs_files_when_framework_paths_only_is_default() {
        let guard = new(core_only("Packages/strada.core"));
        edited(&guard, "Assets/Game/LevelSolver.cs");
        assert!(!needs(&guard));
    }

    #[test]
    fn triggers_for_files_inside_strada_package_directory() {
        let guard = new(core_only("Packages/strada.core"));
        edited(&guard, "Packages/strada.core/Runtime/Component.cs");
        assert!(needs(&guard));
    }

    const SYSTEM: &str = "using Strada.Core.ECS;\nnamespace Game.Combat { public class DamageSystem : SystemBase {} }\n";
    const DAMAGE: &str = "Assets/Modules/Combat/DamageSystem.cs";

    fn installed() -> StradaDepsStatus {
        core_only("/tmp/project/Packages/Submodules/Strada.Core")
    }

    fn write_system(guard: &StradaConformanceGuard, path: &str, content: &str) {
        let input = obj([("path", path.into()), ("content", content.into())]);
        track_out(guard, "file_write", &input, false, "written");
    }

    #[test]
    fn asks_after_game_code_written_against_strada_core_until_a_framework_source_was_consulted() {
        let guard = new(installed());

        write_system(&guard, DAMAGE, SYSTEM);
        assert!(needs(&guard));

        let source = path_input("Packages/Submodules/Strada.Core/Runtime/ECS/SystemBase.cs");
        track_out(&guard, "file_read", &source, false, "...");
        assert!(!needs(&guard));
    }

    #[test]
    fn an_edit_counts_by_the_file_it_leaves_not_only_by_the_text_it_inserted() {
        let root = root();
        write(&root, DAMAGE, SYSTEM);
        let guard = StradaConformanceGuard::new(
            Some(installed()),
            ConformanceGuardOptions {
                project_path: Some(root.path()),
                ..ConformanceGuardOptions::default()
            },
        );

        let input = obj([
            ("path", DAMAGE.into()),
            ("old_string", "{}".into()),
            ("new_string", "{ int damage; }".into()),
        ]);
        track_out(&guard, "file_edit", &input, false, "edited");
        assert!(needs(&guard));
    }

    fn search(guard: &StradaConformanceGuard, input: &Object, output: &str) {
        track_out(guard, "vault_search", input, false, output);
    }

    #[test]
    fn the_framework_vault_the_prompt_points_at_counts_as_consulting_the_source() {
        let by_name = new(installed());
        write_system(&by_name, DAMAGE, SYSTEM);
        let input = obj([
            ("query", "SystemBase OnUpdate".into()),
            ("vaultId", "Strada.Core".into()),
        ]);
        search(&by_name, &input, "vault_search: 1 hit(s)");
        assert!(!needs(&by_name));

        // The project's own vault, answering from the vendored package.
        let by_hit = new(installed());
        write_system(&by_hit, DAMAGE, SYSTEM);
        search(
            &by_hit,
            &obj([("query", "SystemBase OnUpdate".into())]),
            "vault_search: 1 hit(s), ~40 tok, searched=[unity:ab12]\n\n--- [1] Packages/Submodules/Strada.Core/Runtime/ECS/SystemBase.cs:1-20 (vault=unity:ab12 source=fts score=0.5000) ---\npublic abstract class SystemBase {}",
        );
        assert!(!needs(&by_hit));
    }

    #[test]
    fn a_search_that_only_found_the_games_own_code_does_not_count_guard() {
        let guard = new(installed());
        write_system(&guard, DAMAGE, SYSTEM);
        search(
            &guard,
            &obj([("query", "DamageSystem".into())]),
            "vault_search: 1 hit(s), ~40 tok, searched=[unity:ab12]\n\n--- [1] Assets/Modules/Combat/DamageSystem.cs:1-3 (vault=unity:ab12 source=fts score=0.5000) ---\nusing Strada.Core.ECS;",
        );
        assert!(needs(&guard));
    }

    #[test]
    fn game_code_that_does_not_use_the_framework_and_a_framework_write_that_was_refused_do_not_ask_guard()
     {
        let guard = new(installed());
        write_system(
            &guard,
            "Assets/Scripts/Util/MathExt.cs",
            "namespace Game { static class MathExt {} }",
        );
        let input = obj([
            (
                "path",
                "Packages/Submodules/Strada.Core/Runtime/Patch.cs".into(),
            ),
            ("content", SYSTEM.into()),
        ]);
        track_out(
            &guard,
            "file_write",
            &input,
            true,
            "Error: framework package",
        );
        assert!(!needs(&guard));
    }
}

mod conformance_disabled {
    use crate::conformance_common::*;

    /// A module with no ModuleConfig or .asmdef, an overlong untouched file and no scene.
    fn guard_after_edit(enabled: bool) -> (TempDir, StradaConformanceGuard) {
        let root = root();
        let scripts = "Assets/Modules/Combat/Scripts";
        let service = write(
            &root,
            &format!("{scripts}/CombatService.cs"),
            "public class CombatService { }\n",
        );
        write(
            &root,
            &format!("{scripts}/Legacy.cs"),
            "// legacy\n".repeat(261),
        );
        let guard = StradaConformanceGuard::new(
            Some(StradaDepsStatus {
                modules_installed: false,
                modules_path: None,
                ..deps()
            }),
            ConformanceGuardOptions {
                enabled: Some(enabled),
                ..options(&root)
            },
        );
        edited(&guard, &service);
        // A play-mode run with no captured frame opens NOTHING DRAWN as well.
        call(
            &guard,
            "unity_playmode_verify",
            &obj([("projectPath", root.path().into())]),
        );
        (root, guard)
    }

    #[test]
    fn guard_the_same_edit_with_the_guard_on_does_raise_gates() {
        let (_root, guard) = guard_after_edit(true);
        has(&prompt(&guard), "[STRADA MODULE INCOMPLETE]");
        assert!(!unmet(&guard).is_empty());
    }

    #[test]
    fn raises_no_gate_on_any_call() {
        let (_root, guard) = guard_after_edit(false);
        for _ in 0..5 {
            assert_eq!(ask(&guard), None);
        }
    }

    #[test]
    fn claims_no_unmet_delivery_condition() {
        let (_root, guard) = guard_after_edit(false);
        assert_eq!(unmet(&guard), Vec::<String>::new());
    }
}

mod conformance_workspace_path {
    use sb_verify::agents::autonomy::strada_conformance::conformance_project_path;

    #[test]
    fn reads_the_lease_when_the_run_has_one_because_that_is_where_the_writes_go() {
        assert_eq!(
            conformance_project_path(Some("/tmp/strada-workspaces/task_1"), Some("/project")),
            Some("/tmp/strada-workspaces/task_1")
        );
    }

    #[test]
    fn reads_the_project_when_there_is_no_lease() {
        assert_eq!(
            conformance_project_path(None, Some("/project")),
            Some("/project")
        );
    }

    #[test]
    fn has_nothing_to_read_when_neither_is_known() {
        assert_eq!(conformance_project_path(None, None), None);
    }
}

mod conformance_spec_scope_wording {
    use sb_verify::agents::autonomy::run_design_doc::RunDesignDoc;

    use crate::conformance_common::*;

    const GDD: &str = "
## Pottery shelf

| Opens at | Ware |
|----------|------|
| Kiln 23 | Celadon Glaze |
| Kiln 47 | Raku Tongs |
| Kiln 71 | Slip Mould |
";

    fn spec_scope_text(design_doc: Option<RunDesignDoc>) -> Option<String> {
        let root = root();
        write(
            &root,
            "docs/GDD.md",
            format!("{GDD}\n# rest of a large document\n{}", "x".repeat(500)),
        );
        write(
            &root,
            "Assets/Modules/M/Scripts/RakuTongs.cs",
            "public class RakuTongs {}",
        );
        let guard = StradaConformanceGuard::new(
            None,
            ConformanceGuardOptions {
                design_doc,
                ..options(&root)
            },
        );
        guard.spec_scope_prompt_after_a_write()
    }

    fn campaign(path: Option<&str>) -> Option<RunDesignDoc> {
        Some(RunDesignDoc {
            text: Some(GDD.to_owned()),
            path: path.map(str::to_owned),
        })
    }

    #[test]
    fn names_the_missing_elements_and_adds_nothing_the_document_did_not_say() {
        assert_eq!(
            spec_scope_text(None).as_deref(),
            Some(
                "[STRADA SPEC SCOPE] The design document schedules 3 elements; 2 have no implementation in this project: \
                 Celadon Glaze (Kiln 23), Slip Mould (Kiln 71). \
                 The spec is the contract — a delivery that omits scheduled elements is partial, not done. \
                 Implement each as the design document specifies it — its rules and its interactions with the other \
                 elements — following the project's module pattern, and make it reachable in the shipped game."
            )
        );
    }

    #[test]
    fn names_the_campaigns_gdd_file_when_one_holds_the_document() {
        let text = spec_scope_text(campaign(Some("docs/PotteryBook.md"))).unwrap_or_default();
        has(&text, "Celadon Glaze (Kiln 23)");
        has(&text, "Implement each as docs/PotteryBook.md specifies it");
    }

    #[test]
    fn never_sends_a_text_only_campaigns_run_to_look_for_a_design_file_review_gdd_w10() {
        let text = spec_scope_text(campaign(None)).unwrap_or_default();
        has(&text, "Celadon Glaze (Kiln 23)");
        lacks(&text, "as the design document specifies it");
        has(
            &text,
            "campaign's GDD is not saved in the project, so no file holds it",
        );
        has(&text, "do not look for one");
    }
}

/// The deps of the module tests, which describe the project's disk themselves.
fn proj_deps(modules: bool) -> conformance_common::StradaDepsStatus {
    conformance_common::StradaDepsStatus {
        core_installed: true,
        core_path: Some("/proj/Packages/Submodules/Strada.Core".into()),
        modules_installed: modules,
        modules_path: modules.then(|| "/proj/Packages/Submodules/Strada.Modules".into()),
        ..conformance_common::StradaDepsStatus::default()
    }
}

/// A guard whose view of a module's .asmdef files is whatever the test says, after one write.
/// The working directory, whose drive `path.resolve` gives a rooted path on Windows.
fn cwd() -> String {
    std::env::current_dir()
        .expect("a working directory")
        .to_string_lossy()
        .into_owned()
}

fn guard_seeing_asmdefs(
    name: &str,
    written: &str,
    asmdefs: &[&str],
) -> conformance_common::StradaConformanceGuard {
    use std::rc::Rc;

    use conformance_common::*;

    // As the guard names it: `path.resolve`, which on Windows gives a drive and `\\`.
    let module_dir = sb_js::path::resolve(&[&format!("/proj/Assets/Modules/{name}")], cwd);
    let listing = vec![format!("{name}ModuleConfig.cs"), format!("{name}.asmdef")];
    let asmdefs: Vec<String> = asmdefs.iter().map(|a| (*a).to_owned()).collect();
    let guard = StradaConformanceGuard::new(
        Some(proj_deps(false)),
        ConformanceGuardOptions {
            project_path: Some("/proj".to_owned()),
            list_dir: Some(Rc::new(move |_: &str| listing.clone())),
            list_asmdefs: Some(Rc::new(move |dir: &str| {
                if dir == module_dir {
                    asmdefs.clone()
                } else {
                    Vec::new()
                }
            })),
            ..ConformanceGuardOptions::default()
        },
    );
    let input = obj([("path", written.into()), ("content", "class X {}".into())]);
    track_out(&guard, "file_write", &input, false, "written");
    guard
}

mod duplicate_assembly {
    use crate::conformance_common::*;

    fn guard_seeing(asmdefs: &[&str]) -> StradaConformanceGuard {
        crate::guard_seeing_asmdefs(
            "Orchard",
            "Assets/Modules/Orchard/Tests/PruningTests.cs",
            asmdefs,
        )
    }

    #[test]
    fn reports_both_locations_of_the_clashing_name() {
        let guard = guard_seeing(&[
            "Orchard.asmdef",
            "Tests/YourGame.Orchard.Tests.asmdef",
            "Tests/Runtime/YourGame.Orchard.Tests.asmdef",
            "Tests/Editor/YourGame.Orchard.Editor.Tests.asmdef",
        ]);
        let prompt = prompt(&guard);
        has(&prompt, "STRADA DUPLICATE ASSEMBLY");
        has(&prompt, "YourGame.Orchard.Tests");
        has(&prompt, "Tests/YourGame.Orchard.Tests.asmdef");
        has(&prompt, "Tests/Runtime/YourGame.Orchard.Tests.asmdef");
    }

    #[test]
    fn takes_precedence_over_the_test_coverage_advice() {
        let guard = guard_seeing(&[
            "Domain/YourGame.Orchard.Domain.asmdef",
            "Tests/YourGame.Orchard.Tests.asmdef",
            "Tests/Runtime/YourGame.Orchard.Tests.asmdef",
        ]);
        let prompt = prompt(&guard);
        has(&prompt, "STRADA DUPLICATE ASSEMBLY");
        lacks(&prompt, "STRADA MODULE TESTS MISSING");
    }

    #[test]
    fn stays_quiet_when_every_assembly_name_is_distinct() {
        let guard = guard_seeing(&[
            "Orchard.asmdef",
            "Tests/Runtime/Orchard.Tests.asmdef",
            "Tests/Editor/Orchard.Editor.Tests.asmdef",
        ]);
        assert_eq!(ask(&guard), None);
    }

    #[test]
    fn does_not_confuse_same_named_files_in_different_modules() {
        let guard = guard_seeing(&["Orchard.asmdef", "Tests/Runtime/Orchard.Tests.asmdef"]);
        assert_eq!(ask(&guard), None);
    }
}

mod module_assembly_tests {
    use crate::conformance_common::*;

    fn guard_seeing(asmdefs: &[&str]) -> StradaConformanceGuard {
        crate::guard_seeing_asmdefs(
            "Nursery",
            "Assets/Modules/Nursery/Sowing/Seedbed.cs",
            asmdefs,
        )
    }

    #[test]
    fn names_every_assembly_that_nothing_tests() {
        let guard = guard_seeing(&[
            "Sowing/Hothouse.Nursery.Sowing.asmdef",
            "Potting/Hothouse.Nursery.Potting.asmdef",
            "Misting/Hothouse.Nursery.Misting.asmdef",
            "Tests/Runtime/Hothouse.Nursery.Tests.asmdef",
            "Tests/Editor/Hothouse.Nursery.Editor.Tests.asmdef",
        ]);
        let prompt = prompt(&guard);
        has(&prompt, "STRADA MODULE TESTS MISSING");
        let lower = prompt.to_lowercase();
        has(&lower, "one .asmdef per folder");
        has(&lower, "its own directory");
        for layer in ["Sowing", "Potting", "Misting"] {
            has(&prompt, &format!("Hothouse.Nursery.{layer}"));
        }
    }

    #[test]
    fn stays_quiet_when_each_assembly_has_its_own_tests() {
        let guard = guard_seeing(&[
            "Sowing/Hothouse.Nursery.Sowing.asmdef",
            "Sowing/Tests/Runtime/Hothouse.Nursery.Sowing.Tests.asmdef",
            "Potting/Hothouse.Nursery.Potting.asmdef",
            "Potting/Tests/Runtime/Hothouse.Nursery.Potting.Tests.asmdef",
        ]);
        assert_eq!(ask(&guard), None);
    }

    #[test]
    fn accepts_an_edit_mode_only_test_assembly() {
        let guard = guard_seeing(&[
            "Misting/Hothouse.Nursery.Misting.asmdef",
            "Misting/Tests/Editor/Hothouse.Nursery.Misting.Editor.Tests.asmdef",
        ]);
        assert_eq!(ask(&guard), None);
    }

    #[test]
    fn is_satisfied_by_the_modules_own_test_pair_when_there_is_one_assembly() {
        let guard = guard_seeing(&[
            "Nursery.asmdef",
            "Tests/Runtime/Nursery.Tests.asmdef",
            "Tests/Editor/Nursery.Editor.Tests.asmdef",
        ]);
        assert_eq!(ask(&guard), None);
    }

    #[test]
    fn says_nothing_about_a_module_with_no_assemblies_yet() {
        assert_eq!(ask(&guard_seeing(&[])), None);
    }
}

mod module_completeness {
    use std::collections::HashMap;
    use std::rc::Rc;

    use crate::conformance_common::*;

    const TANNERY: &str = "/proj/Assets/Modules/TanneryModule";
    const HARVEST: &str = "Assets/Modules/TanneryModule/Scripts/Services/HarvestService.cs";

    /// A guard whose disk view is whatever the test says it is.
    fn guard_seeing(files: &[(&str, &[&str])]) -> StradaConformanceGuard {
        let files: HashMap<String, Vec<String>> = files
            .iter()
            .map(|(dir, names)| {
                let names = names.iter().map(|n| (*n).to_owned()).collect();
                (sb_js::path::resolve(&[dir], crate::cwd), names)
            })
            .collect();
        StradaConformanceGuard::new(
            Some(crate::proj_deps(true)),
            ConformanceGuardOptions {
                project_path: Some("/proj".to_owned()),
                list_dir: Some(Rc::new(move |dir: &str| {
                    files.get(dir).cloned().unwrap_or_default()
                })),
                ..ConformanceGuardOptions::default()
            },
        )
    }

    fn write_cs(guard: &StradaConformanceGuard, path: &str) {
        let input = obj([("path", path.into()), ("content", "class X {}".into())]);
        track_out(guard, "file_write", &input, false, "written");
    }

    #[test]
    fn flags_a_module_written_with_neither_module_config_nor_asmdef() {
        let guard = guard_seeing(&[(TANNERY, &["HarvestService.cs", "FruitTint.cs"])]);
        write_cs(&guard, HARVEST);

        let prompt = prompt(&guard);
        has(&prompt, "STRADA MODULE INCOMPLETE");
        has(&prompt, "ModuleConfig.cs");
        has(&prompt, ".asmdef");
        has(&prompt, "Assets/Modules/TanneryModule");
    }

    #[test]
    fn names_only_what_is_actually_missing() {
        let guard = guard_seeing(&[(
            TANNERY,
            &["TanneryModuleModuleConfig.cs", "HarvestService.cs"],
        )]);
        write_cs(&guard, HARVEST);

        let prompt = prompt(&guard);
        has(&prompt, ".asmdef");
        lacks(&prompt, "missing a *ModuleConfig.cs and");
    }

    #[test]
    fn stays_quiet_for_a_complete_module() {
        let guard = guard_seeing(&[(
            TANNERY,
            &[
                "TanneryModuleModuleConfig.cs",
                "TanneryModule.asmdef",
                "HarvestService.cs",
            ],
        )]);
        write_cs(&guard, HARVEST);
        assert_eq!(ask(&guard), None);
    }

    #[test]
    fn ignores_writes_outside_a_module_directory() {
        let guard = guard_seeing(&[]);
        write_cs(&guard, "Assets/Scripts/GameBootstrap.cs");
        assert_eq!(ask(&guard), None);
    }

    #[test]
    fn ignores_non_compilable_writes() {
        let guard = guard_seeing(&[(TANNERY, &[])]);
        let input = path_input("Assets/Modules/TanneryModule/README.md");
        track_out(&guard, "file_write", &input, false, "ok");
        assert_eq!(ask(&guard), None);
    }

    #[test]
    fn ignores_a_failed_write() {
        let guard = guard_seeing(&[(TANNERY, &[])]);
        let input = path_input("Assets/Modules/TanneryModule/Scripts/A.cs");
        track_out(
            &guard,
            "file_write",
            &input,
            true,
            "Error: Path is outside allowed paths",
        );
        assert_eq!(ask(&guard), None);
    }

    #[test]
    fn stays_quiet_without_a_project_path() {
        let guard = StradaConformanceGuard::new(
            Some(crate::proj_deps(true)),
            ConformanceGuardOptions::default(),
        );
        write_cs(&guard, HARVEST);
        assert_eq!(ask(&guard), None);
    }

    #[test]
    fn finds_a_module_config_wherever_strada_create_module_finds_one() {
        let root = root();
        let quarry = "Assets/Modules/QuarryModule";
        mkdir(&root, &format!("{quarry}/Scripts/Config/Quarry"));
        write(&root, &format!("{quarry}/Quarry.asmdef"), "{}");
        let build = || {
            let guard = StradaConformanceGuard::new(
                Some(crate::proj_deps(true)),
                ConformanceGuardOptions {
                    project_path: Some(root.path()),
                    ..ConformanceGuardOptions::default()
                },
            );
            write_cs(&guard, &format!("{quarry}/Scripts/Systems/QuarrySystem.cs"));
            prompt(&guard)
        };

        // Control: without the config, this same disk view does trip the gate.
        has(&build(), "STRADA MODULE INCOMPLETE");

        write(
            &root,
            &format!("{quarry}/Scripts/Config/Quarry/QuarryModuleConfig.cs"),
            "class QuarryModuleConfig {}",
        );
        lacks(&build(), "STRADA MODULE INCOMPLETE");
    }

    #[test]
    fn reports_every_incomplete_module_it_touched() {
        let guard = guard_seeing(&[
            (TANNERY, &["A.cs"]),
            ("/proj/Assets/Modules/ArchiveModule", &["B.cs"]),
        ]);
        write_cs(&guard, "Assets/Modules/TanneryModule/Scripts/A.cs");
        write_cs(&guard, "Assets/Modules/ArchiveModule/Scripts/B.cs");

        let prompt = prompt(&guard);
        has(&prompt, "TanneryModule");
        has(&prompt, "ArchiveModule");
    }
}
