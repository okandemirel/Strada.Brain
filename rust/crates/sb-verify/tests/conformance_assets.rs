//! `conformance-assets-gate.test.ts`, `element-asset-coverage.test.ts`,
//! `unbound-prefabs.test.ts`, `dangling-asset-reference.test.ts`,
//! `conformance-census.test.ts` and `conformance-design-doc.test.ts` (all of
//! `agents/autonomy/`).

#![allow(clippy::unwrap_used)]

mod conformance_common;

/// A survey game that satisfies every gate ordered before the schedule gates.
fn survey_project() -> (conformance_common::TempDir, String) {
    use conformance_common::*;

    let root = root();
    let dir = "Assets/Modules/SurveyModule";
    let code = write(
        &root,
        &format!("{dir}/Scripts/SurveyModuleConfig.cs"),
        "public class SurveyModuleConfig : ModuleConfig {}",
    );
    write(
        &root,
        &format!("{dir}/Scripts/Survey.asmdef"),
        r#"{"name":"Survey"}"#,
    );
    // A view layer, so the NOTHING RENDERS gate is satisfied.
    write(
        &root,
        &format!("{dir}/Scripts/SurveyView.cs"),
        "public class SurveyView : MonoBehaviour {}",
    );
    let tests = format!("{dir}/Tests/Runtime/Survey.Tests");
    write(
        &root,
        &format!("{tests}/Survey.Tests.asmdef"),
        r#"{"name":"Survey.Tests"}"#,
    );
    write(
        &root,
        &format!("{tests}/SurveyTest.cs"),
        "public class SurveyTest { [Test] public void Boots() {} }",
    );
    let guid = "0123456789abcdef0123456789abcdef";
    write(
        &root,
        &format!("{dir}/SurveyModuleConfig.asset"),
        "%YAML 1.1",
    );
    write(
        &root,
        &format!("{dir}/SurveyModuleConfig.asset.meta"),
        format!("guid: {guid}\n"),
    );
    scene(
        &root,
        "Survey",
        &format!(
            "Camera:\n  m_Component: []\n--- !u!1 &1\nMonoBehaviour:\n  _gameConfig: {{fileID: 11400000, guid: {guid}, type: 2}}"
        ),
    );
    (root, code)
}

/// A sprite + meta with a known guid, under Assets/.
fn add_sprite(root: &conformance_common::TempDir, dir: &str, name: &str, guid: &str) {
    use conformance_common::write;

    write(root, &format!("{dir}/{name}.png"), [0x89, 0x50, 0x4e, 0x47]);
    write(
        root,
        &format!("{dir}/{name}.png.meta"),
        format!("guid: {guid}\n"),
    );
}

/// A prefab that references the given guids.
fn add_prefab(root: &conformance_common::TempDir, guids: &[String]) {
    let lines: Vec<String> = guids
        .iter()
        .map(|g| format!("  m_Sprite: {{fileID: 21300000, guid: {g}, type: 3}}"))
        .collect();
    conformance_common::write(root, "Assets/Prefabs/Survey.prefab", lines.join("\n"));
}

/// Drive the guard to the phase where the schedule gates are allowed to speak.
fn run_to_played_phase(
    guard: &conformance_common::StradaConformanceGuard,
    code: &str,
    query: &str,
) {
    use conformance_common::*;

    wrote(guard, code);
    call(
        guard,
        "unity_my_assets_cloud",
        &obj([("query", query.into())]),
    );
    played(guard);
}

mod conformance_assets_gate {
    use crate::conformance_common::*;

    const GATE: &str = "[STRADA ASSETS UNSOURCED]";

    fn empty_guard() -> (TempDir, StradaConformanceGuard) {
        let root = root();
        let guard = guard_for(&root);
        (root, guard)
    }

    #[test]
    fn is_stopped_and_the_gate_names_the_files_it_made() {
        let (_root, guard) = empty_guard();
        wrote(&guard, "/p/Assets/Art/tile.png");
        let prompt = prompt(&guard);
        has(&prompt, GATE);
        has(&prompt, "Assets/Art/tile.png");
        has(&prompt, "unity_my_assets_cloud");
    }

    #[test]
    fn counts_every_art_file_and_does_not_list_them_all() {
        let (_root, guard) = empty_guard();
        for i in 0..7 {
            wrote(&guard, &format!("/p/Assets/Art/tile{i}.png"));
        }
        let prompt = prompt(&guard);
        has(&prompt, "originated 7 art file(s)");
        has(&prompt, "and 2 more");
    }

    #[test]
    fn catches_meshes_and_audio_not_only_sprites() {
        for file in ["ship.fbx", "ship.obj", "ship.glb", "hit.wav", "hit.ogg"] {
            let (_root, guard) = empty_guard();
            wrote(&guard, &format!("/p/Assets/Art/{file}"));
            has(&prompt(&guard), GATE);
        }
    }

    #[test]
    fn says_nothing_when_no_art_was_originated() {
        let (_root, guard) = empty_guard();
        wrote(&guard, "/p/Assets/Scripts/Telescope.cs");
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn leaves_prefabs_and_materials_alone_those_compose_art_that_exists() {
        for file in ["Ship.prefab", "Ship.mat", "Main.unity", "Config.asset"] {
            let (_root, guard) = empty_guard();
            wrote(&guard, &format!("/p/Assets/{file}"));
            lacks(&prompt(&guard), GATE);
        }
    }

    #[test]
    fn ignores_art_written_outside_the_unity_project() {
        let (_root, guard) = empty_guard();
        wrote(&guard, "/tmp/scratch/preview.png");
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn ignores_a_write_that_failed_nothing_was_originated() {
        let (_root, guard) = empty_guard();
        let input = path_input("/p/Assets/Art/tile.png");
        track_out(&guard, "file_write", &input, true, "");
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn is_cleared_by_asking_whatever_the_answer_was() {
        let (_root, guard) = empty_guard();
        wrote(&guard, "/p/Assets/Art/tile.png");
        has(&prompt(&guard), GATE);
        call(
            &guard,
            "unity_my_assets_cloud",
            &obj([("query", "brass instruments".into())]),
        );
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn is_cleared_by_a_lookup_made_before_the_art_not_only_after() {
        let (_root, guard) = empty_guard();
        call(&guard, "unity_my_assets_cloud", &Object::default());
        wrote(&guard, "/p/Assets/Art/tile.png");
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn gives_up_after_two_asks_rather_than_looping_forever() {
        let (_root, guard) = empty_guard();
        wrote(&guard, "/p/Assets/Art/a.png");
        has(&prompt(&guard), GATE);

        wrote(&guard, "/p/Assets/Art/b.png");
        let second = prompt(&guard);
        has(&second, GATE);
        has(&second, "last time this is asked");

        wrote(&guard, "/p/Assets/Art/c.png");
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn spends_its_budget_per_turn_of_work_not_per_question_asked() {
        let (_root, guard) = empty_guard();
        wrote(&guard, "/p/Assets/Art/a.png");
        for _ in 0..5 {
            has(&prompt(&guard), GATE);
        }
        wrote(&guard, "/p/Assets/Art/b.png");
        has(&prompt(&guard), "last time this is asked");
    }

    const CODE: &str = "Assets/Scripts/Telescope.cs";

    /// A project with game code, a scene and a config asset, plus whatever art is passed in.
    fn played_project(art: &[&str]) -> TempDir {
        let root = root();
        write(&root, CODE, "public class Telescope {}");
        write(&root, "Assets/Scripts/GameConfig.asset", "%YAML 1.1");
        scene(&root, "Main", GAME_CONFIG_SCENE);
        for file in art {
            write(&root, &format!("Assets/Art/{file}"), "x");
        }
        root
    }

    fn verify(guard: &StradaConformanceGuard) {
        call(
            guard,
            "unity_playmode_verify",
            &obj([("captureFrames", 24.0.into())]),
        );
    }

    /// A run that wrote game code into that project and then played the game.
    fn ran_the_game(root: &TempDir) -> StradaConformanceGuard {
        let guard = guard_for(root);
        wrote(&guard, &root.join(CODE));
        verify(&guard);
        guard
    }

    #[test]
    fn is_stopped_and_the_gate_names_the_cause_rather_than_the_symptom() {
        let root = played_project(&[]);
        let prompt = prompt(&ran_the_game(&root));
        has(&prompt, GATE);
        has(&prompt, "contains no art whatsoever");
        has(&prompt, "unity_my_assets_cloud");
    }

    #[test]
    fn says_nothing_once_the_project_has_art_of_any_kind() {
        for art in ["tile.png", "ship.fbx"] {
            let root = played_project(&[art]);
            lacks(&prompt(&ran_the_game(&root)), GATE);
        }
    }

    #[test]
    fn counts_a_prefab_as_something_to_draw_via_the_gate_that_then_takes_over() {
        let root = played_project(&["Ship.prefab"]);
        let prompt = prompt(&ran_the_game(&root));
        lacks(&prompt, GATE);
        has(&prompt, "[STRADA NO CAMERA]");
    }

    #[test]
    fn does_not_count_art_that_belongs_to_the_framework_packages() {
        let root = played_project(&[]);
        write(
            &root,
            "Packages/Submodules/Strada.Modules/Art/icon.png",
            "x",
        );
        has(&prompt(&ran_the_game(&root)), GATE);
    }

    #[test]
    fn says_nothing_before_the_game_has_ever_been_run() {
        let root = played_project(&[]);
        let guard = guard_for(&root);
        wrote(&guard, &root.join(CODE));
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn says_nothing_to_a_run_that_wrote_no_game_code() {
        let root = played_project(&[]);
        let guard = guard_for(&root);
        verify(&guard);
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn is_cleared_by_looking_exactly_as_the_other_reason_is() {
        let root = played_project(&[]);
        let guard = ran_the_game(&root);
        has(&prompt(&guard), GATE);
        call(
            &guard,
            "unity_my_assets_cloud",
            &obj([("query", "sextant".into())]),
        );
        lacks(&prompt(&guard), GATE);
    }
}

mod element_asset_coverage {
    use crate::conformance_common::*;

    const GATE: &str = "[STRADA ELEMENT ASSETS MISSING]";
    const ART: &str = "Assets/Art/Generated";
    const GDD: &str = "# Drone Survey GDD\n\n## Survey hazards\n\n| Arrives | Feature |\n| ------- | ------- |\n| Shaft 7 | Gas Vent |\n| Shaft 19 | Crystal Seam |\n";

    fn assembled_project() -> (TempDir, String) {
        let (root, code) = crate::survey_project();
        write(&root, "docs/GDD.md", GDD);
        (root, code)
    }

    fn played_prompt(root: &TempDir, code: &str) -> String {
        let guard = guard_for(root);
        crate::run_to_played_phase(&guard, code, "gas vent sprite");
        prompt(&guard)
    }

    #[test]
    fn fires_when_scheduled_elements_have_no_art_at_all_naming_them() {
        let (root, code) = assembled_project();
        let prompt = played_prompt(&root, &code);
        has(&prompt, GATE);
        has(&prompt, "Gas Vent");
        has(&prompt, "Crystal Seam");
        has(&prompt, "unity_generate_sprite");
        let lower = prompt.to_lowercase();
        for style in [
            "cartoon",
            "cel-shaded",
            "low-poly",
            "hand-painted",
            "painterly",
            "watercolor",
            "watercolour",
            "photoreal",
            "voxel",
            "isometric",
        ] {
            lacks(&lower, style);
        }
        has(
            &prompt,
            "the design's own description of the element decides which it needs",
        );
    }

    #[test]
    fn names_elements_whose_art_exists_but_is_bound_to_nothing() {
        let (root, code) = assembled_project();
        crate::add_sprite(&root, ART, "GasVent", &"a".repeat(32));
        crate::add_sprite(&root, ART, "CrystalSeam", &"b".repeat(32));
        crate::add_prefab(&root, &["b".repeat(32)]);

        let prompt = played_prompt(&root, &code);
        has(&prompt, GATE);
        has(&prompt, "no prefab/asset/scene references");
        has(&prompt, "Gas Vent");
        lacks(&prompt, "Crystal Seam");
    }

    #[test]
    fn stays_silent_when_every_element_has_art_bound_into_a_prefab() {
        let (root, code) = assembled_project();
        crate::add_sprite(&root, ART, "GasVent", &"a".repeat(32));
        crate::add_sprite(&root, ART, "CrystalSeam", &"b".repeat(32));
        crate::add_prefab(&root, &["a".repeat(32), "b".repeat(32)]);
        lacks(&played_prompt(&root, &code), GATE);
    }

    #[test]
    fn stays_silent_before_the_game_has_ever_been_run() {
        let (root, code) = assembled_project();
        let guard = guard_for(&root);
        wrote(&guard, &code);
        lacks(&prompt(&guard), GATE);
    }

    #[test]
    fn stays_silent_when_the_design_document_schedules_nothing() {
        let (root, code) = assembled_project();
        write(&root, "docs/GDD.md", "# Notes\n\nNo schedule table here.\n");
        lacks(&played_prompt(&root, &code), GATE);
    }
}

mod unbound_prefabs {
    use crate::conformance_common::*;

    const GUID: &str = "c47d2e91b03a4f6e8d15a7c9e2b04f63";
    const GATE: &str = "[STRADA PREFABS UNBOUND]";

    fn project(prefab_fields: bool, asset_referencing_it: bool) -> (TempDir, String) {
        let root = root();
        // The module's own config, wired, so only the prefab rule can object.
        module(&root, "Apiary", "Game.Modules.Apiary");
        test_assembly(
            &root,
            "Apiary",
            "Game.Modules.Apiary.Tests",
            "ApiaryTests.cs",
            "[Test] public void It() {}",
        );
        let body = if prefab_fields {
            "public class HiveSpawnConfig : ScriptableObject {\n    [SerializeField] private GameObject _smokerPrefab;\n    [SerializeField] private GameObject _frameRackPrefab;\n}"
        } else {
            "public class HiveSpawnConfig : ScriptableObject {\n    [SerializeField] private int _spawnBudget;\n}"
        };
        let config = write(
            &root,
            "Assets/Modules/ApiaryModule/Scripts/HiveSpawnConfig.cs",
            body,
        );
        write_at(
            &format!("{config}.meta"),
            format!("fileFormatVersion: 2\nguid: {GUID}\n"),
        );
        if asset_referencing_it {
            write(
                &root,
                "Assets/Modules/ApiaryModule/HiveSpawn.asset",
                format!("%YAML 1.1\n  m_Script: {{fileID: 11500000, guid: {GUID}, type: 3}}\n"),
            );
        }
        scene(&root, "Apiary", GAME_CONFIG_SCENE);
        (root, config)
    }

    fn prompt_for(root: &TempDir, config: &str) -> String {
        let guard = guard_for(root);
        wrote(&guard, config);
        prompt(&guard)
    }

    #[test]
    fn objects_when_nothing_references_the_script() {
        let (root, config) = project(true, false);
        let prompt = prompt_for(&root, &config);
        has(&prompt, GATE);
        has(&prompt, "HiveSpawnConfig");
    }

    #[test]
    fn stays_quiet_once_an_asset_points_at_it() {
        let (root, config) = project(true, true);
        lacks(&prompt_for(&root, &config), GATE);
    }

    #[test]
    fn still_sees_the_binding_asset_behind_an_imported_pack_larger_than_the_walk_budget() {
        let (root, config) = project(true, true);
        let textures = "Assets/ZZThirdParty/PolygonPack/Textures";
        for i in 0..3000 {
            write(&root, &format!("{textures}/tex_{i}.png"), "png");
            write(
                &root,
                &format!("{textures}/tex_{i}.png.meta"),
                format!("guid: {i:032x}\n"),
            );
        }
        let prompt = prompt_for(&root, &config);
        lacks(&prompt, "REFERENCE DANGLING");
        lacks(&prompt, "PREFABS UNBOUND");
    }

    #[test]
    fn ignores_a_config_that_holds_no_prefabs() {
        let (root, config) = project(false, false);
        lacks(&prompt_for(&root, &config), GATE);
    }

    #[test]
    fn says_what_the_missing_asset_costs() {
        let (root, config) = project(true, false);
        let lower = prompt_for(&root, &config).to_lowercase();
        assert!(
            ["never be spawned", "nothing will spawn", "no prefab"]
                .iter()
                .any(|s| lower.contains(s)),
            "{lower}"
        );
    }

    #[test]
    fn names_the_tool_that_can_fix_it() {
        let (root, config) = project(true, false);
        let prompt = prompt_for(&root, &config);
        has(&prompt, "unity_scene_build");
        has(&prompt, "kind \"prefab\"");
    }

    #[test]
    fn does_not_ask_the_same_thing_forever() {
        let (root, config) = project(true, false);
        let guard = guard_for(&root);
        let mut prompts = Vec::new();
        for _ in 0..4 {
            wrote(&guard, &config);
            let p = prompt(&guard);
            if p.contains("PREFABS UNBOUND") {
                prompts.push(p);
            }
        }
        assert!(prompts.len() <= 3, "the gate never stops repeating");
        has(prompts.last().unwrap(), "last time");
    }

    #[test]
    fn does_not_demand_an_asset_for_a_mono_behaviours_prefab_field_aut_18() {
        let (root, config) = project(true, false);
        write_at(
            &config,
            "public class PlayerView : MonoBehaviour {\n    [SerializeField] private GameObject _muzzleFlash;\n}",
        );
        lacks(&prompt_for(&root, &config), GATE);
    }

    #[test]
    fn ignores_prefab_fields_that_are_commented_out_of_a_scriptable_object_config_aut_18() {
        let (root, config) = project(true, false);
        write_at(
            &config,
            "public class HiveSpawnConfig : ScriptableObject {\n    // [SerializeField] private GameObject _smokerPrefab;\n    /* [SerializeField] private GameObject _frameRackPrefab; */\n    [SerializeField] private int _spawnBudget;\n}",
        );
        lacks(&prompt_for(&root, &config), GATE);
    }

    #[test]
    fn still_asks_for_a_config_deriving_from_a_strada_config_base() {
        let (root, config) = project(true, false);
        write_at(
            &config,
            "public sealed class HiveSpawnConfig : ModuleConfig {\n    [SerializeField] private GameObject _smokerPrefab;\n}",
        );
        has(&prompt_for(&root, &config), GATE);
    }
}

mod dangling_asset_reference {
    use crate::conformance_common::*;

    const REAL: &str = "5e1d0c2b9a8f47e3b6c4d2a19f0e7b38";
    const MISSING: &str = "9b2e4f6a1c3d48e7a5b0c9d8e7f61a24";
    const GATE: &str = "[STRADA REFERENCE DANGLING]";

    fn project(ref_guid: &str) -> (TempDir, String) {
        let root = root();
        let config = module(&root, "Apiary", "Game.Modules.Apiary");
        test_assembly(
            &root,
            "Apiary",
            "Game.Modules.Apiary.Tests",
            "T.cs",
            "[Test] public void It() {}",
        );
        let dir = "Assets/Modules/ApiaryModule";
        // The module config asset, pointing at whatever the caller says.
        write(
            &root,
            &format!("{dir}/ApiaryModuleConfig.asset"),
            format!(
                "%YAML 1.1\n  _hiveTuning: {{fileID: 11400000, guid: {ref_guid}, type: 2}}\n  _builtin: {{fileID: 0, guid: 0000000000000000f000000000000000, type: 0}}\n"
            ),
        );
        // The asset that actually exists, with its own guid.
        write(&root, &format!("{dir}/ApiaryTuning.asset"), "%YAML 1.1\n");
        write(
            &root,
            &format!("{dir}/ApiaryTuning.asset.meta"),
            format!("fileFormatVersion: 2\nguid: {REAL}\n"),
        );
        scene(&root, "Apiary", GAME_CONFIG_SCENE);
        (root, config)
    }

    fn prompt_for(root: &TempDir, config: &str) -> String {
        let guard = guard_for(root);
        wrote(&guard, config);
        prompt(&guard)
    }

    #[test]
    fn objects_when_a_config_references_a_guid_no_asset_has() {
        let (root, config) = project(MISSING);
        let prompt = prompt_for(&root, &config);
        has(&prompt, GATE);
        has(&prompt, "ApiaryModuleConfig");
        has(&prompt, MISSING.get(..8).unwrap());
    }

    #[test]
    fn stays_quiet_when_the_reference_resolves() {
        let (root, config) = project(REAL);
        lacks(&prompt_for(&root, &config), GATE);
    }

    #[test]
    fn ignores_unitys_built_in_guids() {
        let (root, config) = project(REAL);
        lacks(&prompt_for(&root, &config), "0000000000000000f");
    }

    #[test]
    fn is_not_fooled_by_an_imported_asset_pack_larger_than_the_walk_budget() {
        let (root, config) = project(REAL);
        let textures = "Assets/ZZThirdParty/PolygonPack/Textures";
        for i in 0..3000 {
            write(&root, &format!("{textures}/tex_{i}.png"), "png");
            write(
                &root,
                &format!("{textures}/tex_{i}.png.meta"),
                format!("fileFormatVersion: 2\nguid: {i:032x}\n"),
            );
        }
        lacks(&prompt_for(&root, &config), GATE);
    }

    #[test]
    fn says_what_the_dangling_reference_costs() {
        let (root, config) = project(MISSING);
        let lower = prompt_for(&root, &config).to_lowercase();
        assert!(
            ["null", "nothing", "silently", "empty"]
                .iter()
                .any(|s| lower.contains(s)),
            "{lower}"
        );
    }
}

mod conformance_census {
    use std::cell::Cell;
    use std::rc::Rc;

    use sb_verify::agents::autonomy::strada_conformance::{record_reads, recorded_reads};

    use crate::conformance_common::*;

    const CONFIGS: usize = 4;
    const PACK_ASSETS: usize = 150;

    /// A wired module with prefab configs nothing instantiates, beside an asset pack.
    fn project() -> (TempDir, Vec<String>) {
        let root = root();
        module(&root, "Tide", "Game.Modules.Tide");
        test_assembly(
            &root,
            "Tide",
            "Game.Modules.Tide.Tests",
            "TideTests.cs",
            "[Test] public void It() {}",
        );
        let configs = (0..CONFIGS)
            .map(|i| {
                let path = write(
                    &root,
                    &format!("Assets/Modules/TideModule/Scripts/BuoyConfig{i}.cs"),
                    format!(
                        "public class BuoyConfig{i} : ScriptableObject {{\n    [SerializeField] private GameObject _prefab;\n}}"
                    ),
                );
                write_at(
                    &format!("{path}.meta"),
                    format!("fileFormatVersion: 2\nguid: {:a>32}\n", i + 1),
                );
                path
            })
            .collect();
        for i in 0..PACK_ASSETS {
            write(
                &root,
                &format!("Assets/Pack/Data{i}.asset"),
                format!("%YAML 1.1\n  m_Name: Data{i}\n"),
            );
            write(
                &root,
                &format!("Assets/Pack/Data{i}.asset.meta"),
                format!("guid: {i:b>32}\n"),
            );
        }
        scene(&root, "Main", GAME_CONFIG_SCENE);
        (root, configs)
    }

    fn guard_after(root: &TempDir, configs: &[String]) -> StradaConformanceGuard {
        let guard = guard_for(root);
        for config in configs {
            wrote(&guard, config);
        }
        guard
    }

    /// Reads of files with this extension since the last reset.
    fn reads(ext: &str) -> usize {
        recorded_reads().iter().filter(|f| f.ends_with(ext)).count()
    }

    #[test]
    fn reads_each_asset_once_per_draft_not_once_per_config_it_judges() {
        let (root, configs) = project();
        let guard = guard_after(&root, &configs);
        record_reads();

        let prompt = prompt(&guard);

        has(&prompt, "[STRADA PREFABS UNBOUND]");
        for i in 0..CONFIGS {
            has(&prompt, &format!("BuoyConfig{i}"));
        }
        // The pack's assets, the module's config asset, and its own dangling check.
        assert!(reads(".asset") > 0, "nothing was recorded");
        assert!(reads(".asset") <= PACK_ASSETS + 3, "{}", reads(".asset"));
    }

    #[test]
    fn measures_nothing_again_until_a_tool_has_run() {
        let (root, configs) = project();
        let guard = guard_after(&root, &configs);
        let first = ask(&guard);
        let claimed = unmet(&guard);
        record_reads();

        // The same draft asked again, and the delivery check after it: no disk.
        assert_eq!(ask(&guard), first);
        assert_eq!(unmet(&guard), claimed);
        assert_eq!(recorded_reads(), Vec::<String>::new());

        // A tool call is a new generation: the project may have changed.
        write(
            &root,
            "Assets/Modules/TideModule/Buoys0.asset",
            format!(
                "%YAML 1.1\n  m_Script: {{fileID: 11500000, guid: {:a>32}, type: 3}}\n",
                1
            ),
        );
        wrote(&guard, "Assets/Modules/TideModule/Buoys0.asset");
        let after = prompt(&guard);
        assert!(reads(".asset") > 0);
        lacks(&after, "BuoyConfig0 ");
        has(&after, "BuoyConfig1");
    }

    #[test]
    fn does_the_reading_in_prepare_off_the_event_loop_and_get_prompt_then_reads_no_sidecar_or_asset()
     {
        let (root, configs) = project();
        let expected = ask(&guard_after(&root, &configs));
        let guard = Rc::new(guard_after(&root, &configs));

        let prepared = guard.clone();
        let ticks = sb_rt::run(async move {
            let ticks = Rc::new(Cell::new(0_u32));
            let running = Rc::new(Cell::new(true));
            let (counted, going) = (ticks.clone(), running.clone());
            let heart = sb_rt::start(async move {
                loop {
                    sb_rt::set_immediate().await;
                    if !going.get() {
                        break;
                    }
                    counted.set(counted.get() + 1);
                }
            });
            prepared.prepare().await.unwrap();
            running.set(false);
            heart.await;
            ticks.get()
        })
        .unwrap();
        assert!(ticks > 20, "{ticks} ticks");

        record_reads();
        assert_eq!(ask(&guard), expected);
        // The module's own asset, read by the dangling check.
        assert!(reads(".asset") <= 1, "{}", reads(".asset"));
        assert_eq!(reads(".meta"), CONFIGS, "each config's own guid");
    }
}

mod conformance_design_doc {
    use sb_verify::agents::autonomy::run_design_doc::RunDesignDoc;

    use crate::conformance_common::*;

    const ASSETS_GATE: &str = "[STRADA ELEMENT ASSETS MISSING]";
    const SCOPE_GATE: &str = "[STRADA SPEC SCOPE]";

    fn schedule(title: &str, rows: &[(&str, &str)]) -> String {
        let rows: String = rows
            .iter()
            .map(|(stage, name)| format!("| {stage} | {name} | scheduled |\n"))
            .collect();
        format!(
            "# {title}\n\n## Features\n\n| Stage | Feature | Effect |\n| ----- | ------- | ------ |\n{rows}"
        )
    }

    fn this_game() -> RunDesignDoc {
        RunDesignDoc {
            text: Some(schedule(
                "Survey Game GDD",
                &[("Cave 23", "Gas Vent"), ("Cave 38", "Crystal Seam")],
            )),
            path: None,
        }
    }

    /// Assembled, tested and sourced; docs/ holds only another game's design.
    fn assembled_project() -> (TempDir, String) {
        let (root, code) = crate::survey_project();
        write(
            &root,
            "docs/GDD.md",
            schedule(
                "Dungeon Game GDD",
                &[("Floor 33", "Spike Trap"), ("Floor 47", "Lava Pit")],
            ),
        );
        (root, code)
    }

    /// Art for every named element, bound into one prefab.
    fn bind_art(root: &TempDir, names: &[&str]) {
        let guids: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let digit = (i + 1).to_string();
                let guid: String = digit.chars().cycle().take(32).collect();
                crate::add_sprite(root, "Assets/Art", name, &guid);
                guid
            })
            .collect();
        crate::add_prefab(root, &guids);
    }

    fn played_prompt(root: &TempDir, code: &str, design_doc: Option<RunDesignDoc>) -> String {
        let guard = guard_with(ConformanceGuardOptions {
            design_doc,
            ..options(root)
        });
        crate::run_to_played_phase(&guard, code, "sprites");
        prompt(&guard)
    }

    #[test]
    fn asks_for_art_for_the_campaigns_scheduled_elements_not_docs_s() {
        let (root, code) = assembled_project();
        let prompt = played_prompt(&root, &code, Some(this_game()));
        has(&prompt, ASSETS_GATE);
        has(&prompt, "Gas Vent");
        has(&prompt, "Crystal Seam");
        lacks(&prompt, "Spike Trap");
    }

    #[test]
    fn names_the_campaigns_unimplemented_elements_in_the_spec_scope_ask() {
        let (root, code) = assembled_project();
        // Art covered; no code mentions either.
        bind_art(&root, &["GasVent", "CrystalSeam"]);
        let prompt = played_prompt(&root, &code, Some(this_game()));
        has(&prompt, SCOPE_GATE);
        has(&prompt, "Gas Vent (Cave 23)");
        lacks(&prompt, "Spike Trap");
    }

    #[test]
    fn holds_a_campaign_with_no_gdd_text_to_no_document_at_all() {
        let (root, code) = assembled_project();
        let none = RunDesignDoc {
            text: None,
            path: None,
        };
        let prompt = played_prompt(&root, &code, Some(none));
        lacks(&prompt, ASSETS_GATE);
        lacks(&prompt, SCOPE_GATE);
        lacks(&prompt, "Spike Trap");
    }

    #[test]
    fn still_finds_the_projects_own_gdd_for_a_run_that_serves_no_campaign() {
        let (root, code) = assembled_project();
        let prompt = played_prompt(&root, &code, None);
        has(&prompt, ASSETS_GATE);
        has(&prompt, "Spike Trap");
    }
}
