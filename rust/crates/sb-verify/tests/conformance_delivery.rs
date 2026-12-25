//! `nothing-drawn.test.ts`, `unmet-delivery.test.ts` and the two closing suites of
//! `strada-conformance.test.ts` (all of `agents/autonomy/`).

#![allow(clippy::unwrap_used)]

mod conformance_common;

mod strada_conformance {
    use crate::conformance_common::*;

    const NOTHING_DRAWN: &str = "[STRADA NOTHING DRAWN]";

    fn tmp_deps() -> StradaDepsStatus {
        StradaDepsStatus {
            core_path: Some("/tmp/project/Packages/Strada.Core".into()),
            modules_path: Some("/tmp/project/Packages/Strada.Modules".into()),
            mcp_path: Some("/tmp/project/Packages/Strada.MCP".to_owned()),
            ..deps()
        }
    }

    fn new(root: &TempDir) -> StradaConformanceGuard {
        StradaConformanceGuard::new(Some(tmp_deps()), options(root))
    }

    /// An invented project the drawing gates can reach, with `frames` captured by this run.
    fn kiln_project(frames: &[String], design_doc: Option<&str>) -> (TempDir, String) {
        let root = root();
        let config = module(&root, "Kiln", "Game.Modules.Kiln");
        test_assembly(
            &root,
            "Kiln",
            "Game.Modules.Kiln.Tests",
            "KilnTests.cs",
            "[Test] public void Fires() {}",
        );
        scene(&root, "Main", GAME_CONFIG_SCENE);
        write(&root, "Assets/Art/glaze.png", "glaze");
        if let Some(doc) = design_doc {
            write(&root, "docs/design.md", doc);
        }
        mkdir(&root, "Recordings");
        for (i, content) in frames.iter().enumerate() {
            frame(&root, &format!("Recordings/frame_{i:05}.png"), content);
        }
        (root, config)
    }

    fn played_kiln(root: &TempDir, config: &str) -> StradaConformanceGuard {
        let guard = new(root);
        wrote(&guard, config);
        call(
            &guard,
            "unity_playmode_verify",
            &obj([("captureFrames", 60.0.into())]),
        );
        guard
    }

    /// `total` frames of which exactly `distinct` differ from one another.
    fn frames_with_variety(distinct: usize, total: usize) -> Vec<String> {
        (0..total)
            .map(|i| format!("kiln-shot-{}", i % distinct))
            .collect()
    }

    fn says_word(text: &str, words: &[&str]) -> bool {
        text.to_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|w| words.contains(&w))
    }

    #[test]
    fn fails_at_14_distinct_frames_of_60_and_names_the_ratio() {
        let (root, config) = kiln_project(&frames_with_variety(14, 60), None);
        let prompt = prompt(&played_kiln(&root, &config));
        has(&prompt, NOTHING_DRAWN);
        has(
            &prompt,
            "frames vary too little to prove drawing: 14/60 distinct",
        );
    }

    #[test]
    fn passes_at_15_distinct_frames_of_60_the_quarter_itself() {
        let (root, config) = kiln_project(&frames_with_variety(15, 60), None);
        let guard = played_kiln(&root, &config);
        lacks(&prompt(&guard), NOTHING_DRAWN);
        lacks(&unmet(&guard).join("\n"), "never been observed to render");
    }

    #[test]
    fn asks_for_the_play_the_design_describes_without_assuming_it_has_levels() {
        let design = "# Kiln Hours\n\nOne continuous firing shift: pots arrive on a cart, the player loads and fires them, and the shift ends when the kiln cracks. There are no rounds and no stages.\n";
        let (root, config) = kiln_project(&frames_with_variety(1, 12), Some(design));
        let prompt = prompt(&played_kiln(&root, &config));
        has(&prompt, NOTHING_DRAWN);
        has(&prompt, "the play its design describes");
        assert!(!says_word(&prompt, &["level", "levels"]), "{prompt}");
    }

    #[test]
    fn asks_for_a_camera_without_claiming_the_prefabs_carry_renderers() {
        // Prefabs with a Transform and nothing else: no renderer anywhere.
        let root = root();
        let code = write(&root, "Assets/Scripts/Kiln.cs", "public class Kiln {}");
        write(
            &root,
            "Assets/Prefabs/Pot.prefab",
            "%YAML 1.1\n--- !u!1 &1\nGameObject:\n  m_Name: Pot\n--- !u!4 &2\nTransform:\n  m_GameObject: {fileID: 1}\n",
        );
        scene(
            &root,
            "Workshop",
            "%YAML 1.1\n--- !u!1 &1\nGameObject:\n  m_Name: Bench\n",
        );
        let guard = new(&root);
        wrote(&guard, &code);

        let prompt = prompt(&guard);
        has(&prompt, "[STRADA NO CAMERA]");
        has(&prompt, "Workshop.unity holds no Camera");
        let lower = prompt.to_lowercase();
        lacks(&lower, "carry a renderer");
        lacks(&lower, "carries a renderer");
    }
}

mod nothing_drawn {
    use std::time::{Duration, SystemTime};

    use sb_verify::agents::autonomy::strada_conformance::{
        SceneRendererCensus, count_scene_renderers_impl,
    };

    use crate::conformance_common::*;

    const GATE: &str = "[STRADA NOTHING DRAWN]";

    fn project(frames: &[&str]) -> (TempDir, String) {
        let root = root();
        let config = module(&root, "Apiary", "Game.Modules.Apiary");
        test_assembly(
            &root,
            "Apiary",
            "Game.Modules.Apiary.Tests",
            "T.cs",
            "[Test] public void It() {}",
        );
        scene(&root, "Main", GAME_CONFIG_SCENE);
        // Art, because [STRADA ASSETS UNSOURCED] speaks before this gate does.
        write(&root, "Assets/Art/tile.png", "pixels");
        for (i, content) in frames.iter().enumerate() {
            frame(&root, &format!("Recordings/frame_{i:05}.png"), content);
        }
        (root, config)
    }

    fn prompt_for(root: &TempDir, config: &str) -> String {
        let guard = guard_for(root);
        wrote(&guard, config);
        // A game nobody has run yet has its own gate.
        played(&guard);
        prompt(&guard)
    }

    fn prompt_over(frames: &[&str]) -> String {
        let (root, config) = project(frames);
        prompt_for(&root, &config)
    }

    #[test]
    fn objects_when_every_captured_frame_is_identical() {
        let prompt = prompt_over(&["same-pixels"; 12]);
        has(&prompt, GATE);
        has(&prompt, "identical");
    }

    #[test]
    fn asks_for_the_play_the_design_describes_naming_no_level_structure_of_its_own() {
        let prompt = prompt_over(&["same-pixels"; 12]);
        has(&prompt, GATE);
        has(
            &prompt,
            "the play its design describes, whatever the design calls that",
        );
        let lower = prompt.to_lowercase();
        let mut words = lower.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
        assert!(!words.any(|w| w == "level"), "{prompt}");
    }

    #[test]
    fn finds_this_runs_frames_behind_thousands_of_older_ones() {
        let (root, config) = project(&["stale-pixels"; 500]);
        let recordings = root.join("Recordings");
        let past = SystemTime::now() - Duration::from_secs(3 * 60 * 60);
        for entry in std::fs::read_dir(&recordings).unwrap() {
            set_mtime(&entry.unwrap().path().to_string_lossy(), past);
        }
        set_mtime(&recordings, past);
        for i in 0..12 {
            frame(
                &root,
                &format!("Recordings/latest-run/frame_{i}.png"),
                &format!("varied-{i}-{}", "x".repeat(i * 7)),
            );
        }
        set_mtime(&root.join("Recordings/latest-run"), SystemTime::now());

        let prompt = prompt_for(&root, &config);
        lacks(&prompt, "no frame has been captured in this run");
    }

    #[test]
    fn objects_when_no_frame_was_ever_captured() {
        has(&prompt_over(&[]), GATE);
    }

    #[test]
    fn objects_when_frame_variety_is_below_the_distinctiveness_bar() {
        let mut frames = vec!["same-pixels"; 10];
        frames.push("overlay-changed");
        let prompt = prompt_over(&frames);
        has(&prompt, GATE);
        has(&prompt, "vary too little");
    }

    #[test]
    fn stays_quiet_when_frames_differ_substantively_from_a_sparse_scene() {
        lacks(&prompt_over(&["a", "b", "c", "d"]), GATE);
    }

    #[test]
    fn names_the_tool_and_the_option_that_produce_a_capture() {
        let prompt = prompt_over(&[]);
        has(&prompt, "unity_playmode_verify");
        has(&prompt, "captureFrames");
    }

    #[test]
    fn says_what_a_green_suite_does_not_prove() {
        let lower = prompt_over(&["same"; 5]).to_lowercase();
        assert!(
            ["test", "suite", "passing"]
                .iter()
                .any(|s| lower.contains(s)),
            "{lower}"
        );
    }

    #[test]
    fn stays_quiet_until_someone_has_tried_to_run_the_game() {
        let (root, config) = project(&[]);
        let guard = guard_for(&root);
        wrote(&guard, &config);
        lacks(&prompt(&guard), GATE);
    }

    /// Only renderables: a sprite and a scene, no .cs anywhere.
    fn asset_only_run(root: &TempDir, frames: &[&str]) -> StradaConformanceGuard {
        let art = write(root, "Assets/Art/tile.png", "pixels");
        let boot = write(
            root,
            "Assets/Scenes/Main.unity",
            "--- !u!1 &1\nGameObject:\n  m_Name: Boot\n",
        );
        for (i, content) in frames.iter().enumerate() {
            frame(root, &format!("Recordings/frame_{i}.png"), content);
        }
        let guard = guard_for(root);
        // Asked what the user already owns, so the drawing gate is the one under test.
        call(
            &guard,
            "unity_my_assets_cloud",
            &obj([("query", "tiles".into())]),
        );
        wrote(&guard, &art);
        wrote(&guard, &boot);
        call(
            &guard,
            "unity_playmode_verify",
            &obj([("captureFrames", 12.0.into())]),
        );
        guard
    }

    #[test]
    fn is_held_to_the_drawing_gate_for_the_sprite_and_scene_it_wrote() {
        let root = root();
        let guard = asset_only_run(&root, &["same-pixels"; 12]);
        has(&prompt(&guard), GATE);
        each_contains(&unmet(&guard), &["never been observed to render"]);
    }

    #[test]
    fn stays_quiet_for_a_run_that_wrote_nothing_renderable_and_no_game_code() {
        let root = root();
        mkdir(&root, "docs");
        let guard = guard_for(&root);
        wrote(&guard, &root.join("docs/notes.md"));
        wrote(&guard, &root.join("Tools/Helper.cs"));
        call(
            &guard,
            "unity_playmode_verify",
            &obj([("captureFrames", 12.0.into())]),
        );
        lacks(&prompt(&guard), GATE);
        assert_eq!(unmet(&guard), Vec::<String>::new());
    }

    #[test]
    fn the_scene_census_reports_zero_renderers_for_a_scene_that_holds_only_a_bootstrapper() {
        let root = root();
        scene(&root, "Main", "--- !u!1 &1\nGameObject:\n  m_Name: Boot\n");
        assert_eq!(
            count_scene_renderers_impl(&root.path()).unwrap(),
            SceneRendererCensus {
                scenes: 1,
                game_objects: 1,
                renderers: 0
            }
        );
    }

    #[test]
    fn counts_both_sprite_and_mesh_renderers_in_a_scene_that_does_hold_content() {
        let root = root();
        scene(
            &root,
            "KelpFarm",
            "--- !u!1 &11\nGameObject:\n  m_Name: TideCamera\n--- !u!1 &12\nGameObject:\n  m_Name: MarkerFloat\n--- !u!212 &13\nSpriteRenderer:\n--- !u!1 &14\nGameObject:\n  m_Name: Trawler\n--- !u!23 &15\nMeshRenderer:\n",
        );
        assert_eq!(
            count_scene_renderers_impl(&root.path()).unwrap(),
            SceneRendererCensus {
                scenes: 1,
                game_objects: 3,
                renderers: 2
            }
        );
    }
}

mod unmet_delivery {
    use crate::conformance_common::*;

    const SURVEY: &str = "Assets/Modules/SurveyModule";
    const UNRENDERED: &str = "never been observed to render";
    const NOT_RUNNABLE: &str = "not a runnable game";
    const NEVER_STARTED: &str = "never started the game";

    /// A project with module code, so the drawing rules apply at all.
    fn project() -> TempDir {
        let root = root();
        mkdir(&root, &format!("{SURVEY}/Scripts"));
        root
    }

    /// The same project, assembled, tested and with renderers in its scene.
    fn assembled() -> TempDir {
        let root = project();
        write(
            &root,
            &format!("{SURVEY}/Scripts/SurveyModuleConfig.cs"),
            "public class SurveyModuleConfig : ModuleConfig {}",
        );
        write(
            &root,
            &format!("{SURVEY}/Scripts/Survey.asmdef"),
            r#"{"name":"Survey"}"#,
        );
        write(
            &root,
            &format!("{SURVEY}/SurveyModuleConfig.asset"),
            "%YAML 1.1",
        );
        for (dir, name) in [
            ("Tests/Runtime/Survey", "Survey.Tests"),
            ("Tests/Editor/Survey", "Survey.Editor.Tests"),
        ] {
            write(
                &root,
                &format!("{SURVEY}/{dir}/{name}.asmdef"),
                format!("{{\"name\":\"{name}\"}}"),
            );
            write(
                &root,
                &format!("{SURVEY}/{dir}/SurveyTests.cs"),
                "[Test] public void Passes() {}",
            );
        }
        let mut body = GAME_CONFIG_SCENE.to_owned();
        for i in 0..6 {
            body += &format!("\n--- !u!1 &{}\nGameObject:\n  m_Name: Prop{i}", i + 10);
            body += &format!(
                "\n--- !u!212 &{}\nMeshRenderer:\n  m_GameObject: {{fileID: {}}}",
                i + 500,
                i + 10
            );
        }
        scene(&root, "Survey", &body);
        // Art, so [STRADA ASSETS UNSOURCED] has nothing to say.
        write(&root, "Assets/Art/drone.png", "pixels");
        root
    }

    fn frames_of(root: &TempDir, pixels: &[&str]) {
        mkdir(root, "Recordings");
        for (i, content) in pixels.iter().enumerate() {
            frame(root, &format!("Recordings/frame_{i}.png"), content);
        }
    }

    /// A run that wrote module code and never started the game.
    fn run_that_never_played(root: &TempDir) -> StradaConformanceGuard {
        let guard = guard_for(root);
        wrote(&guard, &root.join(&format!("{SURVEY}/Scripts/Survey.cs")));
        guard
    }

    /// A run that wrote module code and played the game.
    fn run_that_played(root: &TempDir) -> StradaConformanceGuard {
        let guard = run_that_never_played(root);
        call(
            &guard,
            "unity_playmode_verify",
            &obj([("captureFrames", 60.0.into())]),
        );
        guard
    }

    #[test]
    fn reports_identical_frames_as_undelivered() {
        let root = project();
        frames_of(&root, &["same-pixels"; 60]);
        each_contains(&unmet(&run_that_played(&root)), &[UNRENDERED, NOT_RUNNABLE]);
    }

    #[test]
    fn reports_a_game_that_was_played_but_captured_nothing() {
        let root = project();
        each_contains(
            &unmet(&run_that_played(&root)),
            &["no frame has ever been captured", NOT_RUNNABLE],
        );
    }

    #[test]
    fn says_nothing_once_the_frames_actually_differ_and_the_scene_holds_renderers() {
        let root = assembled();
        frames_of(&root, &["one", "two", "three"]);
        assert_eq!(unmet(&run_that_played(&root)), Vec::<String>::new());
    }

    #[test]
    fn still_objects_when_frame_variety_is_overlay_level() {
        let root = assembled();
        // 2 distinct of 10 = 20% — below the 25% substantive-variety bar.
        let mut frames = vec!["same"; 9];
        frames.push("diff");
        frames_of(&root, &frames);
        each_contains(&unmet(&run_that_played(&root)), &["vary too little"]);
    }

    #[test]
    fn does_not_blame_the_picture_for_a_run_that_never_played_the_game() {
        let root = project();
        let found = unmet(&run_that_never_played(&root));
        lacks(&found.join(" "), UNRENDERED);
        each_contains(&found, &[NOT_RUNNABLE]);
    }

    #[test]
    fn stays_silent_for_a_run_that_wrote_no_game_code_at_all() {
        let root = project();
        let guard = guard_for(&root);
        played(&guard);
        assert_eq!(unmet(&guard), Vec::<String>::new());
    }

    #[test]
    fn still_reports_after_the_gate_has_spent_every_ask() {
        let root = assembled();
        frames_of(&root, &["same-pixels"; 60]);
        let guard = run_that_played(&root);
        // The gate must actually be the one being asked.
        has(&prompt(&guard), "NOTHING DRAWN");
        for _ in 0..4 {
            read(&guard, &root.join("x.cs"));
            prompt(&guard);
        }
        lacks(&prompt(&guard), "NOTHING DRAWN");
        assert_eq!(unmet(&guard).len(), 1);
    }

    #[test]
    fn does_not_count_as_delivered() {
        let root = assembled();
        let guard = run_that_never_played(&root);
        has(&prompt(&guard), "GAME NEVER RUN");
        each_contains(&unmet(&guard), &[NEVER_STARTED]);
    }

    #[test]
    fn still_reports_after_the_never_run_gate_has_spent_every_ask() {
        let root = assembled();
        let guard = run_that_never_played(&root);
        for _ in 0..4 {
            read(&guard, &root.join("x.cs"));
            prompt(&guard);
        }
        lacks(&prompt(&guard), "GAME NEVER RUN");
        each_contains(&unmet(&guard), &[NEVER_STARTED]);
    }

    #[test]
    fn delivers_a_sprint_that_built_and_ran_its_own_work_though_the_gdd_schedules_more() {
        let root = assembled();
        write(
            &root,
            "docs/GDD.md",
            "# Cave Survey — design\n\n## Later milestones\n\nPlanned after the first playable; none of these belongs to the current sprint.\n\n| When | Feature |\n| ---- | ------- |\n| Milestone 5 | Echo Beacon |\n| Milestone 3 | Rope Bridge |\n| Milestone 5 | Bat Swarm |\n",
        );
        frames_of(&root, &["one", "two", "three"]);
        let guard = run_that_played(&root);

        // The schedule is really read, and its later features really have no art.
        let ask = prompt(&guard);
        has(&ask, "[STRADA ELEMENT ASSETS MISSING]");
        for feature in ["Echo Beacon", "Rope Bridge", "Bat Swarm"] {
            has(&ask, feature);
        }
        assert_eq!(unmet(&guard), Vec::<String>::new());
    }
}
