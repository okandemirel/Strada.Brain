//! `src/security/path-guard-framework-packages.test.ts`. The file tools are not ported: their
//! cases ask the guard with the options each tool passes it.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use paths_common::*;
use sb_replay::TempDir;
use sb_security::agents::tools::file_write::write_file_inside_root;
use sb_security::security::framework_package_path::is_framework_package_path;
use sb_security::security::path_guard::PathValidationResult;

const CORE_FILE: &str = "Packages/Submodules/Strada.Core/Runtime/Service.cs";

fn project() -> TempDir {
    let project = TempDir::new().unwrap();
    mkdirs(&project.join("Packages/Submodules/Strada.Core/Runtime"));
    mkdirs(&project.join("Assets/Scripts"));
    write(
        &project.join(CORE_FILE),
        "namespace Fw { public class Service {} }\n",
    );
    write(
        &project.join("Packages/manifest.json"),
        "{\"dependencies\":{}}\n",
    );
    project
}

fn refused_as_framework(result: &PathValidationResult) {
    assert!(!result.valid);
    let error = result.error.as_deref().unwrap();
    assert!(error.contains("framework package"), "{error}");
}

#[test]
fn names_every_place_a_strada_package_is_installed() {
    for path in [
        "Packages/Submodules/Strada.Core/Runtime/X.cs",
        "Packages/Submodules/Strada.Modules",
        "packages/submodules/strada.mcp/src/index.ts",
        "Packages\\Submodules\\Strada.Core\\Editor\\X.cs",
        "Packages/com.strada.core/package.json",
        "Packages/Strada.Core/Runtime/X.cs",
        "Assets/Strada.MCP/unity-package/com.strada.mcp/Editor/X.cs",
        "Assets/Strada.MCP.meta",
        "./Packages/Submodules/Strada.Core/docs/note.md",
    ] {
        assert!(is_framework_package_path(path).unwrap(), "{path}");
    }
}

#[test]
fn leaves_the_games_own_code_and_the_manifest_alone() {
    for path in [
        "Assets/Scripts/Strada.Core.Extensions.cs",
        "Assets/Modules/Combat/CombatModule.cs",
        "Packages/manifest.json",
        "Packages/packages-lock.json",
        "Packages/Submodules",
        "Assets/StradaGame/Main.cs",
        "../Strada.Core/Runtime/X.cs",
    ] {
        assert!(!is_framework_package_path(path).unwrap(), "{path}");
    }
}

#[test]
fn refuses_a_write_into_a_framework_package_and_still_allows_reading_it() {
    let project = project();
    let written = validate(&project.path(), CORE_FILE, WRITE);
    refused_as_framework(&written);
    assert!(written.error.unwrap().contains("Strada.Core"));

    assert!(validate(&project.path(), CORE_FILE, PLAIN).valid);
}

#[test]
fn refuses_a_new_file_under_a_folder_that_does_not_exist_yet() {
    let project = project();
    let check = validate(
        &project.path(),
        "Packages/Submodules/Strada.Core/notes/run-1.md",
        WRITE_ALLOW_MISSING,
    );
    assert!(!check.valid);
}

#[test]
fn judges_where_the_write_lands() {
    let project = project();
    assert!(!validate(&project.path(), &project.join(CORE_FILE), WRITE).valid);
    link(
        &project.join("Packages/Submodules/Strada.Core"),
        &project.join("Assets/FrameworkLink"),
    );
    let through = validate(
        &project.path(),
        "Assets/FrameworkLink/Runtime/Service.cs",
        WRITE,
    );
    assert!(!through.valid);
}

#[test]
fn allows_a_write_into_the_games_own_code() {
    let project = project();
    assert!(validate(&project.path(), "Assets/Scripts/Player.cs", WRITE).valid);
    assert!(validate(&project.path(), "Packages/manifest.json", WRITE).valid);
}

#[test]
fn guard_half_of_file_write() {
    let project = project();
    let result = validate(
        &project.path(),
        "Packages/Submodules/Strada.Core/docs/report.md",
        WRITE_ALLOW_MISSING,
    );
    refused_as_framework(&result);
    assert!(!exists(
        &project.join("Packages/Submodules/Strada.Core/docs")
    ));
}

#[test]
fn guard_half_of_file_edit() {
    let project = project();
    refused_as_framework(&validate(&project.path(), CORE_FILE, WRITE));
}

#[test]
fn guard_half_of_file_delete_and_file_rename() {
    let project = project();
    // file_delete, and the old path of file_rename.
    refused_as_framework(&validate(&project.path(), CORE_FILE, WRITE));
    assert!(exists(&project.join(CORE_FILE)));
    write(&project.join("Assets/Scripts/Mine.cs"), "// mine\n");
    assert!(validate(&project.path(), "Assets/Scripts/Mine.cs", WRITE).valid);
    // The new path of file_rename.
    refused_as_framework(&validate(
        &project.path(),
        "Packages/Submodules/Strada.Core/Runtime/Mine.cs",
        WRITE_ALLOW_MISSING,
    ));
}

#[test]
fn guard_and_write_of_the_games_own_files() {
    let project = project();
    let check = validate(
        &project.path(),
        "Assets/Scripts/Player.cs",
        WRITE_ALLOW_MISSING,
    );
    assert!(check.valid);
    let (root, target) = (project.path(), check.full_path);
    on_spine(async move {
        write_file_inside_root(&root, &target, "// player", false)
            .await
            .map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(read(&project.join("Assets/Scripts/Player.cs")), "// player");
}
