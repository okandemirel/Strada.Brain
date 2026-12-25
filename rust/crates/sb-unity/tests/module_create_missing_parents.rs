//! `module-create-missing-parents.test.ts`: the first module in a project.

#![allow(clippy::unwrap_used)]

mod common;

use common::core;
use std::path::Path;

use common::{content, context, execute};
use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::Regex;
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

/// An empty project: no `Assets/`, no `Modules/`.
fn empty_project() -> TempDir {
    let root = TempDir::new().unwrap();
    install_declaration(&root.path());
    root
}

fn run(project: &TempDir, input: &str) -> ToolExecutionResult {
    execute(ModuleCreateTool, input, context(&project.path())).unwrap()
}

#[test]
fn creates_a_module_under_a_modules_folder_that_does_not_exist_yet() {
    let project = empty_project();

    let result = run(
        &project,
        r#"{"name":"Apiary","namespace":"Game.Modules.Apiary","path":"Assets/Modules/ApiaryModule"}"#,
    );

    assert!(
        result.is_error != Some(true),
        "refused: {}",
        content(&result)
    );
    assert!(Path::new(&project.join("Assets/Modules/ApiaryModule")).exists());
    assert!(Path::new(&project.join("Assets/Modules/ApiaryModule/Apiary.asmdef")).exists());
}

#[test]
fn still_refuses_a_path_that_escapes_the_project() {
    // The escape target's parent is created for real, outside the project.
    let project = empty_project();
    let outside = TempDir::new().unwrap();
    let outside_path = outside.path();
    let name = Path::new(&outside_path)
        .file_name()
        .unwrap()
        .to_str()
        .unwrap();

    let result = run(
        &project,
        &format!(
            r#"{{"name":"Escape","namespace":"Game.Modules.Escape","path":"../{name}/EscapeModule"}}"#
        ),
    );

    assert_eq!(result.is_error, Some(true));
    assert!(
        Regex::new("outside the project", "i")
            .unwrap()
            .test(&content(&result))
            .unwrap(),
        "{}",
        content(&result)
    );
    assert!(!Path::new(&outside.join("EscapeModule")).exists());
}
