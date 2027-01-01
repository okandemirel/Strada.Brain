//! `src/security/path-guard.test.ts`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use std::fs::File;
use std::time::{Duration, SystemTime};

use paths_common::*;
use sb_replay::TempDir;
use sb_security::security::path_guard::{
    is_valid_csharp_identifier, is_valid_csharp_type, redirect_real_checkout_path,
};

#[test]
fn accepts_myclass() {
    assert!(is_valid_csharp_identifier("MyClass", false).unwrap());
}

#[test]
fn accepts_underscore_field() {
    assert!(is_valid_csharp_identifier("_field", false).unwrap());
}

#[test]
fn rejects_123bad() {
    assert!(!is_valid_csharp_identifier("123Bad", false).unwrap());
}

#[test]
fn rejects_an_empty_identifier() {
    assert!(!is_valid_csharp_identifier("", false).unwrap());
}

#[test]
fn rejects_names_exceeding_256_characters() {
    assert!(!is_valid_csharp_identifier(&"a".repeat(257), false).unwrap());
}

#[test]
fn accepts_a_dotted_name_when_allow_dots() {
    assert!(is_valid_csharp_identifier("Game.Module", true).unwrap());
}

#[test]
fn rejects_a_dotted_name_without_allow_dots() {
    assert!(!is_valid_csharp_identifier("Game.Module", false).unwrap());
}

#[test]
fn rejects_a_leading_dot() {
    assert!(!is_valid_csharp_identifier(".Bad", true).unwrap());
}

#[test]
fn accepts_float3() {
    assert!(is_valid_csharp_type("float3").unwrap());
}

#[test]
fn accepts_list_of_int() {
    assert!(is_valid_csharp_type("List<int>").unwrap());
}

#[test]
fn accepts_a_nested_dictionary() {
    assert!(is_valid_csharp_type("Dictionary<string, List<int>>").unwrap());
}

#[test]
fn accepts_an_int_array() {
    assert!(is_valid_csharp_type("int[]").unwrap());
}

#[test]
fn accepts_a_nullable_float() {
    assert!(is_valid_csharp_type("float?").unwrap());
}

#[test]
fn rejects_a_semicolon() {
    assert!(!is_valid_csharp_type("bad;inject").unwrap());
}

#[test]
fn rejects_curly_braces() {
    assert!(!is_valid_csharp_type("bad{}").unwrap());
}

#[test]
fn rejects_an_empty_type() {
    assert!(!is_valid_csharp_type("").unwrap());
}

#[test]
fn rejects_strings_containing_newline_characters() {
    assert!(!is_valid_csharp_type("int\nfoo").unwrap());
    assert!(!is_valid_csharp_type("int\rfoo").unwrap());
}

#[test]
fn accepts_a_normal_valid_path() {
    let dir = TempDir::new().unwrap();
    write(&dir.join("test.cs"), "content");
    let result = validate(&dir.path(), "test.cs", PLAIN);
    assert!(result.valid);
    assert!(result.full_path.contains("test.cs"));
}

#[test]
fn rejects_a_path_that_escapes_the_project_root() {
    let dir = TempDir::new().unwrap();
    let result = validate(&dir.path(), "../../etc/passwd", PLAIN);
    assert!(!result.valid);
    assert!(
        result
            .error
            .unwrap()
            .contains("outside the project directory")
    );
}

#[test]
fn rejects_blocked_pattern_env() {
    let dir = TempDir::new().unwrap();
    write(&dir.join(".env"), "SECRET=x");
    let result = validate(&dir.path(), ".env", PLAIN);
    assert!(!result.valid);
    assert_eq!(result.error.as_deref(), Some(SENSITIVE));
}

#[test]
fn rejects_blocked_pattern_git_config() {
    let dir = TempDir::new().unwrap();
    mkdirs(&dir.join(".git"));
    write(&dir.join(".git/config"), "");
    let result = validate(&dir.path(), ".git/config", PLAIN);
    assert!(!result.valid);
    assert_eq!(result.error.as_deref(), Some(SENSITIVE));
}

#[test]
fn rejects_blocked_pattern_node_modules() {
    let dir = TempDir::new().unwrap();
    mkdirs(&dir.join("node_modules/pkg"));
    write(&dir.join("node_modules/pkg/index.js"), "");
    let result = validate(&dir.path(), "node_modules/pkg/index.js", PLAIN);
    assert!(!result.valid);
    assert_eq!(result.error.as_deref(), Some(SENSITIVE));
}

#[test]
fn rejects_an_empty_path() {
    let dir = TempDir::new().unwrap();
    let result = validate(&dir.path(), "", PLAIN);
    assert!(!result.valid);
    assert_eq!(result.error.as_deref(), Some("Path is required"));
}

#[test]
fn accepts_a_new_file_when_the_parent_exists() {
    let dir = TempDir::new().unwrap();
    mkdirs(&dir.join("Assets"));
    let result = validate(&dir.path(), "Assets/NewFile.cs", PLAIN);
    assert!(result.valid);
}

#[test]
fn rejects_a_new_file_when_the_parent_does_not_exist() {
    let dir = TempDir::new().unwrap();
    let result = validate(&dir.path(), "NonExistent/Sub/NewFile.cs", PLAIN);
    assert!(!result.valid);
    assert_eq!(
        result.error.as_deref(),
        Some("Parent directory does not exist")
    );
}

#[test]
fn rejects_a_path_containing_a_null_byte() {
    let dir = TempDir::new().unwrap();
    let result = validate(&dir.path(), "file\0.cs", PLAIN);
    assert!(!result.valid);
    assert_eq!(
        result.error.as_deref(),
        Some("Path contains invalid characters")
    );
}

#[test]
fn accepts_the_project_root_itself() {
    let dir = TempDir::new().unwrap();
    let result = validate(&dir.path(), ".", PLAIN);
    assert!(result.valid);
}

#[test]
fn refuses_every_env_variant() {
    let value = ["STRIPE_SECRET_KEY=", "sk", "_live_", "x\n"].concat();
    for name in [
        ".env",
        ".env.local",
        ".env.production",
        ".env.production.local",
        ".env.development.local",
        ".env.test.local",
        ".env.local.bak",
        ".env.dev2",
        ".env.staging-eu",
        ".env.bak.191546",
        ".env.backup-loglevel",
        ".env.local.example",
        "config/.env.production.local",
    ] {
        let dir = TempDir::new().unwrap();
        mkdirs(&dir.join("config"));
        write(&dir.join(name), &value);
        let result = validate(&dir.path(), name, PLAIN);
        assert!(!result.valid, "{name}");
        assert_eq!(result.error.as_deref(), Some(SENSITIVE), "{name}");
    }
}

#[test]
fn still_accepts_names_that_are_not_env_files() {
    for name in [
        "environment.json",
        "Assets/Env.cs",
        ".envrc",
        "config/EnvSettings.cs",
        "env.md",
    ] {
        let dir = TempDir::new().unwrap();
        mkdirs(&dir.join("config"));
        mkdirs(&dir.join("Assets"));
        write(&dir.join(name), "x");
        assert!(validate(&dir.path(), name, PLAIN).valid, "{name}");
    }
}

#[test]
fn rewrites_a_checkout_path_into_the_lease_the_filesystem_root_included() {
    let lease = TempDir::new().unwrap();
    let (root, owner) = (lease.path(), lease.join(".strada-lease-owner.json"));
    write(&owner, &root_record("/"));
    assert_eq!(
        redirect_real_checkout_path(&root, "/Assets/a").as_deref(),
        Some(native("Assets/a").as_str())
    );
    assert_eq!(
        redirect_real_checkout_path(&root, "/").as_deref(),
        Some(".")
    );
    write(&owner, &root_record("/Users/x/Game"));
    // The owner file changed: force a distinct mtime.
    let file = File::options().write(true).open(&owner).unwrap();
    file.set_modified(SystemTime::now() + Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        redirect_real_checkout_path(&root, "/Users/x/Game/Assets/a").as_deref(),
        Some(native("Assets/a").as_str())
    );
    assert_eq!(
        redirect_real_checkout_path(&root, "/Users/x/Gamer/Assets/a"),
        None
    );
}
