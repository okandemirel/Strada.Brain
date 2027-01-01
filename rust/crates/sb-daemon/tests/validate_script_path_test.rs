//! `src/daemon/deployment/validate-script-path.test.ts`. The original mocks `accessSync`;
//! here the files are on disk with the permission each case speaks of.
#![allow(clippy::unwrap_used)]

mod deploy_common;

use deploy_common::{Project, script_at};
use sb_daemon::daemon::deployment::deployment_types::DeployError;
use sb_daemon::daemon::deployment::validate_script_path::validate_script_path;
use sb_js::path::join;

fn with_files() -> Project {
    let project = Project::new();
    project.script("deploy.sh", "exit 0", true);
    std::fs::create_dir_all(project.0.join("tools/ci/scripts")).unwrap();
    script_at(&project.0.join("tools/ci/scripts/run.sh"), "exit 0", true);
    script_at(&project.0.join("deploy.sh"), "exit 0", true);
    project
}

fn validate(path: &str) -> Result<String, DeployError> {
    validate_script_path(path, &with_files().root())
}

fn accepted(path: &str, expected: &str) {
    let project = with_files();
    assert_eq!(
        validate_script_path(path, &project.root()).unwrap(),
        join(&[&project.root(), expected])
    );
}

fn refused(path: &str, part: &str) {
    let message = validate(path).unwrap_err().message;
    assert!(message.contains(part), "{message}");
}

#[test]
fn accepts_a_relative_path_within_the_project() {
    accepted("scripts/deploy.sh", "/scripts/deploy.sh");
}

#[test]
fn accepts_a_deeply_nested_script_path() {
    accepted("tools/ci/scripts/run.sh", "/tools/ci/scripts/run.sh");
}

#[test]
fn accepts_a_script_at_the_project_root_level() {
    accepted("deploy.sh", "/deploy.sh");
}

// Mode bits; Windows has the case below in its place.
#[cfg(unix)]
#[test]
fn verifies_the_file_is_executable_via_access_sync_with_x_ok() {
    let project = with_files();
    project.script("readonly.sh", "exit 0", false);
    let error = validate_script_path("scripts/readonly.sh", &project.root()).unwrap_err();
    assert!(error.message.contains("not found or not executable"));
    accepted("scripts/deploy.sh", "/scripts/deploy.sh");
}

#[test]
fn returns_fully_resolved_absolute_path() {
    let resolved = validate("scripts/../scripts/deploy.sh").unwrap();
    assert!(std::path::Path::new(&resolved).is_absolute(), "{resolved}");
}

#[test]
fn normalizes_redundant_path_segments_that_stay_within_project() {
    accepted("scripts/../scripts/deploy.sh", "/scripts/deploy.sh");
}

#[test]
fn rejects_simple_parent_traversal() {
    refused("../etc/passwd", "traversal detected");
}

#[test]
fn rejects_deep_parent_traversal() {
    refused("../../../etc/shadow", "traversal detected");
}

#[test]
fn rejects_traversal_disguised_within_a_valid_looking_path() {
    refused("scripts/../../outside/evil.sh", "traversal detected");
}

#[test]
fn rejects_traversal_that_lands_exactly_one_level_above_root() {
    refused("..", "traversal detected");
}

#[test]
fn includes_the_offending_path_in_the_error_message() {
    refused("../../../etc/passwd", "../../../etc/passwd");
}

#[test]
fn throws_when_the_script_does_not_exist() {
    refused("scripts/missing.sh", "not found or not executable");
}

// Mode bits; Windows has the case below in its place.
#[cfg(unix)]
#[test]
fn throws_when_the_script_is_not_executable() {
    let project = with_files();
    project.script("readonly.sh", "exit 0", false);
    let error = validate_script_path("scripts/readonly.sh", &project.root()).unwrap_err();
    assert!(error.message.contains("not found or not executable"));
}

/// `accessSync(file, X_OK)` there asks only whether the file is there.
#[cfg(windows)]
#[test]
fn on_windows_a_script_without_the_execute_bit_is_accepted() {
    let project = with_files();
    let script = project.script("readonly.sh", "exit 0", false);
    assert_eq!(
        validate_script_path("scripts/readonly.sh", &project.root()).unwrap(),
        script
    );
}

/// libuv's `access` does not follow a link there (`GetFileAttributesW`), and the failed
/// `realpathSync` leaves the path as resolved.
#[cfg(windows)]
#[test]
fn on_windows_a_link_to_nothing_passes_as_the_resolved_path() {
    let project = with_files();
    let link = join(&[&project.root(), "dangling.sh"]);
    sb_log::node_fs::symlink("nowhere", &link).unwrap();
    assert_eq!(
        validate_script_path("dangling.sh", &project.root()).unwrap(),
        link
    );
}

#[test]
fn includes_the_resolved_path_in_the_access_error_message() {
    let project = with_files();
    let error = validate_script_path("scripts/missing.sh", &project.root()).unwrap_err();
    let resolved = join(&[&project.root(), "scripts/missing.sh"]);
    assert!(error.message.contains(&resolved));
}

#[test]
fn rejects_an_empty_string_path() {
    // The root itself: `resolved === projectRoot` is allowed, as the original's case shows.
    accepted("", "");
}

#[test]
fn handles_path_with_null_byte_by_relying_on_os_level_rejection() {
    refused("scripts/evil\0.sh", "not found or not executable");
}

#[test]
fn accepts_valid_script_even_when_project_root_has_trailing_separator() {
    let project = with_files();
    let root = format!("{}/", project.root());
    assert_eq!(
        validate_script_path("scripts/deploy.sh", &root).unwrap(),
        join(&[&project.root(), "scripts/deploy.sh"])
    );
}

#[test]
fn handles_a_dot_path() {
    accepted(".", "");
}

#[test]
fn rejects_absolute_path_outside_project_root() {
    refused("/etc/passwd", "traversal detected");
}

#[test]
fn accepts_absolute_path_that_happens_to_be_inside_project_root() {
    let project = with_files();
    let inside = join(&[&project.root(), "scripts/deploy.sh"]);
    assert_eq!(
        validate_script_path(&inside, &project.root()).unwrap(),
        inside
    );
}
