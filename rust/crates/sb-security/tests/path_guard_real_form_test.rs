//! `src/security/path-guard-real-form.test.ts`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use paths_common::*;
use sb_replay::TempDir;
use sb_security::security::path_guard::{
    PathApi, normalize_tool_path_input, project_relative_target,
};

struct Fixture {
    base: TempDir,
    real_parent: String,
    /// The root as the lease manager hands it over: through the symlink.
    root: String,
    /// The same directory as pwd, git and the compiler print it.
    real: String,
    real_base: String,
}

fn fixture() -> Fixture {
    let base = TempDir::new().unwrap();
    let real_parent = base.join("real");
    let proj = format!("{real_parent}/proj");
    mkdirs(&format!("{proj}/Assets/Scripts"));
    mkdirs(&format!("{proj}/.ssh"));
    mkdirs(&format!("{real_parent}/proj-evil"));
    mkdirs(&base.join("outside"));
    write(&format!("{proj}/Assets/Scripts/Old.cs"), "");
    write(&format!("{proj}/.env"), "KEY=1\n");
    link(&real_parent, &base.join("link"));
    // In-project symlinks: one leaving the project, one onto a blocked directory.
    link(&base.join("outside"), &format!("{proj}/Assets/out"));
    link(&format!("{proj}/.ssh"), &format!("{proj}/Assets/keys"));
    mkdirs(&format!("{proj}/Assets/Vendor"));
    link(
        &format!("{proj}/Assets/Vendor"),
        &format!("{proj}/Assets/node_modules"),
    );
    Fixture {
        root: base.join("link/proj"),
        real: real(&proj),
        real_base: real(&base.path()),
        real_parent,
        base,
    }
}

fn normalize(root: &str, input: &str) -> Result<String, &'static str> {
    normalize_tool_path_input(root, input, PathApi::native())
}

#[test]
fn accepts_an_existing_file() {
    let f = fixture();
    let named = native(&format!("{}/Assets/Scripts/Old.cs", f.real));
    let result = validate(&f.root, &named, PLAIN);
    assert_eq!(result.error, None);
    assert_eq!(result.full_path, named);
}

#[test]
fn accepts_a_new_file_in_an_existing_directory() {
    let f = fixture();
    let result = validate(
        &f.root,
        &native(&format!("{}/Assets/Scripts/New.cs", f.real)),
        PLAIN,
    );
    assert_eq!(result.error, None);
    assert!(result.valid);
}

#[test]
fn accepts_a_new_file_below_missing_directories_when_allowed() {
    let f = fixture();
    let named = native(&format!("{}/Assets/Scripts/Deep/Er/New.cs", f.real));
    let result = validate(&f.root, &named, ALLOW_MISSING);
    assert_eq!(result.error, None);
    assert!(result.valid);
}

#[test]
fn accepts_the_root_itself() {
    let f = fixture();
    assert!(validate(&f.root, &f.real, PLAIN).valid);
}

#[test]
fn still_accepts_the_lexical_and_the_relative_spelling() {
    let f = fixture();
    for spelled in [
        format!("{}/Assets/Scripts/Old.cs", f.root),
        format!("{}/Assets/Scripts/New.cs", f.root),
        "Assets/Scripts/Old.cs".to_owned(),
    ] {
        assert!(validate(&f.root, &spelled, PLAIN).valid, "{spelled}");
    }
}

#[test]
fn maps_a_real_form_absolute_path_to_a_project_relative_one() {
    let f = fixture();
    assert_eq!(
        normalize(
            &f.root,
            &native(&format!("{}/Assets/Scripts/Old.cs", f.real))
        ),
        Ok("Assets/Scripts/Old.cs".to_owned())
    );
    assert_eq!(normalize(&f.root, &f.real), Ok(".".to_owned()));
}

#[test]
fn refuses_a_sibling_sharing_the_real_roots_prefix_and_a_path_outside() {
    let f = fixture();
    let evil = format!("{}/real/proj-evil/x.cs", f.real_base);
    let outside_file = format!("{}/outside/x.cs", f.real_base);
    for outside in [&evil, &outside_file, &format!("{}/../outside.cs", f.real)] {
        let result = validate(&f.root, outside, ALLOW_MISSING);
        assert!(!result.valid, "{outside}");
        let error = result.error.unwrap();
        assert!(error.contains("outside the project"), "{outside}: {error}");
    }
    assert!(normalize(&f.root, &evil).is_err());
    assert!(normalize(&f.root, &outside_file).is_err());
}

#[test]
fn refuses_a_new_file_through_an_in_project_symlink_that_leaves_the_project() {
    let f = fixture();
    assert!(!validate(&f.root, "Assets/out/new.cs", PLAIN).valid);
    assert!(!validate(&f.root, "Assets/out/a/b/new.cs", ALLOW_MISSING).valid);
    let named = format!("{}/Assets/out/new.cs", f.real);
    assert!(!validate(&f.root, &named, PLAIN).valid);
}

#[test]
fn keeps_the_blocklist_on_the_real_form() {
    let f = fixture();
    let env = validate(&f.root, &format!("{}/.env", f.real), PLAIN);
    assert!(!env.valid);
    assert_eq!(env.error.as_deref(), Some(SENSITIVE));
}

#[test]
fn refuses_a_new_file_whose_real_location_is_a_blocked_directory() {
    let f = fixture();
    for (path, options) in [
        ("Assets/keys/new_key", PLAIN),
        ("Assets/keys/sub/new_key", ALLOW_MISSING),
    ] {
        let result = validate(&f.root, path, options);
        assert!(!result.valid, "{path}");
        assert_eq!(result.error.as_deref(), Some(SENSITIVE), "{path}");
    }
}

#[test]
fn still_refuses_a_new_file_whose_spelling_is_blocked() {
    let f = fixture();
    for (path, options) in [
        ("Assets/node_modules/new.js", PLAIN),
        ("Assets/node_modules/pkg/new.js", ALLOW_MISSING),
    ] {
        let result = validate(&f.root, path, options);
        assert!(!result.valid, "{path}");
        assert_eq!(result.error.as_deref(), Some(SENSITIVE), "{path}");
    }
}

/// Runs where the volume ignores letter case (macOS by default); elsewhere the original
/// skips it, and so does this.
#[test]
fn a_root_in_another_letter_case_names_the_file_validate_path_lands_on() {
    let f = fixture();
    if !exists(&format!("{}/PROJ", f.real_parent)) {
        return;
    }
    let other_case = f.base.join("link/PROJ");
    for name in ["Old.cs", "New.cs"] {
        let spelled = format!("{other_case}/Assets/Scripts/{name}");
        let result = validate(&f.root, &spelled, PLAIN);
        assert!(result.valid, "{spelled}");
        assert_eq!(
            project_relative_target(&f.root, &spelled),
            Some(format!("Assets/Scripts/{name}")),
            "{spelled}"
        );
    }
}
