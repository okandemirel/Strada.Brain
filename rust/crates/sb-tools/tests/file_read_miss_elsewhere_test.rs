//! `agents/tools/file-read-miss-elsewhere.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_tools::agents::tools::file_read::FileReadTool;
use support::*;

const MODELS: &str = "Assets/Modules/TideModule/Scripts/Models";

/// A file sought in one folder of a module while it lives in a sibling folder of the same one.
fn miss(path: &str) -> ToolExecutionResult {
    let root = TempDir::new("strada-miss-");
    write(&root.join(&[MODELS, "TideChart.cs"]), "class TideChart {}");
    write(
        &root.join(&["Assets/Modules/TideModule/Scripts/Data/Notes.txt"]),
        "x",
    );
    write(
        &root.join(&["Library/ScriptAssemblies/TideChart.cs"]),
        "stale build output",
    );
    let (project, path) = (root.0.clone(), path.to_owned());
    sb_rt::run(
        async move { call(&FileReadTool, &[("path", text(&path))], &context(&project)).await },
    )
    .unwrap()
}

#[test]
fn names_where_that_filename_actually_is() {
    let result = miss("Assets/Modules/TideModule/Scripts/Data/TideChart.cs");
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, &join(MODELS, &["TideChart.cs"])));
    // The old hint described the directory it looked in; that is the wrong answer here.
    assert!(!has(&result, "Notes.txt"));
}

#[test]
fn does_not_offer_build_output_as_the_file_the_caller_meant() {
    let result = miss("Assets/Modules/TideModule/Scripts/Data/TideChart.cs");
    assert!(!has(&result, "Library"));
}

#[test]
fn falls_back_to_the_neighbouring_names_when_the_name_is_nowhere() {
    let result = miss("Assets/Modules/TideModule/Scripts/Data/Missing.cs");
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "Notes.txt"));
}

#[test]
fn helps_the_same_way_when_the_missing_file_s_parent_does_not_exist_either() {
    let result = miss("Assets/Modules/TideModule/Scripts/Interfaces/TideChart.cs");
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "file not found"));
    assert!(has(&result, &join(MODELS, &["TideChart.cs"])));
}
