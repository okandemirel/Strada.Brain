//! `module-tests-layout.test.ts`: a module's tests belong to the module.

#![allow(clippy::unwrap_used)]

mod common;

use common::core;
use std::path::Path;

use common::{content, context, execute, read};
use sb_js::json::{self, Value};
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

const BASE: &str = "Assets/Modules/GameModule";

fn create_module(include_tests: bool) -> TempDir {
    let project = TempDir::new().unwrap();
    std::fs::create_dir_all(project.join("Assets/Modules")).unwrap();
    install_declaration(&project.path());
    let result = execute(
        ModuleCreateTool,
        &format!(r#"{{"name":"Game","include_tests":{include_tests}}}"#),
        context(&project.path()),
    )
    .unwrap();
    assert!(result.is_error != Some(true), "{}", content(&result));
    project
}

fn exists(project: &TempDir, rel: &str) -> bool {
    Path::new(&project.join(&format!("{BASE}/{rel}"))).exists()
}

fn assembly(project: &TempDir, rel: &str) -> Value {
    json::parse(&read(&project.path(), &format!("{BASE}/{rel}"))).unwrap()
}

/// `assembly[key]`, a list of strings.
fn list(assembly: &Value, key: &str) -> Vec<String> {
    match assembly.get(key) {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(s) => s.to_string_lossy(),
                other => panic!("not a string: {other:?}"),
            })
            .collect(),
        other => panic!("{key} is not an array: {other:?}"),
    }
}

fn contains(assembly: &Value, key: &str, wanted: &str) -> bool {
    list(assembly, key).iter().any(|v| v == wanted)
}

#[test]
fn splits_tests_by_mode_inside_the_module() {
    let project = create_module(true);

    assert!(exists(&project, "Tests/Runtime"));
    assert!(exists(&project, "Tests/Editor"));
    assert!(!exists(&project, "Tests/Game.Modules.Game.Tests.asmdef"));
}

#[test]
fn gives_each_test_mode_an_assembly_that_can_see_the_module() {
    let project = create_module(true);

    let runtime = assembly(&project, "Tests/Runtime/Game.Modules.Game.Tests.asmdef");
    assert!(contains(&runtime, "references", "Game.Modules.Game"));
    assert!(contains(&runtime, "references", "UnityEngine.TestRunner"));
    assert!(contains(
        &runtime,
        "precompiledReferences",
        "nunit.framework.dll"
    ));
    assert!(contains(
        &runtime,
        "defineConstraints",
        "UNITY_INCLUDE_TESTS"
    ));
}

#[test]
fn constrains_the_editor_test_assembly_to_the_editor() {
    let project = create_module(true);

    let editor = assembly(
        &project,
        "Tests/Editor/Game.Modules.Game.Editor.Tests.asmdef",
    );
    assert_eq!(list(&editor, "includePlatforms"), ["Editor"]);
    assert!(contains(&editor, "references", "Game.Modules.Game"));
}

#[test]
fn creates_no_test_folders_when_tests_were_not_asked_for() {
    let project = create_module(false);
    assert!(!exists(&project, "Tests"));
}
