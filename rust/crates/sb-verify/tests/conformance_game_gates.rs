//! `conformance-scene-gate.test.ts`, `conformance-view-gate.test.ts`,
//! `gate-names-the-spec.test.ts`, `gate-blind-spots.test.ts`,
//! `gate-false-accusations.test.ts`, `empty-test-assembly.test.ts`, `never-run-gate.test.ts`,
//! `source-length.test.ts` and `gate-scope-and-budget.test.ts` (all of `agents/autonomy/`).

#![allow(clippy::unwrap_used)]

mod conformance_common;

mod conformance_scene_gate {
    use crate::conformance_common::*;

    const GATE: &str = "[STRADA GAME NOT ASSEMBLED]";

    /// A module that satisfies every *code-shaped* rule: config class + asmdef.
    fn project_with_module() -> (TempDir, String) {
        let root = root();
        let scripts = "Assets/Modules/ApiaryModule/Scripts";
        let config = write(
            &root,
            &format!("{scripts}/ApiaryModuleConfig.cs"),
            "public class ApiaryModuleConfig : ModuleConfig {}",
        );
        write(
            &root,
            &format!("{scripts}/Apiary.asmdef"),
            r#"{"name":"Apiary"}"#,
        );
        (root, config)
    }

    /// Adds what makes it run: the config asset, and a scene wired to it.
    fn assemble(root: &TempDir) {
        write(
            root,
            "Assets/Modules/ApiaryModule/ApiaryModuleConfig.asset",
            "%YAML 1.1",
        );
        scene(root, "Main", GAME_CONFIG_SCENE);
    }

    #[test]
    fn is_blocked_naming_the_missing_scene_and_the_missing_asset() {
        let (root, config) = project_with_module();
        let guard = guard_for(&root);
        wrote(&guard, &config);

        let prompt = prompt(&guard);
        has(&prompt, GATE);
        has(&prompt, "library, not a game");
        has(
            &prompt,
            "ApiaryModuleConfig.cs has no ApiaryModuleConfig.asset",
        );
        has(&prompt, "unity_scene_build");
    }

    #[test]
    fn clears_once_a_scene_holds_a_bootstrapper_pointing_at_the_config_asset() {
        let (root, config) = project_with_module();
        assemble(&root);
        let guard = guard_for(&root);
        wrote(&guard, &config);
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn still_blocks_when_the_scene_exists_but_the_reference_is_null() {
        let (root, config) = project_with_module();
        assemble(&root);
        scene(&root, "Main", "  _gameConfig: {fileID: 0}");
        let guard = guard_for(&root);
        wrote(&guard, &config);
        has(&prompt(&guard), "{fileID: 0}");
    }

    #[test]
    fn says_nothing_about_scenes_when_the_run_only_read() {
        let (root, config) = project_with_module();
        let guard = guard_for(&root);
        read(&guard, &config);
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn says_nothing_when_the_guard_is_disabled() {
        let (root, config) = project_with_module();
        let guard = guard_with(ConformanceGuardOptions {
            enabled: Some(false),
            ..options(&root)
        });
        wrote(&guard, &config);
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn says_nothing_when_there_is_no_project_path_to_read() {
        let (_root, config) = project_with_module();
        let guard = guard_with(ConformanceGuardOptions {
            enabled: Some(true),
            ..ConformanceGuardOptions::default()
        });
        wrote(&guard, &config);
        lacks(&prompt(&guard), GATE);
    }
}

mod conformance_view_gate {
    use crate::conformance_common::*;

    const SCRIPTS: &str = "Assets/Modules/ApiaryModule/Scripts";
    const NOTHING_RENDERS: &str = "[STRADA NOTHING RENDERS]";

    /// An assembled game: module, config asset, wired scene — and prefabs.
    fn assembled_project() -> (TempDir, String) {
        let root = root();
        let config = module(&root, "Apiary", "Apiary");
        write(
            &root,
            &format!("{SCRIPTS}/HiveService.cs"),
            "public class HiveService : IHiveService {}",
        );
        write(
            &root,
            "Assets/Modules/ApiaryModule/Prefabs/Smoker.prefab",
            "GameObject:",
        );
        // With a Camera: the cameraless case is tested on its own below.
        scene(
            &root,
            "Main",
            "Camera:\n  m_Enabled: 1\n  _gameConfig: {fileID: 11400000, guid: abc}",
        );
        (root, config)
    }

    fn cameraless(root: &TempDir) {
        scene(
            root,
            "Main",
            "GameObject:\n  _gameConfig: {fileID: 11400000, guid: abc}",
        );
    }

    #[test]
    fn is_blocked_counting_the_prefabs_nothing_can_drive() {
        let (root, config) = assembled_project();
        let guard = guard_for(&root);
        wrote(&guard, &config);

        let prompt = prompt(&guard);
        has(&prompt, NOTHING_RENDERS);
        has(&prompt, "1 prefab(s)");
        has(&prompt, "EntityView");
        has(&prompt, "MediatorRegistry");
        has(&prompt, "deliberately NOT");
    }

    #[test]
    fn comes_before_the_reimplementation_gate_and_names_it() {
        let (root, config) = assembled_project();
        let lines: Vec<String> = (0..8)
            .map(|i| format!("public event Action E{i};"))
            .collect();
        let events = write(&root, &format!("{SCRIPTS}/Events.cs"), lines.join("\n"));
        let guard = guard_for(&root);
        wrote(&guard, &config);
        // The reimplementation rule counts what THIS run wrote (AUT-4).
        wrote(&guard, &events);

        let prompt = prompt(&guard);
        has(&prompt, NOTHING_RENDERS);
        has(&prompt, "Also still true");
        has(&prompt, "reimplements subsystems");
        has(&prompt, "not fixed by adding views");
    }

    #[test]
    fn clears_once_something_derives_from_mono_behaviour() {
        let (root, config) = assembled_project();
        write(
            &root,
            &format!("{SCRIPTS}/SmokerView.cs"),
            "public class SmokerView : MonoBehaviour {}",
        );
        let guard = guard_for(&root);
        wrote(&guard, &config);
        lacks(&prompt(&guard), NOTHING_RENDERS);
    }

    #[test]
    fn says_nothing_to_a_run_that_wrote_no_project_code() {
        let (root, _config) = assembled_project();
        lacks(&prompt(&guard_for(&root)), NOTHING_RENDERS);
    }

    #[test]
    fn puts_a_missing_camera_ahead_of_the_missing_views() {
        let (root, config) = assembled_project();
        cameraless(&root);
        let guard = guard_for(&root);
        wrote(&guard, &config);

        let prompt = prompt(&guard);
        has(&prompt, "[STRADA NO CAMERA]");
        has(&prompt, "Main.unity");
        has(&prompt, "unity_scene_build");
    }

    #[test]
    fn says_a_cameraless_scene_draws_nothing_without_claiming_the_prefabs_carry_renderers() {
        let (root, config) = assembled_project();
        cameraless(&root);
        let guard = guard_for(&root);
        wrote(&guard, &config);

        let prompt = prompt(&guard);
        has(&prompt, "[STRADA NO CAMERA]");
        has(&prompt, "not the prefabs, whatever they carry");
        // /prefab[\s\S]{0,40}carries a renderer/i
        let lower = prompt.to_lowercase();
        for (at, _) in lower.match_indices("carries a renderer") {
            let mut before: Vec<char> = lower.get(..at).unwrap().chars().rev().take(46).collect();
            before.reverse();
            lacks(&before.into_iter().collect::<String>(), "prefab");
        }
    }
}

mod gate_names_the_spec {
    use crate::conformance_common::*;

    fn library_prompt() -> String {
        let root = root();
        let scripts = "Assets/Modules/ApiaryModule/Scripts";
        let config = write(
            &root,
            &format!("{scripts}/ApiaryModuleConfig.cs"),
            "public class ApiaryModuleConfig : ModuleConfig {}",
        );
        write(
            &root,
            &format!("{scripts}/Game.Apiary.asmdef"),
            r#"{"name":"Game.Apiary"}"#,
        );
        let guard = StradaConformanceGuard::new(
            Some(StradaDepsStatus {
                modules_installed: false,
                modules_path: None,
                ..deps()
            }),
            options(&root),
        );
        wrote(&guard, &config);
        prompt(&guard)
    }

    #[test]
    fn names_the_tool() {
        let prompt = library_prompt();
        has(&prompt, "[STRADA GAME NOT ASSEMBLED]");
        has(&prompt, "unity_scene_build");
    }

    #[test]
    fn names_the_three_pieces_a_spec_needs_since_naming_the_tool_was_not_enough() {
        let prompt = library_prompt();
        has(&prompt, "GameBootstrapperConfig");
        has(&prompt, "GameBootstrapper component");
        has(&prompt, "_gameConfig");
    }

    #[test]
    fn says_where_a_runtime_spawned_object_goes() {
        let prompt = library_prompt();
        has(&prompt, "prefabPath");
        has(&prompt, "keepInScene");
    }
}

mod gate_blind_spots {
    use crate::conformance_common::*;

    fn project() -> TempDir {
        let root = root();
        mkdir(&root, "Assets");
        root
    }

    #[test]
    fn is_still_held_to_producing_a_game() {
        let root = project();
        let config = write(
            &root,
            "Assets/Scripts/Quarry/QuarryModuleConfig.cs",
            "public class QuarryModuleConfig : ModuleConfig {}",
        );
        write(
            &root,
            "Assets/Scripts/Quarry/Game.Quarry.asmdef",
            r#"{"name":"Game.Quarry"}"#,
        );
        let guard = guard_for(&root);
        wrote(&guard, &config);
        has(&prompt(&guard), "[STRADA GAME NOT ASSEMBLED]");
    }

    #[test]
    fn says_nothing_for_a_run_that_wrote_no_project_code() {
        let root = project();
        let guard = guard_for(&root);
        wrote(&guard, &root.join("notes.md"));
        lacks(&prompt(&guard), "[STRADA GAME NOT ASSEMBLED]");
    }

    /// Two modules, each writing a config class beside one `.asmdef`.
    fn two_modules(a: (&str, &str), b: (&str, &str)) -> String {
        let root = project();
        let configs: Vec<String> = [("AModule", a), ("BModule", b)]
            .iter()
            .map(|(module, (file, name))| {
                let scripts = format!("Assets/Modules/{module}/Scripts");
                let config = write(
                    &root,
                    &format!("{scripts}/{module}Config.cs"),
                    format!("public class {module}Config : ModuleConfig {{}}"),
                );
                write(
                    &root,
                    &format!("{scripts}/{file}"),
                    format!("{{\"name\":\"{name}\"}}"),
                );
                config
            })
            .collect();
        let guard = guard_for(&root);
        for config in &configs {
            wrote(&guard, config);
        }
        prompt(&guard)
    }

    #[test]
    fn sees_two_modules_declaring_the_same_assembly_name() {
        let prompt = two_modules(("A.asmdef", "Game.Shared"), ("B.asmdef", "Game.Shared"));
        has(&prompt, "[STRADA DUPLICATE ASSEMBLY]");
        has(&prompt, "Game.Shared");
    }

    #[test]
    fn does_not_call_two_differently_named_assemblies_a_duplicate() {
        let prompt = two_modules(
            ("Tests.asmdef", "Game.A.Tests"),
            ("Tests.asmdef", "Game.B.Tests"),
        );
        lacks(&prompt, "[STRADA DUPLICATE ASSEMBLY]");
    }

    const QUARRY_TESTS: &str = "Assets/Modules/QuarryModule/Tests/Runtime";

    fn quarry() -> (TempDir, String) {
        let root = project();
        let config = module(&root, "Quarry", "Game.Quarry");
        scene(&root, "Main", GAME_CONFIG_SCENE);
        write(
            &root,
            &format!("{QUARRY_TESTS}/Game.Quarry.Tests.asmdef"),
            r#"{"name":"Game.Quarry.Tests"}"#,
        );
        (root, config)
    }

    #[test]
    fn does_not_credit_an_empty_test_assembly_with_a_nested_ones_tests() {
        // The outer test assembly holds no test of its own...
        let (root, config) = quarry();
        // ...and the only [Test] belongs to a nested assembly.
        write(
            &root,
            &format!("{QUARRY_TESTS}/Domain/Game.Quarry.Domain.Tests.asmdef"),
            r#"{"name":"Game.Quarry.Domain.Tests"}"#,
        );
        write(
            &root,
            &format!("{QUARRY_TESTS}/Domain/DomainTests.cs"),
            "public class D { [Test] public void A() { } }",
        );
        let guard = guard_for(&root);
        wrote(&guard, &config);

        let prompt = prompt(&guard);
        has(&prompt, "[STRADA TEST ASSEMBLY EMPTY]");
        has(&prompt, "Game.Quarry.Tests");
    }

    #[test]
    fn still_accepts_an_assembly_whose_own_folder_holds_the_test() {
        let (root, config) = quarry();
        write(
            &root,
            &format!("{QUARRY_TESTS}/QuarryTests.cs"),
            "public class B { [Test] public void A() { } }",
        );
        let guard = guard_for(&root);
        wrote(&guard, &config);
        lacks(&prompt(&guard), "[STRADA TEST ASSEMBLY EMPTY]");
    }
}

mod gate_false_accusations {
    use crate::conformance_common::*;

    const QUARRY: &str = "Assets/Modules/QuarryModule";
    const NOT_ASSEMBLED: &str = "[STRADA GAME NOT ASSEMBLED]";

    fn project() -> TempDir {
        let root = root();
        mkdir(&root, "Assets");
        root
    }

    /// A module built the way the generator builds one, fully assembled.
    fn assembled_module() -> (TempDir, String) {
        let root = project();
        let config = module(&root, "Quarry", "Game.Modules.Quarry");
        test_assembly(
            &root,
            "Quarry",
            "Game.Modules.Quarry.Tests",
            "QuarryTests.cs",
            "public class T { [Test] public void A() { } }",
        );
        scene(&root, "Main", GAME_CONFIG_SCENE);
        (root, config)
    }

    #[test]
    fn is_not_reported_as_incomplete() {
        let (root, config) = assembled_module();
        let guard = guard_for(&root);

        call(&guard, "file_delete", &path_input(&config));
        std::fs::remove_dir_all(root.join(QUARRY)).unwrap();

        lacks(&prompt(&guard), "[STRADA MODULE INCOMPLETE]");
    }

    #[test]
    fn still_reports_a_module_that_exists_and_is_genuinely_incomplete() {
        let root = project();
        let orphan = write(
            &root,
            "Assets/Modules/HalfModule/Scripts/Something.cs",
            "public class Something {}",
        );
        let guard = guard_for(&root);
        wrote(&guard, &orphan);
        has(&prompt(&guard), "[STRADA MODULE INCOMPLETE]");
    }

    #[test]
    fn ignores_a_test_double_under_tests() {
        let (root, config) = assembled_module();
        write(
            &root,
            &format!("{QUARRY}/Tests/Runtime/FakeModuleConfig.cs"),
            "public class FakeModuleConfig : ModuleConfig {}",
        );
        let guard = guard_for(&root);
        wrote(&guard, &config);
        lacks(&prompt(&guard), NOT_ASSEMBLED);
    }

    #[test]
    fn ignores_an_abstract_base_class() {
        let (root, config) = assembled_module();
        write(
            &root,
            &format!("{QUARRY}/Scripts/BaseModuleConfig.cs"),
            "public abstract class BaseModuleConfig : ModuleConfig {}",
        );
        let guard = guard_for(&root);
        wrote(&guard, &config);
        lacks(&prompt(&guard), NOT_ASSEMBLED);
    }

    #[test]
    fn still_demands_an_asset_for_a_real_module_config() {
        let (root, config) = assembled_module();
        std::fs::remove_file(root.join(&format!("{QUARRY}/QuarryModuleConfig.asset"))).unwrap();
        let guard = guard_for(&root);
        wrote(&guard, &config);
        has(
            &prompt(&guard),
            "QuarryModuleConfig.cs has no QuarryModuleConfig.asset",
        );
    }

    #[test]
    fn is_subject_to_the_same_rules_as_one_written_by_hand() {
        let root = project();
        write(
            &root,
            &format!("{QUARRY}/Scripts/QuarryModuleConfig.cs"),
            "public class QuarryModuleConfig : ModuleConfig {}",
        );
        write(
            &root,
            &format!("{QUARRY}/Scripts/Game.Modules.Quarry.asmdef"),
            r#"{"name":"Game.Modules.Quarry"}"#,
        );
        let guard = guard_for(&root);
        track_out(
            &guard,
            "strada_create_module",
            &obj([("name", "Quarry".into())]),
            false,
            "Created module Quarry:\n  Assets/Modules/QuarryModule/Scripts/QuarryModuleConfig.cs\n  Assets/Modules/QuarryModule/Scripts/Game.Modules.Quarry.asmdef",
        );
        // No scene, no config asset: the run produced a library.
        has(&prompt(&guard), NOT_ASSEMBLED);
    }

    #[test]
    fn says_nothing_when_the_generator_failed() {
        let root = project();
        let guard = guard_for(&root);
        track_out(
            &guard,
            "strada_create_module",
            &obj([("name", "Quarry".into())]),
            true,
            "Error: invalid name",
        );
        lacks(&prompt(&guard), NOT_ASSEMBLED);
    }
}

mod empty_test_assembly {
    use crate::conformance_common::*;

    const GATE: &str = "[STRADA TEST ASSEMBLY EMPTY]";

    /// A module wired so that only the emptiness rule can object.
    fn prompt_for(test_body: Option<&str>) -> Option<String> {
        let root = root();
        let config = module(&root, "Apiary", "Game.Modules.Apiary");
        let tests = "Assets/Modules/ApiaryModule/Tests/Runtime";
        write(
            &root,
            &format!("{tests}/Game.Modules.Apiary.Tests.asmdef"),
            r#"{"name":"Game.Modules.Apiary.Tests"}"#,
        );
        if let Some(body) = test_body {
            write(&root, &format!("{tests}/ApiaryTests.cs"), body);
        }
        scene(&root, "Apiary", GAME_CONFIG_SCENE);
        let guard = guard_for(&root);
        wrote(&guard, &config);
        ask(&guard)
    }

    #[test]
    fn is_caught_when_the_directory_holds_no_source_at_all() {
        let prompt = prompt_for(None).unwrap_or_default();
        has(&prompt, GATE);
        has(&prompt, "Game.Modules.Apiary.Tests");
    }

    #[test]
    fn is_caught_when_the_sources_declare_no_test() {
        let prompt = prompt_for(Some("public static class ApiaryHelpers { }"));
        has(&prompt.unwrap_or_default(), GATE);
    }

    #[test]
    fn stays_quiet_for_an_assembly_that_declares_a_test() {
        let prompt = prompt_for(Some(
            "public class ApiaryTests { [Test] public void Boots() { } }",
        ));
        lacks(&prompt.unwrap_or_default(), GATE);
    }

    #[test]
    fn accepts_a_unity_test_which_is_what_a_play_mode_check_declares() {
        let prompt = prompt_for(Some(
            "public class ApiaryTests { [UnityTest] public IEnumerator Boots() { yield return null; } }",
        ));
        lacks(&prompt.unwrap_or_default(), GATE);
    }

    #[test]
    fn accepts_a_parameterised_test() {
        let prompt = prompt_for(Some(
            "public class ApiaryTests { [TestCase(1)] public void Scores(int n) { } }",
        ));
        lacks(&prompt.unwrap_or_default(), GATE);
    }

    #[test]
    fn says_nothing_about_a_non_test_assembly_with_no_tests_in_it() {
        let prompt = prompt_for(Some(
            "public class ApiaryTests { [Test] public void A() { } }",
        ));
        lacks(&prompt.unwrap_or_default(), "Game.Modules.Apiary (");
    }
}

mod never_run_gate {
    use crate::conformance_common::*;

    const GATE: &str = "[STRADA GAME NEVER RUN]";

    /// A project that clears every earlier gate, so only this one can speak.
    fn assembled_project() -> (TempDir, String) {
        let root = root();
        let config = module(&root, "Quarry", "Game.Modules.Quarry");
        test_assembly(
            &root,
            "Quarry",
            "Game.Modules.Quarry.Tests",
            "QuarryTests.cs",
            "public class T { [Test] public void A() { } }",
        );
        scene(&root, "Main", GAME_CONFIG_SCENE);
        (root, config)
    }

    fn after_write() -> (TempDir, String, StradaConformanceGuard) {
        let (root, config) = assembled_project();
        let guard = guard_for(&root);
        wrote(&guard, &config);
        (root, config, guard)
    }

    fn verify(guard: &StradaConformanceGuard, root: &TempDir, is_error: bool) {
        let input = obj([("projectPath", root.path().into())]);
        track_out(guard, "unity_playmode_verify", &input, is_error, "");
    }

    #[test]
    fn is_blocked() {
        let (_root, _config, guard) = after_write();
        has(&prompt(&guard), GATE);
    }

    #[test]
    fn clears_once_play_mode_has_been_run() {
        let (root, _config, guard) = after_write();
        verify(&guard, &root, false);
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn clears_even_when_the_run_failed() {
        let (root, _config, guard) = after_write();
        verify(&guard, &root, true);
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn says_nothing_while_the_game_is_not_assembled_yet() {
        let (root, _config, guard) = after_write();
        scene(&root, "Main", "  _gameConfig: {fileID: 0}");
        let prompt = prompt(&guard);
        has(&prompt, "[STRADA GAME NOT ASSEMBLED]");
        lacks(&prompt, GATE);
    }

    #[test]
    fn says_nothing_when_the_run_wrote_no_module_code() {
        let (root, config) = assembled_project();
        let guard = guard_for(&root);
        read(&guard, &config);
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn gives_up_after_three_askings_instead_of_looping_forever() {
        let (_root, config, guard) = after_write();
        // A turn of real work between askings, which is what spends the budget.
        for _ in 0..3 {
            wrote(&guard, &config);
            has(&prompt(&guard), GATE);
        }
        wrote(&guard, &config);
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn says_on_the_last_asking_how_to_finish_honestly() {
        let (_root, config, guard) = after_write();
        for _ in 0..2 {
            wrote(&guard, &config);
            prompt(&guard);
        }
        wrote(&guard, &config);
        let last = prompt(&guard);
        has(&last, "assembled but unverified");
        has(&last, "submodule");
    }

    #[test]
    fn does_not_spend_an_asking_once_the_game_has_been_run() {
        let (root, _config, guard) = after_write();
        prompt(&guard);
        verify(&guard, &root, false);
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn does_not_spend_one_on_a_repeated_question_in_the_same_turn() {
        let (_root, config, guard) = after_write();
        for _ in 0..10 {
            prompt(&guard);
        }
        wrote(&guard, &config);
        has(&prompt(&guard), GATE);
    }
}

mod source_length {
    use sb_values::agents::context::strada_work_division::STRADA_WORK_DIVISION;

    use crate::conformance_common::*;

    const GATE: &str = "[STRADA FILE TOO LONG]";

    /// A fully assembled project, so only the length rule can object.
    fn prompt_for(source_lines: usize) -> String {
        let root = root();
        let config = module(&root, "Quarry", "Game.Quarry");
        let service = write(
            &root,
            "Assets/Modules/QuarryModule/Scripts/QuarryService.cs",
            "// x\n".repeat(source_lines),
        );
        test_assembly(
            &root,
            "Quarry",
            "Game.Quarry.Tests",
            "QuarryTests.cs",
            "public class T { [Test] public void A() { } }",
        );
        scene(&root, "Quarry", GAME_CONFIG_SCENE);
        let guard = StradaConformanceGuard::new(
            Some(StradaDepsStatus {
                modules_installed: false,
                modules_path: None,
                ..deps()
            }),
            options(&root),
        );
        wrote(&guard, &config);
        // The length rule judges the files this run wrote (AUT-4).
        wrote(&guard, &service);
        call(
            &guard,
            "unity_playmode_verify",
            &obj([("projectPath", root.path().into())]),
        );
        prompt(&guard)
    }

    #[test]
    fn is_named_with_its_length() {
        let prompt = prompt_for(400);
        has(&prompt, GATE);
        has(&prompt, "QuarryService.cs");
        has(&prompt, "401 lines");
    }

    #[test]
    fn is_told_where_the_framework_already_puts_that_work() {
        let prompt = prompt_for(400);
        has(&prompt, "signal and its handler per action");
        has(&prompt, "service");
        has(&prompt, STRADA_WORK_DIVISION);
    }

    #[test]
    fn says_nothing_about_a_file_within_the_limit() {
        lacks(&prompt_for(150), GATE);
    }

    #[test]
    fn says_nothing_at_the_boundary_itself() {
        lacks(&prompt_for(199), GATE);
    }
}

mod gate_scope_and_budget {
    use sb_verify::agents::autonomy::scene_wiring::assess_view_layer;

    use crate::conformance_common::*;

    const QUARRY: &str = "Assets/Modules/QuarryModule";
    const TOO_LONG: &str = "[STRADA FILE TOO LONG]";
    const INCOMPLETE: &str = "[STRADA MODULE INCOMPLETE]";

    /// A complete, assembled, rendering module, so only the rule under test can object.
    fn project() -> (TempDir, String) {
        let root = root();
        let config = module(&root, "Quarry", "Game.Quarry");
        write(
            &root,
            &format!("{QUARRY}/Scripts/ChiselView.cs"),
            "public class ChiselView : MonoBehaviour {}",
        );
        test_assembly(
            &root,
            "Quarry",
            "Game.Quarry.Tests",
            "QuarryTests.cs",
            "public class T { [Test] public void A() { } }",
        );
        write(
            &root,
            &format!("{QUARRY}/Prefabs/Chisel.prefab"),
            "GameObject:",
        );
        scene(
            &root,
            "Main",
            "Camera:\n  m_Enabled: 1\nGameBootstrapper:\n  _gameConfig: {fileID: 11400000, guid: abc}",
        );
        (root, config)
    }

    fn logs(prefix: &str) -> String {
        let lines: Vec<String> = (0..12)
            .map(|i| format!("Debug.Log(\"{prefix}{i}\");"))
            .collect();
        lines.join("\n")
    }

    #[test]
    fn a_test_declared_beside_another_attribute_is_a_test_a_commented_out_one_is_not() {
        let run = |tests: &str| {
            let (root, config) = project();
            write(
                &root,
                &format!("{QUARRY}/Tests/Runtime/QuarryTests.cs"),
                tests,
            );
            let guard = guard_for(&root);
            wrote(&guard, &config);
            prompt(&guard)
        };
        lacks(
            &run("public class T { [Timeout(1000), Test] public void A() { } }"),
            "[STRADA TEST ASSEMBLY EMPTY]",
        );
        has(
            &run("public class T { // [Test]\n public void A() { } }"),
            "[STRADA TEST ASSEMBLY EMPTY]",
        );
    }

    #[test]
    fn a_vendor_plugins_logging_is_not_the_runs_reimplementation() {
        let (root, config) = project();
        write(&root, "Assets/Plugins/Vendor/VendorNet.cs", logs("v"));
        let guard = guard_for(&root);
        edited(&guard, &config);
        lacks(&prompt(&guard), "[STRADA REIMPLEMENTED]");
    }

    #[test]
    fn an_untouched_legacy_files_logging_is_not_the_runs_reimplementation_either() {
        let (root, config) = project();
        write(&root, &format!("{QUARRY}/Scripts/Legacy.cs"), logs("l"));
        let guard = guard_for(&root);
        edited(&guard, &config);
        lacks(&prompt(&guard), "[STRADA REIMPLEMENTED]");
    }

    #[test]
    fn a_comment_naming_strada_log_does_not_excuse_logging_the_run_wrote() {
        let (root, config) = project();
        let mine = write(
            &root,
            &format!("{QUARRY}/Scripts/QuarryLogger.cs"),
            format!("// TODO: switch to StradaLog\n{}", logs("m")),
        );
        let guard = guard_for(&root);
        wrote(&guard, &config);
        wrote(&guard, &mine);
        has(&prompt(&guard), "[STRADA REIMPLEMENTED]");
    }

    #[test]
    fn an_untouched_long_file_is_not_named_a_long_file_the_run_wrote_is() {
        let (root, config) = project();
        let legacy = write(
            &root,
            &format!("{QUARRY}/Scripts/Legacy.cs"),
            "// legacy\n".repeat(261),
        );
        let untouched = guard_for(&root);
        edited(&untouched, &config);
        lacks(&prompt(&untouched), TOO_LONG);

        let wrote = guard_for(&root);
        edited(&wrote, &legacy);
        has(&prompt(&wrote), TOO_LONG);
    }

    #[test]
    fn a_long_test_file_is_not_named_this_gates_advice_cannot_be_followed_by_one() {
        let (root, config) = project();
        let suite = write(
            &root,
            &format!("{QUARRY}/Scripts/Tests/Runtime/LevelSessionTests.cs"),
            "// case\n".repeat(261),
        );
        let guard = guard_for(&root);
        wrote(&guard, &config);
        wrote(&guard, &suite);
        lacks(&prompt(&guard), TOO_LONG);

        // …and a long production file beside it is still named.
        let long = write(
            &root,
            &format!("{QUARRY}/Scripts/HarborSystem.cs"),
            "// line\n".repeat(261),
        );
        let both = guard_for(&root);
        wrote(&both, &suite);
        wrote(&both, &long);
        has(&prompt(&both), TOO_LONG);
        lacks(&prompt(&both), "LevelSessionTests.cs");
    }

    #[test]
    fn a_vendor_path_shaped_like_a_module_is_not_an_incomplete_module() {
        let (root, _config) = project();
        let file = write(
            &root,
            "Assets/Plugins/Vendor/Modules/Net/Scripts/NetClient.cs",
            "public class NetClient {}",
        );
        let guard = guard_for(&root);
        edited(&guard, &file);
        lacks(&prompt(&guard), INCOMPLETE);
    }

    #[test]
    fn a_reference_into_an_uncached_registry_package_is_not_called_dangling() {
        let (root, config) = project();
        write(
            &root,
            "Packages/manifest.json",
            r#"{"dependencies":{"com.unity.textmeshpro":"3.0.6"}}"#,
        );
        write(
            &root,
            &format!("{QUARRY}/QuarryModuleConfig.asset.meta"),
            "guid: d2c8a4e6f0b1493a8e7c5d3b1a9f2e60\n",
        );
        write(
            &root,
            &format!("{QUARRY}/Hud.asset"),
            "%YAML 1.1\n  _font: {fileID: 11400000, guid: 8f586378b4e144a9851e7b34d9b748ee, type: 2}\n",
        );
        let guard = guard_for(&root);
        wrote(&guard, &config);
        lacks(&prompt(&guard), "[STRADA REFERENCE DANGLING]");

        // With the package cache on disk, its guids are known.
        write(
            &root,
            "Library/PackageCache/com.unity.textmeshpro@3.0.6/Fonts/LiberationSans SDF.asset.meta",
            "guid: 8f586378b4e144a9851e7b34d9b748ee\n",
        );
        let again = guard_for(&root);
        wrote(&again, &config);
        lacks(&prompt(&again), "[STRADA REFERENCE DANGLING]");
    }

    #[test]
    fn a_scene_whose_camera_is_a_prefab_instance_has_a_camera() {
        let (root, _config) = project();
        let camera = write(
            &root,
            &format!("{QUARRY}/Prefabs/MainCamera.prefab"),
            "GameObject:\n  m_Name: Main Camera\n--- !u!20 &2\nCamera:\n  m_Enabled: 1\n",
        );
        write_at(
            &format!("{camera}.meta"),
            "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\n",
        );
        scene(
            &root,
            "Level",
            "PrefabInstance:\n  m_SourcePrefab: {fileID: 100100000, guid: 0123456789abcdef0123456789abcdef, type: 3}\n",
        );
        scene(&root, "Empty", "GameObject:\n  m_Name: Nothing\n");
        let views = assess_view_layer(&root.path(), None).unwrap().unwrap();
        assert_eq!(views.camersless_scenes, ["Empty.unity"]);
    }

    #[test]
    fn asks_three_times_across_turns_says_the_last_is_the_last_then_lets_the_run_end() {
        let (root, _config) = project();
        // A module directory the run wrote into and cannot complete.
        let file = write(
            &root,
            "Assets/Modules/Combat/Scripts/CombatService.cs",
            "public class CombatService {}",
        );
        let guard = guard_for(&root);
        let prompts: Vec<String> = (0..5)
            .map(|_| {
                edited(&guard, &file);
                prompt(&guard)
            })
            .collect();
        let asked: Vec<&String> = prompts.iter().filter(|p| p.contains(INCOMPLETE)).collect();
        assert_eq!(asked.len(), 3);
        has(asked[2], "last time this is asked");
        lacks(asked[0], "last time this is asked");
        // Re-reading the gate within one turn does not spend the budget.
        let fresh = guard_for(&root);
        edited(&fresh, &file);
        for _ in 0..5 {
            has(&prompt(&fresh), INCOMPLETE);
        }
    }
}
