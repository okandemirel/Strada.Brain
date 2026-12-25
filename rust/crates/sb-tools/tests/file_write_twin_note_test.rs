//! `agents/tools/file-write-twin-note.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_tools::agents::tools::file_write::FileWriteTool;
use support::*;

const EXISTING: &str = "Assets/Modules/PantryModule/Scripts/Interfaces/IPantryService.cs";

/// One write into a project whose interface already exists under `Scripts/Interfaces`.
fn write_in_project(path: &str, body: &str, also: &[&str]) -> ToolExecutionResult {
    let root = TempDir::new("strada-twin-");
    write(&root.join(&[EXISTING]), "interface IPantryService {}");
    mkdir(&root.join(&["Assets/Modules/PantryModule/Scripts/Services"]));
    for twin in also {
        write(&root.join(&[twin]), "interface IPantryService {}");
    }
    let (project, path, body) = (root.0.clone(), path.to_owned(), body.to_owned());
    sb_rt::run(async move {
        call(
            &FileWriteTool,
            &[("path", text(&path)), ("content", text(&body))],
            &context(&project),
        )
        .await
    })
    .unwrap()
}

#[test]
fn says_where_the_other_one_is() {
    let result = write_in_project(
        "Assets/Modules/PantryModule/Scripts/Services/IPantryService.cs",
        "interface IPantryService {}",
        &[],
    );
    assert_ne!(result.is_error, Some(true));
    assert!(has(&result, "Interfaces"));
    assert!(has(&result, "IPantryService.cs"));
}

#[test]
fn says_nothing_extra_for_a_name_the_project_does_not_already_use() {
    let result = write_in_project(
        "Assets/Modules/PantryModule/Scripts/Services/AuditTrailService.cs",
        "class AuditTrailService {}",
        &[],
    );
    assert!(!has(&result, "also exists"));
}

#[test]
fn does_not_warn_when_overwriting_the_file_itself() {
    // In the original the cases share a project, so a twin of the name is there by now.
    let result = write_in_project(
        EXISTING,
        "interface IPantryService { void Tick(); }",
        &["Assets/Modules/PantryModule/Scripts/Services/IPantryService.cs"],
    );
    assert!(!has(&result, "also exists"));
}
