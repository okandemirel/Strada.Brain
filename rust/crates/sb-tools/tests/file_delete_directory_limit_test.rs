//! `agents/tools/file-delete-directory-limit.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_tools::agents::tools::file_manage::{FileDeleteDirectoryTool, is_system_output_directory};
use support::*;

fn fill(root: &str, rel: &str, count: usize, name: &str, ext: &str) {
    mkdir(&join(root, &[rel]));
    for i in 0..count {
        write(&join(root, &[rel, &format!("{name}_{i}.{ext}")]), "x");
    }
}

fn frames(root: &str, rel: &str, count: usize) {
    fill(root, rel, count, "frame", "png");
}

fn files(root: &str, rel: &str, count: usize) {
    fill(root, rel, count, "f", "txt");
}

async fn delete(project: &str, path: &str) -> ToolExecutionResult {
    call(
        &FileDeleteDirectoryTool,
        &[("path", text(path))],
        &context(project),
    )
    .await
}

/// `base/project`.
fn project() -> (TempDir, String) {
    let base = TempDir::new("delete-dir-resolved-");
    let root = base.join(&["project"]);
    mkdir(&root);
    (base, root)
}

#[test]
fn names_the_system_s_own_output_directories() {
    assert!(is_system_output_directory("Recordings/harbour-run-capture"));
    assert!(is_system_output_directory("Recordings/playthrough"));
    assert!(is_system_output_directory("Logs"));
    assert!(!is_system_output_directory("Assets/Art/Generated"));
    assert!(!is_system_output_directory("Assets/Scripts"));
}

#[test]
fn claims_only_roots_something_here_actually_writes() {
    assert!(!is_system_output_directory("Artifacts/HarbourRunCapture"));
    assert!(!is_system_output_directory("Artifacts"));
    for owned in [
        "Recordings",
        "Logs",
        "Temp",
        "obj",
        "Build",
        "Builds",
        ".strada",
    ] {
        assert!(
            is_system_output_directory(&format!("{owned}/anything")),
            "{owned}"
        );
    }
}

#[test]
fn does_not_take_a_person_s_folder_for_output_because_of_its_name() {
    for authored in [
        "Assets/Scripts/Build",
        "Assets/Editor/Build",
        "Assets/Audio/Recordings",
        "Assets/Plugins/Logs",
        "Assets/Models/obj",
        "Assets/Modules/Inventory/temp",
    ] {
        assert!(!is_system_output_directory(authored), "{authored}");
    }
    assert!(is_system_output_directory("Build/StandaloneOSX"));
    assert!(is_system_output_directory(".strada/lease-changes"));
}

#[test]
fn refuses_51_files_in_a_nested_folder_named_like_an_output_folder() {
    let root = TempDir::new("delete-dir-");
    frames(&root.0, "Assets/Scripts/Build", 51);
    let project = root.0.clone();
    sb_rt::run(async move {
        let result = delete(&project, "Assets/Scripts/Build").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "limit: 50"));
    })
    .unwrap();
    assert!(exists(&root.join(&[
        "Assets",
        "Scripts",
        "Build",
        "frame_0.png"
    ])));
}

#[test]
fn removes_51_captured_frames_and_still_refuses_51_of_a_person_s_files() {
    let root = TempDir::new("delete-dir-");
    let project = root.0.clone();
    sb_rt::run(async move {
        frames(&project, "Recordings/harbour-run-capture", 51);
        let captures = delete(&project, "Recordings/harbour-run-capture").await;
        assert_ne!(captures.is_error, Some(true));
        assert!(has(&captures, "51 files removed"));

        frames(&project, "Assets/Art/Generated", 51);
        let assets = delete(&project, "Assets/Art/Generated").await;
        assert_eq!(assets.is_error, Some(true));
        assert!(has(&assets, "limit: 50"));
    })
    .unwrap();
}

#[test]
fn applies_the_ordinary_limit_to_a_path_that_only_names_an_output_folder_on_the_way() {
    let (_base, root) = project();
    files(&root, "Assets", 60);
    let project = root.clone();
    sb_rt::run(async move {
        let result = delete(&project, "Temp/../Assets").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "limit: 50"));
    })
    .unwrap();
    assert!(exists(&join(&root, &["Assets", "f_0.txt"])));
}

#[cfg(unix)]
#[test]
fn classifies_a_symlink_by_where_it_resolves_not_by_its_name() {
    let (_base, root) = project();
    files(&root, "Assets", 60);
    std::os::unix::fs::symlink(join(&root, &["Assets"]), join(&root, &["Temp"])).unwrap();
    let project = root.clone();
    sb_rt::run(async move {
        let result = delete(&project, "Temp").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "limit: 50"));
    })
    .unwrap();
    assert!(exists(&join(&root, &["Assets", "f_0.txt"])));
}

#[test]
fn reports_the_real_count_of_an_output_folder_above_fifty_files() {
    let (_base, root) = project();
    files(&root, "Temp", 100);
    sb_rt::run(async move {
        let result = delete(&root, "Temp").await;
        assert_ne!(result.is_error, Some(true));
        assert!(has(&result, "100 files removed"));
    })
    .unwrap();
}

#[test]
fn enforces_the_output_folder_limit_itself() {
    let (_base, root) = project();
    files(&root, "Temp/Captures", 2001);
    let project = root.clone();
    sb_rt::run(async move {
        let result = delete(&project, "Temp").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "limit: 2000"));
    })
    .unwrap();
    assert!(exists(&join(&root, &["Temp", "Captures", "f_0.txt"])));
}

#[cfg(unix)]
#[test]
fn refuses_an_input_that_resolves_to_a_symlinked_project_root() {
    let (base, root) = project();
    files(&root, "Assets", 1);
    let linked = base.join(&["linked-project"]);
    std::os::unix::fs::symlink(&root, &linked).unwrap();
    sb_rt::run(async move {
        let result = delete(&linked, ".strada/..").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "project root"));
    })
    .unwrap();
    assert!(exists(&join(&root, &["Assets", "f_0.txt"])));
}

#[test]
fn refuses_an_input_that_resolves_to_a_project_root_given_with_a_trailing_separator() {
    let (_base, root) = project();
    files(&root, "Assets", 1);
    let project = format!("{root}{}", std::path::MAIN_SEPARATOR);
    sb_rt::run(async move {
        let result = delete(&project, "Logs/..").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "project root"));
    })
    .unwrap();
    assert!(exists(&join(&root, &["Assets", "f_0.txt"])));
}

#[test]
fn does_not_mistake_a_directory_whose_name_starts_with_dot_dot_for_the_root() {
    let (_base, root) = project();
    files(&root, "..cache", 2);
    sb_rt::run(async move {
        let result = delete(&root, "..cache").await;
        assert_ne!(result.is_error, Some(true));
        assert!(has(&result, "2 files removed"));
    })
    .unwrap();
}
