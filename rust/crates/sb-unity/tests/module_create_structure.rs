//! `module-create-structure.test.ts`: the tree is the one Strada.Core declares.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use common::{content, context, core, execute};
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolExecutionResult};
use sb_js::Regex;
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_unity::agents::tools::strada::module_create::ModuleCreateTool;

/// Every install of `core-declaration-fixture.ts` also writes the `package.json` a real checkout
/// carries; `common::core` does not.
fn manifest(project: &str) {
    common::put(
        project,
        &format!("{}/package.json", core::ROOT),
        r#"{"name":"com.strada.core"}"#,
    );
}

/// `installCoreDeclaration`.
fn install_declaration(project: &str) {
    core::install_declaration(project);
    manifest(project);
}

/// `installCoreLayout`.
fn install_layout(project: &str, with_layout: bool, with_templates: bool) {
    core::install_layout(project, with_layout, with_templates);
    manifest(project);
}

const MODULE: &str = "Assets/Modules/PantryModule";

struct Made {
    project: TempDir,
    result: ToolExecutionResult,
}

impl Made {
    /// Whether a module-relative path exists.
    fn has(&self, rel: &str) -> bool {
        Path::new(&self.project.join(&format!("{MODULE}/{rel}"))).exists()
    }

    fn assert_made(&self) {
        assert!(
            self.result.is_error != Some(true),
            "refused: {}",
            content(&self.result)
        );
    }
}

/// `{ name: "Pantry", ...rest }`, `rest` being JSON members with their leading comma.
fn run(project: TempDir, rest: &str) -> Made {
    let result = execute(
        ModuleCreateTool,
        &format!(r#"{{"name":"Pantry"{rest}}}"#),
        context(&project.path()),
    )
    .unwrap();
    Made { project, result }
}

fn create(rest: &str) -> Made {
    let project = TempDir::new().unwrap();
    install_declaration(&project.path());
    let made = run(project, rest);
    made.assert_made();
    made
}

fn create_in(rest: &str, with_layout: bool) -> Made {
    let project = TempDir::new().unwrap();
    install_layout(&project.path(), with_layout, true);
    run(project, rest)
}

fn matches(pattern: &str, flags: &str, text: &str) -> bool {
    Regex::new(pattern, flags).unwrap().test(text).unwrap()
}

#[test]
fn keeps_code_under_scripts() {
    let made = create(r#","include_system":true"#);
    for folder in ["Interfaces", "Services", "Systems", "Components"] {
        assert!(
            made.has(&format!("Scripts/{folder}")),
            "Scripts/{folder} missing"
        );
    }
}

#[test]
fn keeps_tests_beside_scripts_not_inside_it() {
    let made = create("");
    assert!(made.has("Tests/Runtime"));
    assert!(made.has("Tests/Editor"));
    assert!(!made.has("Scripts/Tests"));
}

#[test]
fn puts_the_asmdef_at_the_module_root() {
    let made = create("");
    let names: Vec<String> = std::fs::read_dir(made.project.join(MODULE))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().any(|n| n == "Pantry.asmdef"), "{names:?}");
}

#[test]
fn does_not_invent_a_mediators_folder() {
    let made = create("");
    assert!(!made.has("Scripts/Mediators"));
}

#[test]
fn splits_data_the_way_the_framework_declares_it() {
    let made = create(r#","include_data":true"#);
    assert!(made.has("Scripts/Data/UnityObjects"));
    assert!(made.has("Scripts/Data/ValueObjects"));
}

#[test]
fn puts_commands_and_edit_mode_code_where_the_framework_declares_them() {
    let made = create(r#","include_commands":true,"include_editor":true"#);
    assert!(made.has("Scripts/Commands"));
    assert!(made.has("Scripts/Editor"));
}

#[test]
fn creates_an_authored_asset_folder_at_the_module_root_when_asked() {
    let made = create(r#","asset_folders":["Art","Prefabs"]"#);
    assert!(made.has("Art/Models"));
    assert!(made.has("Art/Textures"));
    assert!(made.has("Prefabs"));
    assert!(!made.has("Scripts/Art"));
}

#[test]
fn creates_the_declared_asset_folders_without_being_asked() {
    let made = create("");
    for folder in ["Prefabs", "Resources", "Settings", "Scriptables"] {
        assert!(made.has(folder), "{folder} missing");
    }
    assert!(made.has("Art/Textures"));
}

#[test]
fn creates_none_of_them_when_explicitly_given_an_empty_list() {
    let made = create(r#","asset_folders":[]"#);
    assert!(!made.has("Prefabs"));
    assert!(!made.has("Resources"));
    assert!(made.has("Scripts/Services"));
}

#[test]
fn creates_only_what_was_named_when_a_list_is_given() {
    let made = create(r#","asset_folders":["Prefabs"]"#);
    assert!(made.has("Prefabs"));
    assert!(!made.has("Resources"));
}

#[test]
fn refuses_an_asset_folder_the_framework_never_declared() {
    let project = TempDir::new().unwrap();
    install_declaration(&project.path());
    let made = run(project, r#","asset_folders":["Sounds"]"#);
    assert_eq!(made.result.is_error, Some(true));
    assert!(matches("Sounds", "", &content(&made.result)));
}

#[test]
fn refuses_to_guess_when_the_framework_is_not_installed() {
    let made = run(TempDir::new().unwrap(), "");
    assert_eq!(made.result.is_error, Some(true));
    assert!(matches(
        r"Strada\.Core is not installed",
        "",
        &content(&made.result)
    ));
}

#[test]
fn describes_the_layout_it_actually_created() {
    let made = create("");
    assert!(matches(r"Scripts\/", "", &content(&made.result)));
    assert!(!matches("Mediators", "", &content(&made.result)));
}

#[test]
fn module_layout_cs_creates_the_module() {
    let made = create_in(r#","include_system":true"#, true);
    made.assert_made();
    for folder in ["Interfaces", "Services", "Systems", "Components"] {
        assert!(
            made.has(&format!("Scripts/{folder}")),
            "Scripts/{folder} missing"
        );
    }
    assert!(made.has("Tests/Runtime"));
}

#[test]
fn module_layout_cs_puts_signals_in_the_folder_the_framework_files_them_in() {
    let made = create_in(r#","include_signals":true"#, true);
    made.assert_made();
    assert!(made.has("Scripts/Events"));
    assert!(!made.has("Scripts/Signals"));
    assert!(matches(
        r"Signals.*Scripts\/Events",
        "",
        &content(&made.result)
    ));
}

#[test]
fn says_so_when_a_requested_component_has_no_folder_in_the_layout() {
    let made = create_in(r#","include_commands":true"#, true);
    made.assert_made();
    assert!(!made.has("Scripts/Commands"));
    assert!(matches("Commands", "", &content(&made.result)));
    assert!(matches("declares no folder", "", &content(&made.result)));
}

#[test]
fn tells_an_unreadable_layout_apart_from_a_missing_framework() {
    let made = create_in("", false);
    assert_eq!(made.result.is_error, Some(true));
    let text = content(&made.result);
    assert!(!matches("not installed", "", &text));
    assert!(matches("module layout could not be read", "", &text));
    assert!(matches(r"ModuleLayout\.cs", "", &text));
}

#[test]
fn calls_an_empty_framework_directory_an_incomplete_checkout() {
    let project = TempDir::new().unwrap();
    std::fs::create_dir_all(project.join(core::ROOT)).unwrap();
    let made = run(project, "");
    assert_eq!(made.result.is_error, Some(true));
    assert!(!matches("is installed", "", &content(&made.result)));
    assert!(matches(
        "checkout is incomplete",
        "",
        &content(&made.result)
    ));
    assert!(!Path::new(&made.project.join("Assets")).exists());
}

#[test]
fn describes_both_layouts_without_calling_either_one_current() {
    let schema = ModuleCreateTool.input_schema();
    let description = |key: &str| match schema
        .get("properties")
        .and_then(|p| p.get(key))
        .and_then(|p| p.get("description"))
    {
        Some(Value::String(s)) => s.to_string_lossy(),
        other => panic!("{key} has no description: {other:?}"),
    };
    for key in ["include_signals", "include_commands"] {
        assert!(!matches(r"current Strada\.Core", "i", &description(key)));
    }
    assert!(matches(
        r"Scripts\/Signals",
        "",
        &description("include_signals")
    ));
    assert!(matches(
        r"Scripts\/Events",
        "",
        &description("include_signals")
    ));
    assert!(matches(
        r"Scripts\/Commands",
        "",
        &description("include_commands")
    ));
}
