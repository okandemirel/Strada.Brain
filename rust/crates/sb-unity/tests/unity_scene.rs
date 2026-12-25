//! `scene-binding.test.ts`.

#![allow(clippy::unwrap_used)]

mod uni3_common;

use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_js::JsString;
use sb_replay::TempDir;
use sb_unity::agents::tools::unity::scene_binding::{
    BindSpriteTool, PlacePrefabTool, SpriteTableEntry, UnityDoc, prefab_root,
    resolve_sprite_file_id, split_unity_docs, sprite_name_table, yaml_scalar, yaml_string,
};
use sb_verify::agents::autonomy::built_as_specified::{AssessOptions, assess_built_as_specified};
use uni3_common::execute;

const PREFAB_GUID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SPRITE_GUID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OLD_SPRITE: &str = "cccccccccccccccccccccccccccccccc";
const SCENE_GUID: &str = "dddddddddddddddddddddddddddddddd";

const PREFAB_NO_RENDERER: &str = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  serializedVersion: 6
  m_Component:
  - component: {fileID: 400}
  m_Layer: 0
  m_Name: Windmill
  m_IsActive: 1
--- !u!4 &400
Transform:
  m_GameObject: {fileID: 100}
  m_LocalPosition: {x: 0, y: 0, z: 0}
  m_Children: []
  m_Father: {fileID: 0}
"#;
const PREFAB_WITH_RENDERER: &str = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_Component:
  - component: {fileID: 400}
  - component: {fileID: 212000}
  m_Name: Barrel
--- !u!4 &400
Transform:
  m_GameObject: {fileID: 100}
  m_Father: {fileID: 0}
--- !u!212 &212000
SpriteRenderer:
  m_GameObject: {fileID: 100}
  m_Sprite: {fileID: 21300000, guid: cccccccccccccccccccccccccccccccc, type: 3}
  m_WasSpriteAssigned: 0
"#;
const SCENE: &str = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!29 &1
OcclusionCullingSettings:
  m_ObjectHideFlags: 0
--- !u!1 &500
GameObject:
  m_Component:
  - component: {fileID: 501}
  m_Name: Main Camera
--- !u!4 &501
Transform:
  m_GameObject: {fileID: 500}
  m_Father: {fileID: 0}
--- !u!1660057539 &9223372036854775807
SceneRoots:
  m_ObjectHideFlags: 0
  m_Roots:
  - {fileID: 501}
"#;

const WINDMILL: &str = "Assets/Prefabs/Windmill.prefab";
const WINDMILL_META: &str = "Assets/Art/windmill.png.meta";
const MAIN: &str = "Assets/Scenes/Main.unity";
const BIND: &str =
    r#"{"target":"Assets/Prefabs/Windmill.prefab","sprite":"Assets/Art/windmill.png"}"#;

struct Project {
    dir: TempDir,
}

impl Project {
    fn new() -> Self {
        let project = Project {
            dir: TempDir::new().unwrap(),
        };
        project.put("Assets/Art/windmill.png", "png-bytes", None);
        project.write(
            WINDMILL_META,
            &format!(
                "fileFormatVersion: 2\nguid: {SPRITE_GUID}\nTextureImporter:\n  textureType: 0\n  spriteMode: 0\n"
            ),
        );
        project.put(
            "ProjectSettings/EditorBuildSettings.asset",
            "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: 00000000000000000000000000000001\n",
            None,
        );
        project
    }

    fn write(&self, rel: &str, body: &str) {
        let abs = self.dir.join(rel);
        std::fs::create_dir_all(std::path::Path::new(&abs).parent().unwrap()).unwrap();
        std::fs::write(abs, body).unwrap();
    }

    fn put(&self, rel: &str, body: &str, guid: Option<&str>) {
        self.write(rel, body);
        if let Some(guid) = guid {
            self.write(
                &format!("{rel}.meta"),
                &format!("fileFormatVersion: 2\nguid: {guid}\n"),
            );
        }
    }

    fn text(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join(rel)).unwrap()
    }

    fn run(&self, tool: impl IToolBase + 'static, input: &str) -> ToolExecutionResult {
        let root = self.dir.path();
        let context = ToolContext {
            project_path: root.clone(),
            working_directory: root,
            ..ToolContext::default()
        };
        execute(tool, input, context)
    }

    fn bind(&self, input: &str) -> ToolExecutionResult {
        self.run(BindSpriteTool, input)
    }

    fn place(&self, input: &str) -> ToolExecutionResult {
        self.run(PlacePrefabTool, input)
    }
}

fn said(result: &ToolExecutionResult) -> String {
    result.content.to_string_lossy()
}

fn failed(result: &ToolExecutionResult) -> bool {
    result.is_error == Some(true)
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn docs(text: &str) -> Vec<UnityDoc> {
    split_unity_docs(&units(text)).unwrap().docs
}

fn of_class(text: &str, class_id: f64) -> Vec<UnityDoc> {
    docs(text)
        .into_iter()
        .filter(|d| d.class_id == class_id)
        .collect()
}

fn matches(text: &str, pattern: &str) -> bool {
    sb_js::jsre::RegExp::from_str(pattern, "")
        .unwrap()
        .exec(&units(text))
        .is_some()
}

// it: adds a SpriteRenderer to an object that has none, registers it, and fixes the importer
#[test]
fn adds_a_sprite_renderer_and_fixes_the_importer() {
    let p = Project::new();
    p.put(WINDMILL, PREFAB_NO_RENDERER, Some(PREFAB_GUID));
    let r = p.bind(BIND);
    assert!(!failed(&r));
    assert!(said(&r).contains("ADDED"));
    assert!(said(&r).contains("importer was switched to Sprite"));
    let text = p.text(WINDMILL);
    let renderer = of_class(&text, 212.0).remove(0);
    let body = renderer.text.to_string_lossy();
    assert!(body.contains(&format!(
        "m_Sprite: {{fileID: 21300000, guid: {SPRITE_GUID}, type: 3}}"
    )));
    assert!(body.contains("m_GameObject: {fileID: 100}"));
    let object = of_class(&text, 1.0).remove(0);
    assert!(
        object
            .text
            .to_string_lossy()
            .contains(&format!("- component: {{fileID: {}}}", renderer.file_id))
    );
    assert!(p.text(WINDMILL_META).contains("textureType: 8"));
}

// it: replaces the sprite of an existing renderer
#[test]
fn replaces_the_sprite_of_an_existing_renderer() {
    let p = Project::new();
    p.put(
        "Assets/Prefabs/Barrel.prefab",
        PREFAB_WITH_RENDERER,
        Some(PREFAB_GUID),
    );
    let r = p.bind(
        r#"{"target":"Assets/Prefabs/Barrel.prefab","sprite":"Assets/Art/windmill.png","objectName":"Barrel"}"#,
    );
    assert!(!failed(&r));
    let text = p.text("Assets/Prefabs/Barrel.prefab");
    assert!(text.contains(&format!("guid: {SPRITE_GUID}")));
    assert!(!text.contains(OLD_SPRITE));
    assert!(text.contains("m_WasSpriteAssigned: 1"));
    assert_eq!(of_class(&text, 212.0).len(), 1);
}

// it: refuses a texture without a .meta, naming the way in
#[test]
fn refuses_a_texture_without_a_meta() {
    let p = Project::new();
    p.put(WINDMILL, PREFAB_NO_RENDERER, Some(PREFAB_GUID));
    p.put("Assets/Art/orphan.png", "png", None);
    let r =
        p.bind(r#"{"target":"Assets/Prefabs/Windmill.prefab","sprite":"Assets/Art/orphan.png"}"#);
    assert!(failed(&r));
    assert!(said(&r).contains("no .meta"));
}

/// The path as it was given, half of a surrogate pair included.
#[test]
fn a_refusal_quotes_the_path_unit_for_unit() {
    let p = Project::new();
    p.put(WINDMILL, PREFAB_NO_RENDERER, Some(PREFAB_GUID));
    // On the disk a lone surrogate is U+FFFD.
    p.put("Assets/x\u{fffd}.png", "png", None);
    p.put("Assets/x\u{fffd}.prefab", PREFAB_NO_RENDERER, None);
    p.put("Assets/S.unity", "", None);
    let bind = |sprite: &str| {
        p.bind(&format!(
            r#"{{"target":"Assets/Prefabs/Windmill.prefab","sprite":"{sprite}"}}"#
        ))
    };
    let place = |prefab: &str| {
        p.place(&format!(
            r#"{{"scene":"Assets/S.unity","prefab":"{prefab}"}}"#
        ))
    };
    for (r, tail) in [
        (bind(r"Assets/x\ud800.png"), ".png has no .meta with a guid"),
        (bind(r"Assets/x\ud800y.png"), "y.png does not exist"),
        (
            place(r"Assets/x\ud800.prefab"),
            ".prefab has no .meta with a guid",
        ),
        (place(r"Assets/x\ud800y.prefab"), "y.prefab does not exist"),
    ] {
        let mut start = units("Error: Assets/x");
        start.push(0xd800);
        start.extend(units(tail));
        assert!(r.content.units().starts_with(&start), "{}", said(&r));
    }
}

// it: places the prefab as a scene root the delivery measurement counts
#[test]
fn places_a_prefab_the_delivery_measurement_counts() {
    let p = Project::new();
    p.put(WINDMILL, PREFAB_NO_RENDERER, Some(PREFAB_GUID));
    p.put(MAIN, SCENE, Some(SCENE_GUID));
    p.bind(BIND);
    let r = p.place(
        r#"{"scene":"Assets/Scenes/Main.unity","prefab":"Assets/Prefabs/Windmill.prefab","position":{"x":1,"y":2,"z":0}}"#,
    );
    assert!(!failed(&r));
    assert!(said(&r).contains("registered in SceneRoots"));
    let text = p.text(MAIN);
    assert!(text.contains(&format!(
        "m_SourcePrefab: {{fileID: 100100000, guid: {PREFAB_GUID}, type: 3}}"
    )));
    assert!(matches(
        &text,
        r"propertyPath: m_LocalPosition\.y\n {6}value: 2"
    ));
    assert!(text.trim_end().ends_with('}'));
    let root = prefab_root(&units(PREFAB_NO_RENDERER)).unwrap();
    assert_eq!(root.game_object_id, "100");
    assert_eq!(root.transform_id, "400");
    assert_eq!(root.transform_class_id, Some(4.0));
    assert_eq!(root.name, JsString::from("Windmill"));

    let report = assess_built_as_specified(&p.dir.path(), None, &AssessOptions::default()).unwrap();
    let main = report.scenes.iter().find(|s| s.scene == MAIN).unwrap();
    assert_eq!(main.prefab_instances, 1);
    assert_eq!(main.renderers_in_placed_prefabs, 1);
    assert_eq!(report.shipped_renderers, 1);
    assert_eq!(report.refusal, None);
}

// it: quotes an instance name YAML would misread, and keeps a plain one plain
#[test]
fn quotes_a_name_yaml_would_misread() {
    let written = |v: &str| yaml_string(&v.into()).unwrap().to_string_lossy();
    assert_eq!(written("StradaProbeComet"), "StradaProbeComet");
    assert_eq!(written("Barrel: North"), "\"Barrel: North\"");
    assert_eq!(written("Barrel #1"), "\"Barrel #1\"");
    assert_eq!(
        yaml_scalar(&units("\"Barrel: North\"")),
        JsString::from("Barrel: North")
    );
    let p = Project::new();
    p.put(WINDMILL, PREFAB_NO_RENDERER, Some(PREFAB_GUID));
    p.put(MAIN, SCENE, Some(SCENE_GUID));
    let r = p.place(
        r#"{"scene":"Assets/Scenes/Main.unity","prefab":"Assets/Prefabs/Windmill.prefab","name":"Barrel: North"}"#,
    );
    assert!(!failed(&r));
    assert!(p.text(MAIN).contains("value: \"Barrel: North\""));
}

// it: registers the root in an empty scene's inline `m_Roots: []`
#[test]
fn registers_the_root_in_an_inline_empty_list() {
    let p = Project::new();
    p.put(WINDMILL, PREFAB_NO_RENDERER, Some(PREFAB_GUID));
    let empty = SCENE.replacen("  m_Roots:\n  - {fileID: 501}\n", "  m_Roots: []\n", 1);
    p.put("Assets/Scenes/Empty.unity", &empty, Some(&"e".repeat(32)));
    let r = p.place(
        r#"{"scene":"Assets/Scenes/Empty.unity","prefab":"Assets/Prefabs/Windmill.prefab"}"#,
    );
    assert!(!failed(&r));
    assert!(said(&r).contains("registered in SceneRoots"));
    assert!(matches(
        &p.text("Assets/Scenes/Empty.unity"),
        r"m_Roots:\n  - \{fileID: \d+\}\n"
    ));
}

// it: gives a RectTransform root a stripped RectTransform, not a Transform
#[test]
fn a_rect_transform_root_stays_a_rect_transform() {
    let p = Project::new();
    let ui = PREFAB_NO_RENDERER.replacen(
        "--- !u!4 &400\nTransform:",
        "--- !u!224 &400\nRectTransform:",
        1,
    );
    p.put("Assets/Prefabs/Panel.prefab", &ui, Some(PREFAB_GUID));
    p.put(MAIN, SCENE, Some(SCENE_GUID));
    assert_eq!(
        prefab_root(&units(&ui)).unwrap().transform_class_id,
        Some(224.0)
    );
    p.place(r#"{"scene":"Assets/Scenes/Main.unity","prefab":"Assets/Prefabs/Panel.prefab"}"#);
    let text = p.text(MAIN);
    assert!(matches(&text, r"--- !u!224 &\d+ stripped\nRectTransform:"));
    assert!(!matches(
        &text,
        r"--- !u!4 &\d+ stripped\nTransform:\n  m_CorrespondingSourceObject: \{fileID: 400"
    ));
}

// it: keeps a sprite sheet's slices (spriteMode 2) instead of flattening it
#[test]
fn keeps_a_sprite_sheets_slices() {
    let p = Project::new();
    p.write(
        WINDMILL_META,
        &format!(
            "fileFormatVersion: 2\nguid: {SPRITE_GUID}\nTextureImporter:\n  textureType: 0\n  spriteMode: 2\n"
        ),
    );
    p.put(WINDMILL, PREFAB_NO_RENDERER, Some(PREFAB_GUID));
    p.bind(BIND);
    let meta = p.text(WINDMILL_META);
    assert!(meta.contains("textureType: 8"));
    assert!(meta.contains("spriteMode: 2"));
}

// it: finds a GameObject whose serialized name is quoted
#[test]
fn finds_an_object_with_a_quoted_name() {
    let p = Project::new();
    let quoted = PREFAB_NO_RENDERER.replacen("m_Name: Windmill", "m_Name: \"Windmill: North\"", 1);
    p.put(WINDMILL, &quoted, Some(PREFAB_GUID));
    let r = p.bind(
        r#"{"target":"Assets/Prefabs/Windmill.prefab","sprite":"Assets/Art/windmill.png","objectName":"Windmill: North"}"#,
    );
    assert!(!failed(&r));
    assert!(said(&r).contains("\"Windmill: North\""));
}

// ---- sprite sheet fileIDs --------------------------------------------------------------------------
const SHEET: [(&str, &str); 3] = [
    ("21300000", "windmill_turn_a"),
    ("21300002", "windmill_turn_b"),
    ("21300004", "windmill_turn_c"),
];

fn sheet_meta(guid: &str, entries: &[(&str, &str)]) -> String {
    let table: String = entries
        .iter()
        .map(|(id, name)| format!("  - first:\n      213: {id}\n    second: {name}\n"))
        .collect();
    format!(
        "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  internalIDToNameTable:\n{table}  externalObjects: {{}}\n  textureType: 0\n  spriteMode: 2\n"
    )
}

fn named(sprite: &str) -> String {
    format!(
        r#"{{"target":"Assets/Prefabs/Windmill.prefab","sprite":"Assets/Art/windmill.png","spriteName":"{sprite}"}}"#
    )
}

fn sheet_project() -> Project {
    let p = Project::new();
    p.write(WINDMILL_META, &sheet_meta(SPRITE_GUID, &SHEET));
    p.put(WINDMILL, PREFAB_NO_RENDERER, Some(PREFAB_GUID));
    p
}

// it: binds a named sheet sprite to ITS fileID, not the 21300000 literal
#[test]
fn binds_a_sheet_sprite_to_its_own_file_id() {
    let p = sheet_project();
    let r = p.bind(&named("windmill_turn_b"));
    assert!(!failed(&r));
    assert!(said(&r).contains("fileID 21300002"));
    let renderer = of_class(&p.text(WINDMILL), 212.0)
        .remove(0)
        .text
        .to_string_lossy();
    assert!(renderer.contains(&format!(
        "m_Sprite: {{fileID: 21300002, guid: {SPRITE_GUID}, type: 3}}"
    )));
    assert!(!renderer.contains("fileID: 21300000"));
    assert!(p.text(WINDMILL_META).contains("spriteMode: 2"));
}

// it: still binds 21300000 for a single-sprite texture, named or not
#[test]
fn a_single_sprite_texture_binds_the_single_id() {
    let p = Project::new();
    p.put(WINDMILL, PREFAB_NO_RENDERER, Some(PREFAB_GUID));
    assert!(!failed(&p.bind(BIND)));
    assert!(p.text(WINDMILL).contains(&format!(
        "m_Sprite: {{fileID: 21300000, guid: {SPRITE_GUID}, type: 3}}"
    )));
    let solo = sheet_meta(OLD_SPRITE, &[("21300000", "solo")]).replacen(
        "spriteMode: 2",
        "spriteMode: 1",
        1,
    );
    p.write("Assets/Art/solo.png.meta", &solo);
    p.write("Assets/Art/solo.png", "png-bytes");
    p.put(
        "Assets/Prefabs/Solo.prefab",
        PREFAB_NO_RENDERER,
        Some(PREFAB_GUID),
    );
    let r = p.bind(
        r#"{"target":"Assets/Prefabs/Solo.prefab","sprite":"Assets/Art/solo.png","spriteName":"solo"}"#,
    );
    assert!(!failed(&r));
    assert!(p.text("Assets/Prefabs/Solo.prefab").contains(&format!(
        "m_Sprite: {{fileID: 21300000, guid: {OLD_SPRITE}, type: 3}}"
    )));
}

// it: refuses a sprite name the sheet does not hold, listing the names it does
#[test]
fn refuses_a_name_the_sheet_does_not_hold() {
    let p = sheet_project();
    let r = p.bind(&named("windmill_rest"));
    assert!(failed(&r));
    assert!(said(&r).contains("no sprite named \"windmill_rest\""));
    assert!(said(&r).contains("windmill_turn_a, windmill_turn_b, windmill_turn_c"));
    assert_eq!(of_class(&p.text(WINDMILL), 212.0).len(), 0);
}

// it: re-reads the fileID from the meta on every call — a re-slice renumbers the ids
#[test]
fn a_re_slice_is_re_read() {
    let p = sheet_project();
    assert!(!failed(&p.bind(&named("windmill_turn_b"))));
    assert!(p.text(WINDMILL).contains("m_Sprite: {fileID: 21300002"));
    p.write(
        WINDMILL_META,
        &sheet_meta(
            SPRITE_GUID,
            &[
                ("21300000", "windmill_turn_a"),
                ("21300008", "windmill_turn_b"),
                ("21300010", "windmill_turn_c"),
            ],
        ),
    );
    let second = p.bind(&named("windmill_turn_b"));
    assert!(!failed(&second));
    assert!(said(&second).contains("fileID 21300008"));
    let text = p.text(WINDMILL);
    assert!(text.contains("m_Sprite: {fileID: 21300008"));
    assert!(!text.contains("fileID: 21300002"));
    assert_eq!(of_class(&text, 212.0).len(), 1);
}

fn table(meta: &str) -> Vec<(String, String)> {
    sprite_name_table(&units(meta))
        .unwrap()
        .into_iter()
        .map(|SpriteTableEntry { file_id, name }| (file_id, name.to_string_lossy()))
        .collect()
}

fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

// it: reads the table itself: inline `first: {213: n}`, an empty table, and a quoted name
#[test]
fn reads_the_sprite_table() {
    assert_eq!(table(&sheet_meta(SPRITE_GUID, &SHEET)), pairs(&SHEET));
    assert_eq!(
        table("TextureImporter:\n  internalIDToNameTable: []\n  spriteMode: 1\n"),
        pairs(&[])
    );
    assert_eq!(
        table(
            "TextureImporter:\n  internalIDToNameTable:\n  - first: {213: 21300006}\n    second: \"windmill: north\"\n  spriteMode: 2\n"
        ),
        pairs(&[("21300006", "windmill: north")])
    );
    let p = Project::new();
    p.write(
        "Assets/Art/sheet.png.meta",
        &sheet_meta(SPRITE_GUID, &SHEET),
    );
    let error = resolve_sprite_file_id(&p.dir.join("Assets/Art/sheet.png.meta"), None).unwrap_err();
    assert!(
        error.to_string().contains("sprite SHEET with 3 sprites"),
        "{error}"
    );
}

#[test]
fn a_name_that_is_not_found_is_quoted_unit_for_unit() {
    let p = sheet_project();
    for key in ["spriteName", "objectName"] {
        let asked = if key == "objectName" {
            r#""spriteName":"windmill_turn_a","#
        } else {
            ""
        };
        let r = p.bind(&format!(
            r#"{{"target":"{WINDMILL}","sprite":"Assets/Art/windmill.png",{asked}"{key}":"a\ud800"}}"#
        ));
        assert!(failed(&r), "{key}");
        assert!(r.content.units().contains(&0xd800), "{key}: {}", said(&r));
    }
}
