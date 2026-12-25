//! `src/agents/autonomy/gdd-dimensionality.test.ts`

use std::fs;
use std::path::Path;

use sb_replay::TempDir;
use sb_verify::agents::autonomy::built_as_specified::{
    AssessOptions, BuiltAsSpecifiedReport, assess_built_as_specified,
};
use sb_verify::agents::autonomy::gdd_dimensionality::{
    DimensionalityDisclosure, describe_dimensionality,
};

fn assess(root: &str) -> BuiltAsSpecifiedReport {
    assess_built_as_specified(root, None, &AssessOptions::default()).expect("assess")
}

fn project() -> TempDir {
    let root = TempDir::new().expect("tmp");
    fs::create_dir_all(root.join("Assets")).expect("mkdir");
    root
}

fn put(root: &TempDir, rel: &str, body: &str, guid: Option<&str>) {
    let abs = root.join(rel);
    fs::create_dir_all(Path::new(&abs).parent().expect("parent")).expect("mkdir");
    fs::write(&abs, body).expect("write");
    if let Some(guid) = guid {
        fs::write(
            format!("{abs}.meta"),
            format!("fileFormatVersion: 2\nguid: {guid}\n"),
        )
        .expect("meta");
    }
}

fn build_settings(root: &TempDir, scenes: &[&str]) {
    let body: String = scenes
        .iter()
        .enumerate()
        .map(|(i, p)| format!("  - enabled: 1\n    path: {p}\n    guid: {i:a>32}\n"))
        .collect();
    put(
        root,
        "ProjectSettings/EditorBuildSettings.asset",
        &format!("EditorBuildSettings:\n  m_Scenes:\n{body}"),
        None,
    );
}

const HEADER: &str = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";
const SCENE_GUID: &str = "5ce5e5e5e5e5e5e5e5e5e5e5e5e5e5e5";
const PREFAB_GUID: &str = "11111111111111111111111111111111";
const ART_GUID: &str = "22222222222222222222222222222222";

fn camera(orthographic: u8) -> String {
    format!(
        "--- !u!20 &900\nCamera:\n  m_Enabled: 1\n  orthographic: {orthographic}\n  orthographic size: 5\n"
    )
}

fn prefab_instance(guid: &str) -> String {
    format!(
        "--- !u!1001 &1001\nPrefabInstance:\n  m_Modification:\n    m_Modifications: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {guid}, type: 3}}\n"
    )
}

fn art_prefab(sprite_guid: &str) -> String {
    format!(
        "{HEADER}--- !u!1 &7\nGameObject:\n  m_Name: Climber\n\
--- !u!212 &8\nSpriteRenderer:\n  m_Enabled: 1\n  m_Materials:\n  - {{fileID: 2100000, guid: aaaabbbbccccddddeeeeffff00001111, type: 2}}\n\
\x20 m_Sprite: {{fileID: 21300000, guid: {sprite_guid}, type: 3}}\n"
    )
}

/// A prefab that really does draw 3D: a `MeshFilter` bound to an imported .fbx.
fn model_prefab(model_guid: &str) -> String {
    format!(
        "{HEADER}--- !u!1 &7\nGameObject:\n  m_Name: Climber\n\
--- !u!33 &9\nMeshFilter:\n  m_Mesh: {{fileID: 4300000, guid: {model_guid}, type: 3}}\n\
--- !u!23 &8\nMeshRenderer:\n  m_Enabled: 1\n  m_Materials:\n  - {{fileID: 2100000, guid: aaaabbbbccccddddeeeeffff00001111, type: 2}}\n"
    )
}

fn ascent_scene(root: &TempDir, body: &str) {
    build_settings(root, &["Assets/Scenes/Ascent.unity"]);
    put(
        root,
        "Assets/Scenes/Ascent.unity",
        &format!("{HEADER}{body}"),
        Some(SCENE_GUID),
    );
}

fn sprite_project() -> BuiltAsSpecifiedReport {
    let root = project();
    ascent_scene(&root, &(camera(0) + &prefab_instance(PREFAB_GUID)));
    put(
        &root,
        "Assets/Prefabs/Climber.prefab",
        &art_prefab(ART_GUID),
        Some(PREFAB_GUID),
    );
    put(&root, "Assets/Art/climber.png", "pixels", Some(ART_GUID));
    assess(&root.path())
}

fn unmeasurable() -> BuiltAsSpecifiedReport {
    assess("/definitely/not/a/project")
}

fn describe(gdd: Option<&str>, report: &BuiltAsSpecifiedReport) -> DimensionalityDisclosure {
    describe_dimensionality(gdd, report).expect("describe")
}

fn lines(d: &DimensionalityDisclosure) -> Vec<String> {
    d.lines.iter().map(|l| l.to_string_lossy()).collect()
}

fn said(d: &DimensionalityDisclosure) -> String {
    lines(d).join("\n")
}

fn assert_says(text: &str, needle: &str) {
    assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
}

#[test]
fn discloses_the_counts_when_the_gdd_asks_for_3d() {
    let gdd = "## Look\nlow-poly 3D cliffs and climbers under a cold dawn light.";
    let d = describe(Some(gdd), &sprite_project());

    assert!(d.asks_for_3d);
    let text = said(&d);
    assert_says(&text, "The GDD asks for 3D");
    assert_says(&text, "0 mesh renderer(s)");
    assert_says(&text, "bind 0 imported model(s)");
    assert_says(&text, "1 sprite renderer(s)");
    assert_says(
        &text,
        "Camera projection in the shipped scenes: 0 orthographic, 1 perspective",
    );
    assert_says(&text, "not a verdict");
}

#[test]
fn counts_the_3d_geometry_a_scene_really_does_bind() {
    let root = project();
    ascent_scene(&root, &(camera(0) + &prefab_instance(PREFAB_GUID)));
    put(
        &root,
        "Assets/Prefabs/Climber.prefab",
        &model_prefab(ART_GUID),
        Some(PREFAB_GUID),
    );
    put(
        &root,
        "Assets/Art/Models/climber.fbx",
        "binary",
        Some(ART_GUID),
    );

    let d = describe(Some("The climbers are 3D."), &assess(&root.path()));
    assert_says(&said(&d), "1 mesh renderer(s) and bind 1 imported model(s)");
}

#[test]
fn counts_every_mention_and_quotes_each() {
    let gdd = "Table of contents\n  Rendering in 3D, p. 58\n\nRendering in 3D\nThe climbers are 3D models on 3D cliffs.";
    let d = describe(Some(gdd), &sprite_project());

    assert_eq!(
        d.signals.iter().find(|s| s.term == "3D").map(|s| s.count),
        Some(4)
    );
    let quoted = lines(&d)
        .iter()
        .filter(|l| l.starts_with("GDD says:"))
        .count();
    assert_eq!(quoted, 2);
    assert_says(&said(&d), "Table of contents");
}

#[test]
fn reports_an_orthographic_camera_and_a_gdd_that_does_not_state_3d() {
    let root = project();
    ascent_scene(&root, &camera(1));
    let d = describe(Some("The game is 2D, orthographic."), &assess(&root.path()));

    assert!(!d.asks_for_3d);
    let terms: Vec<&str> = d.signals.iter().map(|s| s.term).collect();
    assert_eq!(terms, ["2D", "orthographic"]);
    assert_says(&said(&d), "The GDD does not state 3D");
    assert_says(&said(&d), "1 orthographic, 0 perspective");
}

#[test]
fn says_the_gdd_stated_nothing() {
    let d = describe(
        Some("A game about roped climbers on a cold mountain."),
        &unmeasurable(),
    );
    assert!(d.signals.is_empty());
    assert_says(&said(&d), "states none of");
}

#[test]
fn says_the_comparison_was_not_made_when_the_gdd_is_unreadable() {
    assert_says(&said(&describe(None, &unmeasurable())), "NOT checked");
}

#[test]
fn says_the_comparison_was_not_made_when_the_scenes_could_not_be_measured() {
    let d = describe(Some("Fully 3D."), &unmeasurable());
    assert!(d.asks_for_3d);
    assert_says(&said(&d), "NOT made");
}
