//! `module-create-naming.test.ts`: the `Module` suffix is part of the name, once.

#![allow(clippy::unwrap_used)]

mod common;

use common::core;
use std::path::Path;

use common::{content, context, execute, read};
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

fn create(name: &str) -> TempDir {
    let project = TempDir::new().unwrap();
    install_declaration(&project.path());
    let result = execute(
        ModuleCreateTool,
        &format!(r#"{{"name":"{name}"}}"#),
        context(&project.path()),
    )
    .unwrap();
    assert!(
        result.is_error != Some(true),
        "refused: {}",
        content(&result)
    );
    project
}

fn exists(project: &TempDir, rel: &str) -> bool {
    Path::new(&project.join(rel)).exists()
}

const CONFIG: &str = "Assets/Modules/OrreryModule/Scripts/OrreryModuleConfig.cs";

#[test]
fn does_not_double_the_suffix_in_the_config_class() {
    let project = create("OrreryModule");

    assert!(
        exists(&project, CONFIG),
        "config file is not where the framework expects it"
    );
    let code = read(&project.path(), CONFIG);
    assert!(code.contains("class OrreryModuleConfig : ModuleConfig"));
    assert!(!code.contains("OrreryModuleModuleConfig"));
}

#[test]
fn does_not_double_it_in_the_asset_menu_either() {
    let project = create("OrreryModule");
    let code = read(&project.path(), CONFIG);

    assert!(code.contains(r#"menuName = "Strada/Modules/Orrery""#));
    assert!(
        !Regex::new(r#"Modules\/OrreryModule""#, "")
            .unwrap()
            .test(&code)
            .unwrap()
    );
}

#[test]
fn puts_the_module_in_one_orrery_module_folder() {
    let project = create("OrreryModule");

    assert!(exists(&project, "Assets/Modules/OrreryModule"));
    assert!(!exists(&project, "Assets/Modules/OrreryModuleModule"));
}

#[test]
fn lands_in_the_same_place_with_or_without_the_suffix() {
    let with_suffix = create("OrreryModule");
    let without = create("Orrery");

    for file in ["Assets/Modules/OrreryModule/Orrery.asmdef", CONFIG] {
        assert!(
            exists(&with_suffix, file),
            "{file} missing for \"OrreryModule\""
        );
        assert!(exists(&without, file), "{file} missing for \"Orrery\"");
    }
}

#[test]
fn leaves_a_name_that_merely_contains_the_word_alone() {
    let project = create("Modulator");
    assert!(exists(&project, "Assets/Modules/ModulatorModule"));
}
