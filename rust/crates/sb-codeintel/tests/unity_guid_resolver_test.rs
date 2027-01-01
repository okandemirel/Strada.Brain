//! `intelligence/unity-guid-resolver.test.ts`.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::rc::Rc;
use std::sync::Once;

use sb_codeintel::intelligence::unity_guid_resolver::*;
use sb_replay::TempDir;

fn logger() {
    static LOGGER: Once = Once::new();
    LOGGER.call_once(|| {
        let file = std::env::temp_dir().join(format!("sb-guid-{}.log", std::process::id()));
        sb_log::create_logger("error", &file.to_string_lossy()).unwrap();
    });
}

fn project(directories: &[&str]) -> TempDir {
    logger();
    let root = TempDir::new().unwrap();
    for directory in directories {
        fs::create_dir_all(format!("{}/{directory}", root.path())).unwrap();
    }
    root
}

fn put(root: &TempDir, relative: &str, body: &str) {
    let path = std::path::PathBuf::from(root.path()).join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// An asset and the `.meta` that names its guid.
fn asset(root: &TempDir, relative: &str, guid: &str) {
    let head = if relative.ends_with(".unity") {
        "%YAML 1.1\n"
    } else {
        "x"
    };
    put(root, relative, head);
    put(
        root,
        &format!("{relative}.meta"),
        &format!("fileFormatVersion: 2\nguid: {guid}\n"),
    );
}

fn check(root: &TempDir, file: &str) -> SafetyCheckResult {
    let (project, file) = (root.path(), file.to_owned());
    let got = sb_rt::run(async move {
        check_safe_to_delete(&project, &file)
            .await
            .map(Rc::new)
            .ok()
    });
    Rc::into_inner(got.unwrap().unwrap()).unwrap()
}

/// A project-relative path as this platform's `path.relative` writes it.
fn at(path: &str) -> String {
    sb_js::path::join(&[path])
}

fn referrers(result: &SafetyCheckResult) -> Vec<&str> {
    result
        .references
        .iter()
        .map(|r| r.file_path.as_str())
        .collect()
}

fn warning(result: &SafetyCheckResult) -> &str {
    result.warning.as_deref().unwrap_or_default()
}

fn incomplete(result: &SafetyCheckResult) -> String {
    result
        .scan_incomplete
        .clone()
        .unwrap_or_default()
        .join("\n")
}

fn prefab(guid: &str) -> String {
    format!("m_Materials:\n  - {{guid: {guid}}}\n")
}

#[test]
fn treats_a_file_whose_only_reference_is_its_own_meta_as_safe() {
    let root = project(&["Assets"]);
    asset(&root, "Assets/Foo.cs", &"a".repeat(32));
    let result = check(&root, "Assets\\Foo.cs");
    assert!(result.safe);
    assert!(result.references.is_empty());
}

#[test]
fn still_reports_a_genuine_external_reference() {
    let root = project(&["Assets"]);
    let guid = "b".repeat(32);
    asset(&root, "Assets/Foo.cs", &guid);
    put(
        &root,
        "Assets/Scene.unity",
        &format!("m_Script: {{guid: {guid}}}\n"),
    );
    let result = check(&root, "Assets/Foo.cs");
    assert!(!result.safe);
    assert!(!result.references.is_empty());
}

#[test]
fn finds_a_scene_guid_referenced_only_from_editor_build_settings() {
    let root = project(&["Assets/Scenes", "ProjectSettings", "Packages/com.x.y"]);
    let guid = "c".repeat(32);
    asset(&root, "Assets/Scenes/Level_01.unity", &guid);
    put(
        &root,
        "ProjectSettings/EditorBuildSettings.asset",
        &format!(
            "%YAML 1.1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Level_01.unity\n    guid: {guid}\n"
        ),
    );
    let result = check(&root, "Assets/Scenes/Level_01.unity");
    assert!(!result.safe);
    assert!(referrers(&result).contains(&at("ProjectSettings/EditorBuildSettings.asset").as_str()));
    assert!(warning(&result).contains("EditorBuildSettings.asset"));
    for wanted in ["Assets", "ProjectSettings", "Packages"] {
        assert!(result.scanned_roots.iter().any(|r| r == wanted), "{wanted}");
    }
}

#[test]
fn finds_a_guid_referenced_only_from_a_prefab_under_packages() {
    let root = project(&["Assets", "Packages/com.x.y"]);
    let guid = "d".repeat(32);
    asset(&root, "Assets/Rock.mat", &guid);
    put(
        &root,
        "Packages/com.x.y/Thing.prefab",
        &format!("m_Materials:\n  - {{fileID: 2100000, guid: {guid}, type: 2}}\n"),
    );
    let result = check(&root, "Assets/Rock.mat");
    assert!(!result.safe);
    assert!(referrers(&result).contains(&at("Packages/com.x.y/Thing.prefab").as_str()));
}

#[test]
fn finds_a_guid_referenced_only_from_an_override_controller_or_a_render_texture() {
    let root = project(&["Assets"]);
    let anim = "f".repeat(32);
    let target = "a1".repeat(16);
    for (name, referrer, guid, body) in [
        (
            "Run.anim",
            "Boss.overrideController",
            &anim,
            format!("m_Clips:\n  - m_OverrideClip: {{fileID: 7400000, guid: {anim}, type: 2}}\n"),
        ),
        (
            "Cam.asset",
            "Mirror.renderTexture",
            &target,
            format!("m_Source: {{fileID: 8400000, guid: {target}, type: 2}}\n"),
        ),
    ] {
        asset(&root, &format!("Assets/{name}"), guid);
        put(&root, &format!("Assets/{referrer}"), &body);
        let result = check(&root, &format!("Assets/{name}"));
        assert!(!result.safe);
        assert!(referrers(&result).contains(&at(&format!("Assets/{referrer}")).as_str()));
    }
    asset(&root, "Assets/Lone.mat", &"b2".repeat(16));
    assert!(check(&root, "Assets/Lone.mat").safe);
}

#[test]
fn reports_the_true_referrer_count() {
    let root = project(&["Assets"]);
    let guid = "e".repeat(32);
    asset(&root, "Assets/Rock.mat", &guid);
    for i in 0..20 {
        put(&root, &format!("Assets/P{i}.prefab"), &prefab(&guid));
    }
    let result = check(&root, "Assets/Rock.mat");
    assert!(!result.safe);
    assert_eq!(result.references.len(), 20);
    assert!(warning(&result).contains("referenced by 20 file(s)"));
    assert!(warning(&result).contains("and 15 more"));
}

#[test]
fn a_reference_below_the_depth_cap_blocks_the_delete_and_names_the_cap() {
    let root = project(&["Assets"]);
    let guid = "f".repeat(32);
    asset(&root, "Assets/Rock.mat", &guid);
    let segments: Vec<String> = (0..=GUID_SCAN_MAX_DEPTH).map(|i| format!("d{i}")).collect();
    put(
        &root,
        &format!("Assets/{}/Deep.prefab", segments.join("/")),
        &prefab(&guid),
    );
    let result = check(&root, "Assets/Rock.mat");
    assert!(!result.safe);
    assert!(incomplete(&result).to_ascii_lowercase().contains("depth"));
    assert!(warning(&result).contains("did not finish"));
    assert!(warning(&result).to_ascii_lowercase().contains("depth"));
    assert!(warning(&result).contains("Assets/d0/"));
}

// reason: needs mode 000 on a directory.
#[cfg(unix)]
#[test]
fn an_unreadable_directory_blocks_the_delete_and_names_the_directory() {
    let root = project(&["Assets/Locked"]);
    let guid = "1".repeat(32);
    asset(&root, "Assets/Rock.mat", &guid);
    put(&root, "Assets/Locked/Hidden.prefab", &prefab(&guid));
    let locked = format!("{}/Assets/Locked", root.path());
    let mode = |m: u32| sb_log::node_fs::set_mode(&locked, m).unwrap();
    mode(0o000);
    // Root reads it anyway, and the original returns early then.
    if fs::read_dir(&locked).is_ok() {
        mode(0o755);
        return;
    }
    let result = check(&root, "Assets/Rock.mat");
    mode(0o755);
    assert!(!result.safe);
    assert!(result.references.is_empty());
    assert!(warning(&result).contains("did not finish"));
    assert!(warning(&result).contains("Assets/Locked"));
}

#[test]
fn a_scan_that_hit_the_result_cap_says_so() {
    let root = project(&["Assets"]);
    let guid = "2".repeat(32);
    asset(&root, "Assets/Rock.mat", &guid);
    for i in 0..4 {
        put(&root, &format!("Assets/P{i}.prefab"), &prefab(&guid));
    }
    let path = root.path();
    let got = sb_rt::run(async move {
        Rc::new(scan_guid_references(&path, &guid, GUID_SCAN_MAX_DEPTH, 3).await)
    });
    let scan = got.unwrap();
    assert_eq!(scan.references.len(), 3);
    assert!(
        scan.incomplete
            .join("\n")
            .to_ascii_lowercase()
            .contains("result cap")
    );
}

#[test]
fn a_complete_scan_with_no_references_stays_safe() {
    let root = project(&["Assets/Sub"]);
    asset(&root, "Assets/Rock.mat", &"3".repeat(32));
    put(&root, "Assets/Sub/Other.prefab", &prefab(&"4".repeat(32)));
    let result = check(&root, "Assets/Rock.mat");
    assert!(result.safe);
    assert_eq!(
        result.scan_incomplete.unwrap_or_default(),
        Vec::<String>::new()
    );
}

const C: &str = "cccccccccccccccccccccccccccccccc";

fn textured(directories: &[&str]) -> TempDir {
    let root = project(directories);
    asset(&root, "Assets/Texture.png", C);
    root
}

fn link(target: &str, root: &TempDir, at: &str) {
    sb_log::node_fs::symlink(target, &format!("{}/{at}", root.path())).unwrap();
}

const HERO: &str = "m_Texture: {fileID: 1, guid: cccccccccccccccccccccccccccccccc, type: 3}\n";

#[test]
fn finds_a_reference_inside_a_symlinked_folder_that_stays_in_the_project() {
    let root = textured(&["Assets", "SharedAssets"]);
    put(&root, "SharedAssets/Hero.prefab", HERO);
    link(
        &format!("{}/SharedAssets", root.path()),
        &root,
        "Assets/Shared",
    );
    let result = check(&root, "Assets/Texture.png");
    assert!(!result.safe);
    assert!(referrers(&result).contains(&at("SharedAssets/Hero.prefab").as_str()));
}

#[test]
fn a_symlinked_folder_that_leads_outside_the_project_is_unverified() {
    let root = textured(&["Assets"]);
    let outside = project(&[]);
    put(&outside, "Hero.prefab", HERO);
    link(&outside.path(), &root, "Assets/Shared");
    let result = check(&root, "Assets/Texture.png");
    assert!(!result.safe);
    assert!(incomplete(&result).contains("Shared"));
}

#[test]
fn a_link_back_into_the_walked_tree_does_not_loop() {
    let root = textured(&["Assets"]);
    link(&format!("{}/Assets", root.path()), &root, "Assets/Loop");
    assert!(check(&root, "Assets/Texture.png").safe);
}

const G: &str = "4f2c9a1b7d3e4c5f8a9b0c1d2e3f4a5b";

#[test]
fn finds_each_reference_spelling_and_file_type() {
    for (target, referrer, body) in [
        (
            "Assets/UI/Main.uss",
            "Assets/UI/Main.uxml",
            format!(
                "<ui:UXML><Style src=\"project://database/Assets/UI/Main.uss?fileID=7433441132597879392&amp;guid={G}&amp;type=3#Main\" /></ui:UXML>\n"
            ),
        ),
        (
            "Assets/UI/Base.uss",
            "Assets/UI/Dark.tss",
            format!(
                "@import url(\"project://database/Assets/UI/Base.uss?fileID=7433441132597879392&guid={G}&type=3#Base\");\n"
            ),
        ),
        (
            "Assets/Scripts/Core/Core.asmdef",
            "Assets/Scripts/Game/Game.asmdef",
            format!("{{\n  \"name\": \"Game\",\n  \"references\": [\n    \"GUID:{G}\"\n  ]\n}}\n"),
        ),
        (
            "Assets/Scripts/Core/Core.asmdef",
            "Assets/Scripts/Ext/Ext.asmref",
            format!("{{\n  \"reference\": \"GUID:{G}\"\n}}\n"),
        ),
        (
            "Assets/Textures/Noise.png",
            "Assets/Shaders/Water.shadergraph",
            format!(
                "    \"m_SerializedTexture\": \"{{\\\"texture\\\":{{\\\"fileID\\\":2800000,\\\"guid\\\":\\\"{G}\\\",\\\"type\\\":3}}}}\",\n"
            ),
        ),
        (
            "Assets/Sprites/Hero.png",
            "Assets/Sprites/Characters.spriteatlasv2",
            format!(
                "SpriteAtlasAsset:\n  m_ImporterData:\n    packables:\n    - {{fileID: 102900000, guid: {G}, type: 3}}\n"
            ),
        ),
        (
            "Assets/Prefabs/Boss.prefab",
            "Assets/AddressableAssetsData/AssetGroups/Default Local Group.asset",
            format!("  m_SerializeEntries:\n  - m_GUID: {G}\n    m_Address: Boss\n"),
        ),
        (
            "Assets/Prefabs/Boss.prefab",
            "Assets/Scenes/Arena.unity",
            format!("  bossRef:\n    m_AssetGUID: {G}\n    m_SubObjectName:\n"),
        ),
    ] {
        let root = project(&[]);
        asset(&root, target, G);
        put(&root, referrer, &body);
        let result = check(&root, target);
        assert!(!result.safe, "{referrer}");
        assert!(
            referrers(&result).contains(&at(referrer).as_str()),
            "{referrer}"
        );
    }
}

#[test]
fn a_guid_inside_a_longer_hex_run_is_not_a_reference() {
    let root = project(&[]);
    asset(&root, "Assets/UI/Main.uss", G);
    put(
        &root,
        "Assets/UI/Other.uxml",
        &format!("<Style src=\"project://database/Assets/UI/X.uss?guid={G}0&amp;type=3\" />\n"),
    );
    let result = check(&root, "Assets/UI/Main.uss");
    assert!(result.safe);
    assert!(result.references.is_empty());
}

#[test]
fn an_asset_under_a_project_path_with_no_scan_root_is_unverified() {
    let root = project(&[]);
    asset(&root, "Game/Assets/Hero.png", G);
    put(
        &root,
        "Game/Assets/Hero.prefab",
        &format!("m_Sprite: {{fileID: 21300000, guid: {G}, type: 3}}\n"),
    );
    let result = check(&root, "Game/Assets/Hero.png");
    assert!(!result.safe);
    assert!(result.scanned_roots.is_empty());
    assert!(warning(&result).contains("never looked for"));
}

#[test]
fn a_safe_verdict_names_the_file_types_it_read() {
    let root = project(&[]);
    asset(&root, "Assets/UI/Main.uss", G);
    let result = check(&root, "Assets/UI/Main.uss");
    assert!(result.safe);
    for wanted in [
        ".prefab",
        ".unity",
        ".asset",
        ".uxml",
        ".uss",
        ".asmdef",
        ".shadergraph",
        ".spriteatlasv2",
    ] {
        assert!(
            result.scanned_file_types.iter().any(|t| t == wanted),
            "{wanted}"
        );
    }
}
