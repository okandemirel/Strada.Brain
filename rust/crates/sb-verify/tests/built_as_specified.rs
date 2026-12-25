//! `agents/autonomy/built-as-specified.test.ts`. Every fixture is invented, in a file shape
//! Unity itself would read.

#![allow(clippy::unwrap_used)]

mod built_common;

use built_common::*;
use sb_replay::TempDir;
use sb_verify::agents::autonomy::built_as_specified::*;
use sb_verify::unity::project_fs::{Matcher, SceneWiringIo};

fn camera(orthographic: u8) -> String {
    format!(
        "--- !u!20 &900\nCamera:\n  m_Enabled: 1\n  orthographic: {orthographic}\n  orthographic size: 5\n"
    )
}

fn instance_at(guid: &str, id: u32) -> String {
    format!(
        "--- !u!1001 &{id}\nPrefabInstance:\n  m_ObjectHideFlags: 0\n  m_Modification:\n    m_Modifications: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {guid}, type: 3}}\n"
    )
}

fn instance(guid: &str) -> String {
    instance_at(guid, 1001)
}

/// A prefab whose `SpriteRenderer` binds a real project sprite.
fn art_prefab(sprite: &str) -> String {
    format!(
        "{HEADER}--- !u!1 &7\nGameObject:\n  m_Name: Tent\n\
--- !u!212 &8\nSpriteRenderer:\n  m_Enabled: 1\n  m_Materials:\n  - {{fileID: 2100000, guid: aaaabbbbccccddddeeeeffff00001111, type: 2}}\n\
\x20 m_Sprite: {{fileID: 21300000, guid: {sprite}, type: 3}}\n"
    )
}

/// A prefab whose renderers are Unity built-ins only (Cube + Default-Material).
fn primitive_prefab() -> String {
    format!(
        "{HEADER}--- !u!1 &7\nGameObject:\n  m_Name: Signpost\n\
--- !u!33 &9\nMeshFilter:\n  m_Mesh: {{fileID: 10202, guid: 0000000000000000e000000000000000, type: 0}}\n\
--- !u!23 &8\nMeshRenderer:\n  m_Enabled: 1\n  m_Materials:\n  - {{fileID: 10303, guid: 0000000000000000f000000000000000, type: 0}}\n"
    )
}

/// `n.repeat(32)`.
fn g(n: &str) -> String {
    n.repeat(32)
}

const ENTRY: &str = "Assets/Scenes/Entry.unity";
const PREFAB_GUID: &str = "11111111111111111111111111111111";
const SPRITE_GUID: &str = "22222222222222222222222222222222";
const SCENE_GUID: &str = "5ce5e5e5e5e5e5e5e5e5e5e5e5e5e5e5";

fn entry_settings(root: &TempDir) {
    build_settings(root, &[(ENTRY, true)]);
}

/// The Tent prefab and the sprite it binds.
fn tent(root: &TempDir) {
    put(
        root,
        "Assets/Prefabs/Tent.prefab",
        art_prefab(SPRITE_GUID),
        PREFAB_GUID,
    );
    put(root, "Assets/Art/tent.png", "pixels", SPRITE_GUID);
}

/// A scene that places one sprite renderer bound to project art.
fn bound_sprite_project(root: &TempDir, sprite: &str) {
    entry_settings(root);
    put(
        root,
        ENTRY,
        format!("{HEADER}{}{}", camera(0), instance(PREFAB_GUID)),
        SCENE_GUID,
    );
    put(
        root,
        "Assets/Prefabs/Tent.prefab",
        art_prefab(sprite),
        PREFAB_GUID,
    );
}

fn names(scenes: &[SceneStructure]) -> Vec<&str> {
    scenes.iter().map(|s| s.scene.as_str()).collect()
}

fn inventory(prefabs: usize, sprites: usize, placeholder_sprites: usize) -> ArtInventory {
    ArtInventory {
        prefabs,
        sprites,
        placeholder_sprites,
        ..ArtInventory::default()
    }
}

struct ExistsAndRead;

impl SceneWiringIo for ExistsAndRead {
    fn list_files(&self, _dir: &str, _matches: Option<&Matcher<'_>>) -> Vec<String> {
        Vec::new()
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        std::fs::read_to_string(path)
    }

    fn exists(&self, path: &str) -> bool {
        std::path::Path::new(path).exists()
    }
}

#[test]
fn returns_enabled_scenes_in_build_order_and_drops_disabled_ones() {
    let root = project();
    build_settings(
        &root,
        &[
            (ENTRY, true),
            ("Assets/Scenes/Old.unity", false),
            ("Assets/Scenes/Extra.unity", true),
        ],
    );
    assert_eq!(
        read_enabled_build_scenes(&root.path(), &ExistsAndRead).unwrap(),
        [ENTRY, "Assets/Scenes/Extra.unity"]
    );
}

#[test]
fn recognises_unitys_generated_test_scene_and_tests_editor_folders_only() {
    let is = |p: &str| is_scaffolding_scene(p).unwrap();
    assert!(is("Assets/InitTestScene0e93b2d6-71fa.unity"));
    assert!(is("Assets/Tests/Runtime/Probe.unity"));
    assert!(is("Assets/Editor/Bake.unity"));
    // Never a name list: renaming an empty scene must not excuse it.
    assert!(!is("Assets/Scenes/Scratch.unity"));
    assert!(!is("Assets/Scenes/RouteSmokeCheck.unity"));
}

#[test]
fn refuses_a_delivery_that_places_nothing_builds_primitives_in_code_and_leaves_art_unbound() {
    let root = project();
    build_settings(
        &root,
        &[
            ("Assets/Scenes/Observatory.unity", true),
            ("Assets/Tests/Runtime/Smoke.unity", true),
        ],
    );
    put(
        &root,
        "Assets/Scenes/Observatory.unity",
        format!(
            "{HEADER}{}--- !u!114 &500\nMonoBehaviour:\n  _roster: {{fileID: 11400000, guid: c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0, type: 2}}\n",
            camera(0)
        ),
        SCENE_GUID,
    );
    put(
        &root,
        "Assets/Tests/Runtime/Smoke.unity",
        format!("{HEADER}{}", camera(0)),
        "5cf5f5f5f5f5f5f5f5f5f5f5f5f5f5f5",
    );
    put(
        &root,
        "Assets/Settings/ObservatoryRoster.asset",
        format!(
            "{HEADER}--- !u!114 &11400000\nMonoBehaviour:\n\
\x20 _telescope: {{fileID: 7, guid: 11111111111111111111111111111111, type: 3}}\n\
\x20 _sextant: {{fileID: 7, guid: 77777777777777777777777777777777, type: 3}}\n"
        ),
        "c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0",
    );
    put(
        &root,
        "Assets/Prefabs/Telescope.prefab",
        art_prefab(&g("2")),
        &g("1"),
    );
    put(&root, "Assets/Art/telescope.png", "pixels", &g("2"));
    put(
        &root,
        "Assets/Prefabs/Sextant.prefab",
        art_prefab(&g("8")),
        &g("7"),
    );
    put(&root, "Assets/Art/sextant.png", "pixels", &g("8"));
    put(
        &root,
        "Assets/Prefabs/Orrery.prefab",
        art_prefab(&g("4")),
        &g("3"),
    );
    put(&root, "Assets/Art/Models/Dome.fbx", "binary", &g("5"));
    put(&root, "Assets/Art/orrery.png", "pixels", &g("4"));
    put(
        &root,
        "Assets/Scripts/LensGrinder.cs",
        "public class LensGrinder { void Grind() { GameObject.CreatePrimitive(PrimitiveType.Capsule); GameObject.CreatePrimitive(PrimitiveType.Cylinder); } }",
        &g("6"),
    );

    let report = assess(&root);

    let text = refusal(&report);
    for part in [
        "render NOTHING",
        "Assets/Scenes/Observatory.unity",
        "0 world renderer components",
        "Assets/Prefabs/Orrery.prefab",
        "Assets/Art/Models/Dome.fbx",
        "GameObject.CreatePrimitive",
        "unity_bind_sprite",
        "unity_place_prefab",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert_eq!(report.shipped_renderers, 0);
    assert_eq!(
        names(&report.shipped_scenes),
        ["Assets/Scenes/Observatory.unity"]
    );
    let unbound = |p: &str| report.unbound_prefabs.iter().any(|u| u == p);
    assert!(!unbound("Assets/Prefabs/Telescope.prefab"));
    assert!(!unbound("Assets/Prefabs/Sextant.prefab"));
    assert_eq!(report.referenced_only_renderers, 2);
    assert!(unbound("Assets/Prefabs/Orrery.prefab"));
    assert_eq!(report.primitive_scripts, ["Assets/Scripts/LensGrinder.cs"]);
}

#[test]
fn refuses_when_every_placed_renderer_is_a_unity_built_in_and_art_sits_unbound() {
    let root = project();
    entry_settings(&root);
    put(
        &root,
        ENTRY,
        format!("{HEADER}{}{}", camera(0), instance(PREFAB_GUID)),
        SCENE_GUID,
    );
    put(
        &root,
        "Assets/Prefabs/Signpost.prefab",
        primitive_prefab(),
        PREFAB_GUID,
    );
    put(
        &root,
        "Assets/Prefabs/Tent.prefab",
        art_prefab(SPRITE_GUID),
        &g("3"),
    );
    put(&root, "Assets/Art/tent.png", "pixels", SPRITE_GUID);

    let report = assess(&root);

    assert_eq!(report.shipped_renderers, 1);
    assert_eq!(report.shipped_project_refs, 0);
    assert_eq!(report.shipped_built_in_refs, 2);
    let text = refusal(&report);
    for part in [
        "Every renderer the shipped scenes have is a Unity built-in",
        "Default-Material",
        "built-in Cube mesh",
        "Assets/Prefabs/Tent.prefab",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

#[test]
fn passes_a_scene_that_places_prefabs_binding_real_project_art() {
    let root = project();
    entry_settings(&root);
    put(
        &root,
        ENTRY,
        format!("{HEADER}{}{}", camera(1), instance(PREFAB_GUID)),
        SCENE_GUID,
    );
    tent(&root);

    let report = assess(&root);

    assert_eq!(report.refusal, None);
    assert_eq!(report.shipped_renderers, 1);
    assert_eq!(report.shipped_sprite_renderers, 1);
    assert_eq!(report.shipped_project_refs, 2); // the sprite and its material
    assert!(report.unbound_prefabs.is_empty());
    assert!(
        report
            .disclosures
            .join("\n")
            .contains("Shipped scenes PLACE 1 renderer component")
    );
}

#[test]
fn passes_a_project_with_no_art_at_all_and_records_why_no_claim_is_possible() {
    let root = project();
    entry_settings(&root);
    put(&root, ENTRY, format!("{HEADER}{}", camera(0)), SCENE_GUID);

    let report = assess(&root);

    assert_eq!(report.refusal, None);
    assert_eq!(report.art_inventory, inventory(0, 0, 0));
    let disclosures = report.disclosures.join("\n");
    assert!(disclosures.contains("no prefabs, imported models or sprite textures at all"));
    // A skipped claim must not read like a passed one.
    assert!(disclosures.contains("Shipped scenes PLACE 0 renderer components"));
}

#[test]
fn never_triggers_on_test_scaffolding() {
    let root = project();
    build_settings(
        &root,
        &[
            (ENTRY, true),
            ("Assets/InitTestScene0e93b2d6-71fa-4c08.unity", true),
            ("Assets/Tests/Runtime/BootFixture.unity", true),
        ],
    );
    put(
        &root,
        ENTRY,
        format!("{HEADER}{}{}", camera(0), instance(PREFAB_GUID)),
        SCENE_GUID,
    );
    put(
        &root,
        "Assets/InitTestScene0e93b2d6-71fa-4c08.unity",
        format!("{HEADER}{}", camera(0)),
        "5cf5f5f5f5f5f5f5f5f5f5f5f5f5f5f5",
    );
    put(
        &root,
        "Assets/Tests/Runtime/BootFixture.unity",
        format!("{HEADER}{}", camera(0)),
        "5cd5d5d5d5d5d5d5d5d5d5d5d5d5d5d5",
    );
    tent(&root);
    put(
        &root,
        "Assets/Tests/Runtime/Fixture.prefab",
        art_prefab(&g("4")),
        &g("7"),
    );
    put(
        &root,
        "Assets/Editor/SceneBaker.cs",
        "class SceneBaker { void Bake() { GameObject.CreatePrimitive(PrimitiveType.Cube); } }",
        &g("8"),
    );
    put(
        &root,
        "Assets/Tests/Runtime/PlayTest.cs",
        "class PlayTest { void T() { GameObject.CreatePrimitive(PrimitiveType.Sphere); } }",
        &g("9"),
    );

    let report = assess(&root);

    assert_eq!(report.refusal, None);
    let scaffolding: Vec<&str> = report
        .scenes
        .iter()
        .filter(|s| s.scaffolding)
        .map(|s| s.scene.as_str())
        .collect();
    assert_eq!(
        scaffolding,
        [
            "Assets/InitTestScene0e93b2d6-71fa-4c08.unity",
            "Assets/Tests/Runtime/BootFixture.unity"
        ]
    );
    assert_eq!(names(&report.shipped_scenes), [ENTRY]);
    assert!(report.unbound_prefabs.is_empty());
    assert!(report.primitive_scripts.is_empty());
}

#[test]
fn does_not_count_a_commented_out_create_primitive() {
    let root = project();
    entry_settings(&root);
    put(
        &root,
        ENTRY,
        format!("{HEADER}{}{}", camera(0), instance(PREFAB_GUID)),
        SCENE_GUID,
    );
    tent(&root);
    put(
        &root,
        "Assets/Scripts/Dead.cs",
        "class Dead {\n  // GameObject.CreatePrimitive(PrimitiveType.Cube);\n  /* PrimitiveType.Sphere */\n}",
        &g("6"),
    );
    assert!(assess(&root).primitive_scripts.is_empty());
}

#[test]
fn records_a_missing_assets_directory_instead_of_reporting_a_clean_project() {
    let root = bare();
    let report = assess(&root);
    assert!(!report.measured);
    assert_eq!(report.refusal, None);
    assert!(
        report
            .incomplete
            .join("\n")
            .contains("no Assets/ directory")
    );
}

#[test]
fn records_a_scene_that_is_in_the_build_list_but_not_on_disk() {
    let root = project();
    build_settings(&root, &[("Assets/Scenes/Gone.unity", true)]);
    let report = assess(&root);
    assert!(
        report
            .incomplete
            .join("\n")
            .contains("Assets/Scenes/Gone.unity is enabled in Build Settings")
    );
    assert_eq!(report.refusal, None);
}

#[test]
fn records_that_the_file_walk_was_truncated() {
    let root = project();
    entry_settings(&root);
    put(&root, ENTRY, format!("{HEADER}{}", camera(0)), SCENE_GUID);
    tent(&root);

    let incomplete = assess_with(&root, &budget(2)).incomplete.join("\n");
    assert!(
        incomplete.contains("scene-and-script walk returned its maximum of 2 files"),
        "{incomplete}"
    );
    assert!(
        incomplete.contains("the art walk returned its maximum of 2 files"),
        "{incomplete}"
    );
}

#[test]
fn records_that_no_scene_is_enabled_rather_than_passing_silently() {
    let root = project();
    build_settings(&root, &[(ENTRY, false)]);
    let report = assess(&root);
    assert!(
        report
            .incomplete
            .join("\n")
            .contains("lists no ENABLED scene")
    );
    assert_eq!(report.refusal, None);
}

#[test]
fn names_how_empty_the_entry_scene_is() {
    let root = project();
    entry_settings(&root);
    put(
        &root,
        ENTRY,
        format!(
            "{HEADER}--- !u!1 &100\nGameObject:\n  m_Name: MainCamera\n{}\
--- !u!1 &150\nGameObject:\n  m_Name: Sun\n--- !u!108 &151\nLight:\n  m_Enabled: 1\n  m_Type: 1\n\
--- !u!1 &200\nGameObject:\n  m_Name: Bootstrap\n\
--- !u!114 &201\nMonoBehaviour:\n  m_Script: {{fileID: 11500000, guid: 703ceb5289d5847f5800cd363a983966, type: 3}}\n\
\x20 m_EditorClassIdentifier: Strada.Core::Strada.Core.Bootstrap.GameBootstrapper\n",
            camera(0)
        ),
        SCENE_GUID,
    );
    tent(&root);

    let report = assess(&root);
    let entry = &report.scenes[0];
    assert_eq!(entry.game_objects, 3);
    assert_eq!(entry.prefab_instances, 0);
    assert_eq!(entry.scripts, ["GameBootstrapper"]);

    assert!(
        refusal(&report)
            .contains("3 GameObjects, 0 placed prefab instances, script GameBootstrapper")
    );
    assert!(report.disclosures.join("\n").contains(
        "The entry scene Assets/Scenes/Entry.unity holds 3 GameObjects, 0 placed prefab instances, script GameBootstrapper."
    ));
}

#[test]
fn counts_the_scenes_own_objects() {
    let root = project();
    entry_settings(&root);
    put(
        &root,
        ENTRY,
        format!(
            "{HEADER}--- !u!1 &100\nGameObject:\n  m_Name: Root\n{}",
            instance(PREFAB_GUID)
        ),
        SCENE_GUID,
    );
    tent(&root);

    let report = assess(&root);
    assert_eq!(report.scenes[0].game_objects, 1);
    assert_eq!(report.scenes[0].prefab_instances, 1);
}

#[test]
fn refuses_when_the_sprite_art_is_overwhelmingly_flat_shapes() {
    let root = project();
    bound_sprite_project(&root, "a0000000000000000000000000000000");
    put(
        &root,
        "Assets/Art/Generated/Tent.png",
        png(56, 56, "flat"),
        "a0000000000000000000000000000000",
    );
    let flat_props: Vec<String> = [
        "Awning",
        "Cistern",
        "Compass",
        "DateBasket",
        "Hourglass",
        "IndigoRug",
        "Saddlebag",
        "SaltBlock",
        "SilkBolt",
        "SpiceJar",
        "Waterskin",
    ]
    .iter()
    .map(|name| format!("Assets/Art/Props/{name}.png"))
    .collect();
    for (i, rel) in flat_props.iter().enumerate() {
        put(&root, rel, png(56, 56, "flat"), &format!("b{:0>31}", i + 1));
    }
    put(
        &root,
        "Assets/Art/Real/Hero.png",
        png(56, 56, "noise"),
        "c0000000000000000000000000000000",
    );

    let report = assess(&root);

    assert_eq!(report.art_inventory, inventory(1, 13, 12));
    assert!(
        !report
            .placeholder_sprite_paths
            .iter()
            .any(|p| p == "Assets/Art/Real/Hero.png")
    );
    let text = refusal(&report);
    assert!(
        text.contains("placeholder art: 12 of 13 sprite textures"),
        "{text}"
    );
    assert!(text.contains("SAME name and the SAME path as the placeholder file"));
    assert!(
        report
            .disclosures
            .join("\n")
            .contains("1 are real art already (newest first: Assets/Art/Real/Hero.png)")
    );
    let named: Vec<&String> = report
        .placeholder_sprite_paths
        .iter()
        .skip(1)
        .take(3)
        .collect();
    assert_eq!(named.len(), 3);
    for rel in named {
        assert!(flat_props.contains(rel), "{rel}");
        assert!(text.contains(rel.as_str()), "{rel}");
    }
    assert!(text.contains("unity_generate_sprite"));
    assert!(text.contains("unity_my_assets_cloud"));
}

#[test]
fn names_the_placeholders_a_shipped_scene_binds_first() {
    let root = project();
    bound_sprite_project(&root, "a0000000000000000000000000000000");
    put(
        &root,
        "Assets/Art/tent.png",
        png(56, 56, "flat"),
        "a0000000000000000000000000000000",
    );
    for i in 1..=11 {
        put(
            &root,
            &format!("Assets/Art/Glyphs/Glyph_{i}.png"),
            png(56, 56, "flat"),
            &format!("b{i:0>31}"),
        );
    }
    let report = assess(&root);
    assert_eq!(report.bound_placeholder_sprites, 1);
    assert_eq!(report.placeholder_sprite_paths[0], "Assets/Art/tent.png");
    let text = refusal(&report);
    assert!(
        text.contains("1 of them are bound into the shipped scenes"),
        "{text}"
    );
    assert!(text.contains("do not wire more placeholders"));
    let tent_at = text
        .find("Assets/Art/tent.png")
        .expect("the bound one is named");
    assert!(tent_at < text.find("Glyph_").expect("glyphs are named"));
}

#[test]
fn only_discloses_when_the_placeholders_are_a_minority() {
    let root = project();
    bound_sprite_project(&root, "a0000000000000000000000000000000");
    put(
        &root,
        "Assets/Art/Real/Tent.png",
        png(56, 56, "noise"),
        "a0000000000000000000000000000000",
    );
    for i in 1..=8 {
        put(
            &root,
            &format!("Assets/Art/Real/Hero_{i}.png"),
            png(56, 56, "noise"),
            &format!("c{i:0>31}"),
        );
    }
    put(
        &root,
        "Assets/Art/Generated/Marker.png",
        png(56, 56, "flat"),
        "d0000000000000000000000000000000",
    );

    let report = assess(&root);

    assert_eq!(report.refusal, None);
    assert_eq!(report.art_inventory.placeholder_sprites, 1);
    assert!(
        report
            .disclosures
            .join("\n")
            .contains("1 of the 10 sprite textures are placeholder-grade")
    );
}

#[test]
fn does_not_call_a_small_or_unreadable_set_placeholder_art() {
    let root = project();
    bound_sprite_project(&root, "a0000000000000000000000000000000");
    put(
        &root,
        "Assets/Art/Generated/Tent.png",
        png(56, 56, "flat"),
        "a0000000000000000000000000000000",
    );
    put(
        &root,
        "Assets/Art/junk.png",
        "pixels",
        "e0000000000000000000000000000000",
    );

    let report = assess(&root);

    assert_eq!(report.refusal, None);
    assert_eq!(report.art_inventory, inventory(1, 2, 1));
}

#[test]
fn counts_clips_duplicates_by_content_and_blips_and_says_so() {
    let root = project();
    bound_sprite_project(&root, "a0000000000000000000000000000000");
    put(
        &root,
        "Assets/Art/Real/Tent.png",
        png(56, 56, "noise"),
        "a0000000000000000000000000000000",
    );
    put(
        &root,
        "Assets/Audio/chisel_strike.wav",
        wav(1.5, 5),
        "d1000000000000000000000000000000",
    );
    put(
        &root,
        "Assets/Audio/chisel_strike_b.wav",
        wav(1.5, 5),
        "d2000000000000000000000000000000",
    );
    put(
        &root,
        "Assets/Audio/quarry_rumble.wav",
        wav(4.0, 9),
        "d3000000000000000000000000000000",
    );
    put(
        &root,
        "Assets/Audio/bell_ping.wav",
        wav(0.3, 2),
        "d4000000000000000000000000000000",
    );
    put(
        &root,
        "Assets/Audio/crowd.mp3",
        "ID3 not really",
        "d5000000000000000000000000000000",
    );

    let report = assess(&root);

    assert_eq!(report.art_inventory.audio, 5);
    assert_eq!(report.art_inventory.duplicate_audio, 1);
    assert_eq!(report.art_inventory.short_audio, 1);
    let line = report
        .disclosures
        .iter()
        .find(|d| d.starts_with("Project audio"))
        .unwrap();
    for part in [
        "5 clips, 4 distinct by content",
        "chisel_strike_b.wav = Assets/Audio/chisel_strike.wav",
        "1 shorter than 0.5s",
        "bell_ping.wav",
    ] {
        assert!(line.contains(part), "{part}: {line}");
    }
}

#[test]
fn says_when_there_is_no_audio_at_all() {
    let root = project();
    bound_sprite_project(&root, "a0000000000000000000000000000000");
    put(
        &root,
        "Assets/Art/Real/Tent.png",
        png(56, 56, "noise"),
        "a0000000000000000000000000000000",
    );
    assert!(
        assess(&root)
            .disclosures
            .iter()
            .any(|d| d == "Project audio: no audio clips under Assets/ at all.")
    );
}

const WORLD_CS: &str = "class W { void B() { GameObject.CreatePrimitive(PrimitiveType.Cube); GameObject.CreatePrimitive(PrimitiveType.Sphere); } }";

/// A scene holding `body` after an orthographic-off camera, listed as the entry scene.
fn scene_project(body: &str) -> TempDir {
    let root = project();
    entry_settings(&root);
    put(
        &root,
        ENTRY,
        format!("{HEADER}{}{body}", camera(0)),
        &g("5"),
    );
    root
}

fn refused_nothing(root: &TempDir) {
    let report = assess(root);
    assert!(
        refusal(&report).contains("render NOTHING"),
        "{}",
        refusal(&report)
    );
}

#[test]
fn a_hud_canvas_renderer_does_not_lift_the_refusal() {
    let root = scene_project(
        "--- !u!1 &30\nGameObject:\n  m_Name: Score\n--- !u!222 &31\nCanvasRenderer:\n  m_GameObject: {fileID: 30}\n",
    );
    put(
        &root,
        "Assets/Prefabs/Tent.prefab",
        art_prefab(&g("2")),
        &g("1"),
    );
    put(&root, "Assets/Art/tent.png", "pixels", &g("2"));
    put(&root, "Assets/Scripts/World.cs", WORLD_CS, &g("6"));
    let report = assess(&root);
    assert_eq!(report.shipped_renderers, 1);
    assert_eq!(report.shipped_world_renderers, 0);
    assert!(refusal(&report).contains("render NOTHING"));
    assert!(refusal(&report).contains("1 UI CanvasRenderer/VideoPlayer do not count"));
}

/// `count` canvases, each with a sprite reference to `sprite` or bare.
fn canvases(count: u32, name: &str, sprite: Option<&str>) -> String {
    (0..count)
        .map(|i| {
            let mut one = format!(
                "--- !u!1 &{}\nGameObject:\n  m_Name: {name}{i}\n--- !u!222 &{}\nCanvasRenderer:\n  m_GameObject: {{fileID: {}}}\n",
                40 + i,
                80 + i,
                40 + i
            );
            if let Some(guid) = sprite {
                one += &format!(
                    "--- !u!114 &{}\nMonoBehaviour:\n  m_GameObject: {{fileID: {}}}\n  m_Sprite: {{fileID: 21300000, guid: {guid}, type: 3}}\n",
                    120 + i,
                    40 + i
                );
            }
            one
        })
        .collect()
}

#[test]
fn a_ui_driven_game_is_not_renders_nothing() {
    let cards = canvases(12, "Card", Some(&g("2")));
    let root = scene_project(&cards);
    put(&root, "Assets/Art/card.png", "pixels", &g("2"));
    let report = assess(&root);
    assert_eq!(report.shipped_world_renderers, 0);
    assert_eq!(report.shipped_renderers, 12);
    assert_eq!(report.refusal, None);

    // Bare renderers with NOTHING in them are not a game.
    let empty = scene_project(&canvases(12, "Blank", None));
    put(&empty, "Assets/Art/unused.png", "pixels", &g("2"));
    refused_nothing(&empty);

    // Canvases over engine primitives are still a HUD over a world nobody made.
    let with_primitives = scene_project(&cards);
    put(
        &with_primitives,
        "Assets/Prefabs/Tent.prefab",
        art_prefab(&g("2")),
        &g("1"),
    );
    put(&with_primitives, "Assets/Art/thing.png", "pixels", &g("2"));
    put(
        &with_primitives,
        "Assets/Scripts/World.cs",
        WORLD_CS,
        &g("6"),
    );
    refused_nothing(&with_primitives);
}

fn movie_and_cover(root: &TempDir) {
    put(root, "Assets/Movies/Intro.mp4", "movie-bytes", &g("9"));
    put(root, "Assets/Art/Cover.png", "pixels", &g("8"));
}

fn video_clip_line() -> String {
    format!(
        "  m_VideoClip: {{fileID: 32900000, guid: {}, type: 3}}\n",
        g("9")
    )
}

#[test]
fn a_dangling_sprite_guid_is_not_a_ui_binding_and_a_bound_movie_is_the_picture() {
    let dangling = scene_project(&canvases(3, "Card", Some(&g("f"))));
    put(&dangling, "Assets/Art/unbound.png", "pixels", &g("2"));
    refused_nothing(&dangling);

    let video = scene_project(&format!(
        "--- !u!1 &30\nGameObject:\n  m_Name: Screen\n--- !u!328 &31\nVideoPlayer:\n  m_GameObject: {{fileID: 30}}\n{}",
        video_clip_line()
    ));
    movie_and_cover(&video);
    let report = assess(&video);
    assert_eq!(
        report.scenes[0].video_clips_bound,
        ["Assets/Movies/Intro.mp4"]
    );
    assert_eq!(report.refusal, None);
}

/// A video player on an object with `active`, itself `enabled`.
fn video_scene(active: &str, enabled: &str) -> String {
    format!(
        "--- !u!1 &30\nGameObject:\n  m_Name: Screen\n  m_IsActive: {active}\n\
--- !u!328 &31\nVideoPlayer:\n  m_GameObject: {{fileID: 30}}\n  m_Enabled: {enabled}\n{}",
        video_clip_line()
    )
}

fn video_project(body: &str) -> TempDir {
    let root = scene_project(body);
    movie_and_cover(&root);
    root
}

/// An object `id` with its transform, under the transform `father`.
fn object(id: u32, name: &str, active: u8, transform: u32, father: u32) -> String {
    format!(
        "--- !u!1 &{id}\nGameObject:\n  m_Name: {name}\n  m_IsActive: {active}\n--- !u!4 &{transform}\nTransform:\n  m_GameObject: {{fileID: {id}}}\n  m_Father: {{fileID: {father}}}\n"
    )
}

fn player_on_30() -> String {
    format!(
        "--- !u!328 &31\nVideoPlayer:\n  m_GameObject: {{fileID: 30}}\n  m_Enabled: 1\n{}",
        video_clip_line()
    )
}

#[test]
fn an_orphaned_meta_does_not_resolve_a_sprite_and_a_switched_off_video_is_not_the_picture() {
    let intro = ["Assets/Movies/Intro.mp4"];
    let orphaned = scene_project(&canvases(3, "Card", Some(&g("f"))));
    put(&orphaned, "Assets/Art/unbound.png", "pixels", &g("2"));
    // Only the sidecar, never the asset.
    write(
        &orphaned,
        "Assets/Art/missing.png.meta",
        format!("guid: {}\n", g("f")),
    );
    let report = assess(&orphaned);
    assert_eq!(report.scenes[0].resolved_art_refs, 0);
    assert!(refusal(&report).contains("render NOTHING"));

    // Each switch ALONE is enough.
    for (active, enabled) in [("1", "0"), ("0", "1")] {
        let off = assess(&video_project(&video_scene(active, enabled)));
        assert!(
            off.scenes[0].video_clips_bound.is_empty(),
            "{active} {enabled}"
        );
        assert!(
            refusal(&off).contains("render NOTHING"),
            "{active} {enabled}"
        );
    }

    // An inactive ANCESTOR switches the child off too.
    let parent_off = assess(&video_project(&format!(
        "{}{}{}",
        object(40, "Root", 0, 41, 0),
        object(30, "Screen", 1, 32, 41),
        player_on_30()
    )));
    assert!(parent_off.scenes[0].video_clips_bound.is_empty());
    assert!(refusal(&parent_off).contains("render NOTHING"));

    // A disabled player the game's own code enables is an FMV game.
    let scripted = video_project(&video_scene("1", "0"));
    put(
        &scripted,
        "Assets/Scripts/MovieBoot.cs",
        "using UnityEngine.Video; class MovieBoot { public VideoPlayer movie; void Start() { movie.enabled = true; movie.Play(); } }",
        &g("7"),
    );
    let report = assess(&scripted);
    assert_eq!(report.scenes[0].video_clips_bound, intro);
    assert_eq!(report.refusal, None);

    // An unrelated inactive object disables nothing.
    let bystander = assess(&video_project(&format!(
        "{}{}{}",
        object(50, "DebugPanel", 0, 51, 0),
        object(30, "Screen", 1, 32, 0),
        player_on_30()
    )));
    assert_eq!(bystander.scenes[0].video_clips_bound, intro);
    assert_eq!(bystander.refusal, None);

    // UNRELATED code does not authenticate it.
    let unrelated = video_project(&video_scene("1", "0"));
    put(
        &unrelated,
        "Assets/Scripts/Sound.cs",
        "using UnityEngine.Video; class Sound { VideoPlayer unused; AudioSource audio; void Boom() { audio.Play(); } }",
        &g("6"),
    );
    assert!(assess(&unrelated).scenes[0].video_clips_bound.is_empty());

    // A controller split across two partial-class files does.
    let split = video_project(&video_scene("1", "0"));
    put(
        &split,
        "Assets/Scripts/MovieBoot.Fields.cs",
        "using UnityEngine.Video; partial class MovieBoot { [SerializeField] private VideoPlayer movie; }",
        &g("6"),
    );
    put(
        &split,
        "Assets/Scripts/MovieBoot.Start.cs",
        "partial class MovieBoot { void Start() { movie.enabled = true; movie.Play(); } }",
        &g("7"),
    );
    assert_eq!(assess(&split).scenes[0].video_clips_bound, intro);

    // …and the enabled one still is the picture.
    let on = video_project(&format!(
        "--- !u!1 &30\nGameObject:\n  m_Name: Screen\n  m_IsActive: 1\n{}",
        player_on_30()
    ));
    assert_eq!(assess(&on).refusal, None);
}

#[test]
fn flat_artwork_the_gdd_asked_for_is_a_style() {
    let root = project();
    bound_sprite_project(&root, "a0000000000000000000000000000000");
    put(
        &root,
        "Assets/Art/Generated/Card.png",
        png(56, 56, "flat"),
        "a0000000000000000000000000000000",
    );
    for i in 1..=11 {
        put(
            &root,
            &format!("Assets/Art/Cards/Card_{i}.png"),
            png(56, 56, "flat"),
            &format!("b{i:0>31}"),
        );
    }
    assert!(refusal(&assess(&root)).contains("placeholder art"));
    let asked = assess_with(
        &root,
        &directed(
            "A minimalist geometric look: solid colour shapes, no gradients, no texture detail anywhere.",
        ),
    );
    assert!(
        !asked
            .refusal
            .as_deref()
            .unwrap_or("")
            .contains("placeholder art")
    );
    assert!(asked.disclosures.join(" ").contains("placeholder-grade"));
}

#[test]
fn a_negated_flat_phrase_does_not_grant_the_exemption() {
    let asks = |t: &str| asks_for_flat_art(t).unwrap();
    assert!(asks(
        "A minimalist geometric look: solid colour shapes everywhere."
    ));
    assert!(!asks(
        "Never use flat art; every object must have detailed painted texture."
    ));
    assert!(!asks(
        "No flat shading anywhere — everything is hand-painted."
    ));
    assert!(!asks("A minimal UI over lush painted scenes."));
    assert!(!asks(
        "Use minimalist UI over richly painted character art."
    ));
    assert!(asks("Do not use gradients; use flat art."));
}

#[test]
fn a_prefab_instance_of_an_imported_model_is_a_placed_mesh() {
    let root = scene_project(&format!(
        "{}{}",
        instance_at(&g("a"), 1001),
        instance_at(&g("b"), 1002)
    ));
    put(&root, "Assets/Models/Tree.fbx", "binary", &g("a"));
    put(&root, "Assets/Models/House.fbx", "binary", &g("b"));
    let report = assess(&root);
    assert_eq!(report.refusal, None);
    assert_eq!(report.shipped_renderers, 2);
    let mut models = report.scenes[0].models_bound.clone();
    models.sort();
    assert_eq!(
        models,
        ["Assets/Models/House.fbx", "Assets/Models/Tree.fbx"]
    );
    // The original also lists no unresolved prefab guid; that field is gone. Both instances
    // resolved: each is a project reference that lands on a model file.
    assert_eq!(report.scenes[0].project_refs, 2);
    assert_eq!(report.scenes[0].resolved_art_refs, 2);
    assert!(report.unbound_models.is_empty());
}

#[test]
fn a_resources_load_game_is_referenced_by_name() {
    let root = scene_project(
        "--- !u!114 &500\nMonoBehaviour:\n  m_EditorClassIdentifier: Assembly-CSharp::Spawner\n",
    );
    put(
        &root,
        "Assets/Resources/Prefabs/Tent.prefab",
        art_prefab(&g("2")),
        &g("1"),
    );
    put(&root, "Assets/Art/tent.png", "pixels", &g("2"));
    put(
        &root,
        "Assets/Scripts/Spawner.cs",
        "class Spawner { void S() { Instantiate(Resources.Load(\"Prefabs/Tent\")); } }",
        &g("6"),
    );
    let report = assess(&root);
    assert_eq!(report.refusal, None);
    assert_eq!(report.referenced_only_renderers, 1);
    assert!(report.unbound_prefabs.is_empty());
    assert!(report.unbound_sprites.is_empty());
}

#[test]
fn tilemap_tiles_ui_image_sprite_and_instance_override_are_bindings() {
    let root = project();
    build_settings(&root, &[("Assets/Scenes/Level1.unity", true)]);
    let (g1, g2, g3, g4, g8) = (g("1"), g("2"), g("3"), g("4"), g("8"));
    put(
        &root,
        "Assets/Scenes/Level1.unity",
        format!(
            "{HEADER}{}--- !u!1 &200\nGameObject:\n  m_Name: Ground\n\
--- !u!1839735485 &201\nTilemap:\n  m_Tiles:\n  - first: {{x: 0, y: 0, z: 0}}\n    second:\n      m_TileIndex: 0\n  m_TileAssetArray:\n  - m_RefCount: 1\n    m_Data: {{fileID: 11400000, guid: {g2}, type: 2}}\n  m_TileSpriteArray:\n  - m_RefCount: 1\n    m_Data: {{fileID: 21300000, guid: {g3}, type: 3}}\n\
--- !u!483693784 &202\nTilemapRenderer:\n  m_Enabled: 1\n  m_Materials:\n  - {{fileID: 10754, guid: 0000000000000000f000000000000000, type: 0}}\n\
--- !u!114 &203\nMonoBehaviour:\n  m_EditorClassIdentifier: UnityEngine.UI::UnityEngine.UI.Image\n  m_Sprite: {{fileID: 21300000, guid: {g8}, type: 3}}\n\
--- !u!1001 &1001\nPrefabInstance:\n  m_Modification:\n    m_Modifications:\n    - target: {{fileID: 8, guid: {g1}, type: 3}}\n      propertyPath: m_Sprite\n      value: \n      objectReference: {{fileID: 21300000, guid: {g4}, type: 3}}\n  m_SourcePrefab: {{fileID: 100100000, guid: {g1}, type: 3}}\n",
            camera(0)
        ),
        &g("5"),
    );
    put(
        &root,
        "Assets/Tiles/Grass.asset",
        format!(
            "{HEADER}--- !u!114 &11400000\nMonoBehaviour:\n  m_Sprite: {{fileID: 21300000, guid: {g3}, type: 3}}\n"
        ),
        &g2,
    );
    put(&root, "Assets/Art/grass.png", "pixels", &g3);
    put(&root, "Assets/Art/emblem.png", "pixels", &g8);
    put(
        &root,
        "Assets/Prefabs/SpriteObject.prefab",
        format!(
            "{HEADER}--- !u!1 &7\nGameObject:\n  m_Name: Thing\n\
--- !u!212 &8\nSpriteRenderer:\n  m_Enabled: 1\n  m_Materials:\n  - {{fileID: 10754, guid: 0000000000000000f000000000000000, type: 0}}\n\
\x20 m_Sprite: {{fileID: 0}}\n"
        ),
        &g1,
    );
    put(&root, "Assets/Art/player.png", "pixels", &g4);
    put(&root, "Assets/Art/unused_concept.png", "pixels", &g("9"));
    let report = assess(&root);
    assert_eq!(report.refusal, None);
    assert!(report.shipped_project_refs >= 3);
    assert_eq!(report.unbound_sprites, ["Assets/Art/unused_concept.png"]);
}

#[test]
fn follows_materials_and_animation_clips_to_the_textures_they_bind() {
    let root = scene_project(&instance(&g("1")));
    put(
        &root,
        "Assets/Prefabs/Tree.prefab",
        format!(
            "{HEADER}--- !u!1 &7\nGameObject:\n  m_Name: Tree\n--- !u!33 &9\nMeshFilter:\n  m_Mesh: {{fileID: 4300000, guid: {}, type: 3}}\n\
--- !u!23 &8\nMeshRenderer:\n  m_Enabled: 1\n  m_Materials:\n  - {{fileID: 2100000, guid: {}, type: 2}}\n",
            g("a"),
            g("c")
        ),
        &g("1"),
    );
    put(&root, "Assets/Models/Tree.fbx", "binary", &g("a"));
    put(
        &root,
        "Assets/Materials/Bark.mat",
        format!(
            "{HEADER}--- !u!21 &2100000\nMaterial:\n  m_SavedProperties:\n    m_TexEnvs:\n    - _MainTex:\n        m_Texture: {{fileID: 2800000, guid: {}, type: 3}}\n",
            g("d")
        ),
        &g("c"),
    );
    put(&root, "Assets/Textures/bark.png", "pixels", &g("d"));
    let report = assess(&root);
    assert_eq!(report.refusal, None);
    assert!(report.unbound_sprites.is_empty());
}

#[test]
fn reads_crlf_files_skips_stripped_documents_counts_terrain_and_names_a_missing_entry_scene() {
    let crlf = format!(
        "{HEADER}{}{}--- !u!212 &88 stripped\nSpriteRenderer:\n  m_PrefabInstance: {{fileID: 1001}}\n",
        camera(0),
        instance(&g("1"))
    )
    .replace('\n', "\r\n");
    let classes: Vec<String> = parse_unity_documents(&crlf)
        .unwrap()
        .into_iter()
        .map(|d| d.class_name)
        .collect();
    assert_eq!(classes, ["Camera", "PrefabInstance"]);
    let root = project();
    entry_settings(&root);
    put(&root, ENTRY, &crlf, &g("5"));
    put(
        &root,
        "Assets/Prefabs/Tent.prefab",
        art_prefab(&g("2")),
        &g("1"),
    );
    put(&root, "Assets/Art/tent.png", "pixels", &g("2"));
    let report = assess(&root);
    assert_eq!(report.refusal, None);
    assert_eq!(report.shipped_renderers, 1);
    assert_eq!(report.scenes[0].cameras_perspective, 1);

    let terrain = project();
    build_settings(&terrain, &[("Assets/Scenes/World.unity", true)]);
    put(
        &terrain,
        "Assets/Scenes/World.unity",
        format!(
            "{HEADER}{}--- !u!218 &40\nTerrain:\n  m_TerrainData: {{fileID: 15600000, guid: {}, type: 2}}\n",
            camera(0),
            g("e")
        ),
        &g("5"),
    );
    put(
        &terrain,
        "Assets/Terrain/World.asset",
        "TerrainData",
        &g("e"),
    );
    put(&terrain, "Assets/Art/rock.png", "pixels", &g("9"));
    let t = assess(&terrain);
    assert_eq!(t.refusal, None);
    assert_eq!(t.shipped_renderers, 1);

    let missing = project();
    build_settings(
        &missing,
        &[("Assets/Scenes/Gone.unity", true), (ENTRY, true)],
    );
    put(&missing, ENTRY, format!("{HEADER}{}", camera(0)), &g("5"));
    put(&missing, "Assets/Art/tent.png", "pixels", &g("2"));
    assert!(refusal(&assess(&missing)).contains("Gone.unity — missing from disk"));
}

#[test]
fn one_create_primitive_call_is_a_disclosure_two_are_the_world() {
    let build = |calls: usize| {
        let root = scene_project(&format!(
            "--- !u!114 &500\nMonoBehaviour:\n  _config: {{fileID: 11400000, guid: {}, type: 2}}\n",
            g("c")
        ));
        put(
            &root,
            "Assets/Settings/Config.asset",
            format!(
                "{HEADER}--- !u!114 &11400000\nMonoBehaviour:\n  _tent: {{fileID: 7, guid: {}, type: 3}}\n",
                g("1")
            ),
            &g("c"),
        );
        put(
            &root,
            "Assets/Prefabs/Tent.prefab",
            art_prefab(&g("2")),
            &g("1"),
        );
        put(&root, "Assets/Art/tent.png", "pixels", &g("2"));
        put(
            &root,
            "Assets/Scripts/Fader.cs",
            format!(
                "class Fader {{ void F() {{ {} }} }}",
                "GameObject.CreatePrimitive(PrimitiveType.Quad); ".repeat(calls)
            ),
            &g("6"),
        );
        assess(&root).refusal.unwrap_or_else(|| "none".to_owned())
    };
    assert_eq!(build(1), "none");
    assert!(build(2).contains("render NOTHING"));
}

#[test]
fn a_wav_whose_data_size_is_0_runs_to_the_end_of_the_file() {
    let root = project();
    let mut clip = wav(90.0, 3);
    clip[40..44].copy_from_slice(&0_u32.to_le_bytes());
    put(&root, "Assets/Audio/stream.wav", clip, &g("d"));
    let seconds = measure_audio_clip(&root.join("Assets/Audio/stream.wav"))
        .seconds
        .unwrap();
    assert!((seconds - 90.0).abs() < 0.005, "{seconds}");
}

#[test]
fn a_file_that_is_not_a_readable_image_is_neither_art_nor_a_placeholder() {
    let root = project();
    put(
        &root,
        "Assets/Art/Real/Hero.png",
        png(56, 56, "noise"),
        &g("1"),
    );
    put(&root, "Assets/Art/Empty.png", [], &g("2"));
    put(
        &root,
        "Assets/Art/Junk.png",
        "this is not a png at all",
        &g("3"),
    );
    put(&root, "Assets/Art/Flat.png", png(56, 56, "flat"), &g("4"));

    let class = |rel: &str| classify_png(&root.join(rel)).as_str();
    assert_eq!(class("Assets/Art/Real/Hero.png"), "art");
    assert_eq!(class("Assets/Art/Empty.png"), "invalid");
    assert_eq!(class("Assets/Art/Junk.png"), "invalid");
    assert_eq!(class("Assets/Art/Flat.png"), "placeholder");
    assert_eq!(class("Assets/Art/Missing.png"), "invalid");
    put(&root, "Assets/Art/notes.txt", "hello", &g("5"));
    assert_eq!(class("Assets/Art/notes.txt"), "invalid");

    let disclosures = assess(&root).disclosures.join("\n");
    assert!(
        disclosures.contains("1 are real art already"),
        "{disclosures}"
    );
    assert!(disclosures.contains("could not be READ as an image"));
    assert!(disclosures.contains("Assets/Art/Empty.png"));
}

#[test]
fn a_header_is_not_a_file() {
    let flat = png(56, 56, "flat");
    let mut bytes = flat[..33].to_vec(); // signature + IHDR
    bytes.extend_from_slice(&100_000_u32.to_be_bytes());
    bytes.extend_from_slice(b"IDAT\0\0\0\0");
    assert_eq!(classify_png_bytes(&bytes).as_str(), "invalid");
    assert_eq!(classify_png_bytes(&flat).as_str(), "placeholder");
    assert_eq!(classify_png_bytes(&png(56, 56, "noise")).as_str(), "art");
}

#[test]
fn a_sprite_in_a_format_this_decoder_does_not_read_is_not_unreadable() {
    let root = project();
    bound_sprite_project(&root, "a0000000000000000000000000000000");
    put(&root, "Assets/Art/Hero.psd", vec![9; 64 * 1024], &g("7"));
    let disclosures = assess(&root).disclosures.join("\n");
    assert!(!disclosures.contains("Assets/Art/Hero.psd"));
    assert!(!disclosures.contains("could not be READ as an image"));
}

#[test]
fn placeholder_grade_is_what_the_pixels_say() {
    let root = project();
    let flat = png(56, 56, "flat");
    let flat_with_text = [&flat[..33], &png_chunk("tEXt", &[0x41; 3000]), &flat[33..]].concat();
    put(&root, "Assets/Art/flat.png", &flat, &g("1"));
    put(&root, "Assets/Art/flat_text.png", flat_with_text, &g("2"));
    put(&root, "Assets/Art/noise.png", png(56, 56, "noise"), &g("3"));
    put(
        &root,
        "Assets/Art/noise_big.png",
        png(512, 512, "noise"),
        &g("4"),
    );
    let grade = |rel: &str| is_placeholder_grade_png(&root.join(rel));
    assert!(grade("Assets/Art/flat.png"));
    assert!(grade("Assets/Art/flat_text.png"));
    assert!(!grade("Assets/Art/noise.png"));
    assert!(!grade("Assets/Art/noise_big.png"));
    assert!(measure_png_content(&flat).unwrap().colours <= 2);
    assert!(measure_png_content(&png(56, 56, "noise")).unwrap().colours > 12);
}

#[test]
fn refuses_an_idat_that_inflates_far_past_what_the_header_declares() {
    let bomb = png_file(&[
        png_chunk("IHDR", &png_ihdr(16, 16, 0)),
        png_chunk(
            "IDAT",
            &deflate(&vec![0; 32 * 1024 * 1024], flate2::Compression::default()),
        ),
        png_chunk("IEND", &[]),
    ]);
    assert!(bomb.len() < 100_000);
    assert!(decode_png_rgba(&bomb).is_none());
    assert!(decode_png_rgba(&png(16, 16, "noise")).is_some());
}

#[test]
fn a_script_is_named_by_what_follows_the_last_separator_read_from_the_left() {
    let root = scene_project(
        "--- !u!114 &500\nMonoBehaviour:\n  m_EditorClassIdentifier: Asm:::Lamp\n\
--- !u!114 &501\nMonoBehaviour:\n  m_EditorClassIdentifier: Asm::Yard.Gate\n",
    );
    assert_eq!(assess(&root).scenes[0].scripts, [":Lamp", "Gate"]);
}
