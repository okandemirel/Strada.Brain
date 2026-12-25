//! `module-create-tests-default.test.ts`: tests are part of a module.

#![allow(clippy::unwrap_used)]

mod common;

use common::core;
use std::path::Path;

use common::{content, context, execute};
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

const BASE: &str = "Assets/Modules/WeatherModule";

fn create(input: &str) -> TempDir {
    let project = TempDir::new().unwrap();
    install_declaration(&project.path());
    let result = execute(ModuleCreateTool, input, context(&project.path())).unwrap();
    assert!(
        result.is_error != Some(true),
        "refused: {}",
        content(&result)
    );
    project
}

fn exists(project: &TempDir, rel: &str) -> bool {
    Path::new(&project.join(&format!("{BASE}/{rel}"))).exists()
}

fn names(project: &TempDir, rel: &str) -> Vec<String> {
    std::fs::read_dir(project.join(&format!("{BASE}/{rel}")))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn carries_tests_runtime_and_tests_editor_without_being_asked() {
    let project = create(r#"{"name":"Weather"}"#);

    assert!(exists(&project, "Tests/Runtime"));
    assert!(exists(&project, "Tests/Editor"));
}

#[test]
fn gives_each_test_folder_its_own_assembly() {
    let project = create(r#"{"name":"Weather"}"#);

    let count = |folder: &str, suffix: &str| {
        names(&project, folder)
            .iter()
            .filter(|f| f.ends_with(suffix))
            .count()
    };
    assert_eq!(count("Tests/Runtime", ".Tests.asmdef"), 1);
    assert_eq!(count("Tests/Editor", ".Editor.Tests.asmdef"), 1);
}

#[test]
fn still_omits_them_when_explicitly_told_to() {
    let project = create(r#"{"name":"Weather","include_tests":false}"#);

    assert!(!exists(&project, "Tests"));
}
