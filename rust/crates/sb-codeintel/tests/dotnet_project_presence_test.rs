//! `agents/dotnet-project-presence.test.ts`.

#![allow(clippy::unwrap_used)]

use std::fs;

use sb_codeintel::agents::dotnet_project_presence::*;
use sb_replay::TempDir;

fn project(files: &[&str]) -> TempDir {
    let root = TempDir::new().unwrap();
    for file in files {
        fs::write(format!("{}/{file}", root.path()), "").unwrap();
    }
    root
}

#[test]
fn finds_a_solution() {
    assert!(has_dotnet_project_file(
        &project(&["Clockworks.sln"]).path()
    ));
}

#[test]
fn finds_a_project_file() {
    let root = project(&["Assembly-CSharp.csproj"]);
    assert!(has_dotnet_project_file(&root.path()));
}

#[test]
fn finds_nothing_in_a_unity_project_the_editor_has_never_opened() {
    let root = project(&[]);
    fs::create_dir(format!("{}/Assets", root.path())).unwrap();
    fs::create_dir(format!("{}/Packages", root.path())).unwrap();
    assert!(!has_dotnet_project_file(&root.path()));
}

#[test]
fn is_not_fooled_by_a_similar_name() {
    let root = project(&["notes.csproj.md", "solution.sln.bak"]);
    assert!(!has_dotnet_project_file(&root.path()));
}

#[test]
fn says_no_for_a_directory_it_cannot_read() {
    let root = project(&[]);
    let missing = format!("{}/does-not-exist-anywhere", root.path());
    assert!(!has_dotnet_project_file(&missing));
}

#[test]
fn notices_a_solution_that_appears_mid_run() {
    let root = project(&[]);
    let mut presence = DotnetProjectPresence::new(root.path());
    assert!(!presence.check());
    fs::write(format!("{}/Clockworks.sln", root.path()), "").unwrap();
    assert!(presence.check());
}

#[test]
fn does_not_re_scan_once_it_has_found_one() {
    let root = project(&["Clockworks.sln"]);
    let mut presence = DotnetProjectPresence::new(root.path());
    assert!(presence.check());
    assert!(DotnetProjectPresence::new(root.path()).check());
    assert!(presence.check());
}

#[test]
fn names_the_two_that_cannot_run_without_one() {
    let mut names: Vec<&str> = DOTNET_PROJECT_TOOLS.to_vec();
    names.sort_unstable();
    assert_eq!(names, ["dotnet_build", "dotnet_test"]);
}
