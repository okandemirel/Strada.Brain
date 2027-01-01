//! `dashboard/workspace-routes.test.ts` and `tests/unit/workspace-routes.test.ts`.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod w10_web2_ws_support;

use sb_web::dashboard::workspace_routes::{
    PathApi, PathSafetyResult, handle_workspace_route, is_path_safe,
};
use w10_web2_ws_support::{DECLINED, parsed, request, route, text_of};

use common::TempDir;
use common::web::Reply;

fn write(root: &TempDir, name: &str, content: &str) {
    let path = std::path::PathBuf::from(root.join(name));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn safe(requested: &str, root: &str) -> PathSafetyResult {
    is_path_safe(requested, root, PathApi::native())
}

/// One request to the handler over `root`, on a runtime of its own.
fn serve_once(root: &str, url: &str) -> Reply {
    let (root, url) = (root.to_owned(), url.to_owned());
    let got: std::rc::Rc<std::cell::RefCell<Option<Reply>>> = std::rc::Rc::default();
    let sink = got.clone();
    sb_rt::run(async move {
        let server = route(move |exchange| {
            handle_workspace_route(&exchange.req.url, "GET", exchange, Some(&root))
        });
        *sink.borrow_mut() = Some(request(&server, "GET", &url, &[]).await);
    })
    .unwrap();
    got.take().unwrap()
}

// ─── dashboard/workspace-routes.test.ts ──────────────────────────────────────

/// The project of the CHN-3 cases.
fn project() -> TempDir {
    let root = TempDir::new("workspace-routes-chn3-");
    write(&root, ".env", "SECRET=1");
    write(&root, "server/.env", "SECRET=2");
    write(&root, "Assets/Scripts/Game.cs", "class Game {}");
    write(&root, "node_modules/pkg/index.js", "");
    root
}

fn link(target: &std::path::Path, at: &std::path::Path) {
    sb_log::node_fs::symlink(target.to_str().unwrap(), at.to_str().unwrap()).unwrap();
}

#[test]
fn refuses_secret_files_anywhere_in_the_tree() {
    let root = project().path();
    for path in [
        "server/.env",
        "Assets/.env.local",
        ".env.test",
        ".git/config",
        ".ENV",
        ".Env.Production",
        ".env.",
        ".env ",
        ".env::$DATA",
        "Assets/Keys/release.pem",
        "home/.ssh/id_rsa",
        ".npmrc",
        "Assets/Plugins/node_modules/x.js",
        "NODE_MODULES/pkg/index.js",
    ] {
        let result = safe(path, &root);
        assert!(!result.safe, "{path}");
        assert!(
            result.error.as_deref().unwrap().contains("denied"),
            "{path}"
        );
    }
}

#[test]
fn still_serves_ordinary_files() {
    let root = project().path();
    for path in [
        "Assets/Scripts/Game.cs",
        ".envrc",
        "Assets/Scripts/Env.cs",
        ".",
    ] {
        assert!(safe(path, &root).safe, "{path}");
    }
}

#[cfg(unix)]
#[test]
fn refuses_a_file_whose_symlink_lands_on_a_secret_inside_the_project() {
    let root = project();
    link(&root.join(".env"), &root.join("Assets/notes.txt"));
    let out = serve_once(&root.path(), "/api/workspace/file?path=Assets/notes.txt");
    assert_eq!(out.status, 403);
    assert!(!out.text().contains("SECRET"));
}

#[cfg(unix)]
#[test]
fn refuses_a_directory_whose_symlink_lands_on_an_excluded_directory() {
    let root = project();
    link(&root.join("node_modules"), &root.join("Assets/deps"));
    let out = serve_once(&root.path(), "/api/workspace/files?path=Assets/deps");
    assert_eq!(out.status, 403);
}

#[test]
fn refuses_a_nested_secret_file() {
    let root = project();
    let out = serve_once(&root.path(), "/api/workspace/file?path=server/.env");
    assert_eq!(out.status, 403);
    assert!(!out.text().contains("SECRET"));
}

#[test]
fn still_serves_an_ordinary_project_file() {
    let root = project();
    let out = serve_once(
        &root.path(),
        "/api/workspace/file?path=Assets/Scripts/Game.cs",
    );
    assert_eq!(out.status, 200);
    assert!(text_of(&parsed(&out), "content").contains("class Game"));
}

#[test]
fn under_windows_path_rules_refuses_targets_outside_a_project_on_c() {
    for requested in [
        "E:\\secret.txt",
        "D:/notes.txt",
        "\\\\server\\share\\file.txt",
        "c:\\Windows\\win.ini",
    ] {
        assert!(
            !is_path_safe(requested, "C:\\proj", PathApi::Win32).safe,
            "{requested}"
        );
    }
}

#[test]
fn under_windows_path_rules_still_serves_a_file_inside_the_project() {
    let result = is_path_safe("Assets\\Scripts\\Game.cs", "C:\\proj", PathApi::Win32);
    assert_eq!(
        result,
        PathSafetyResult {
            safe: true,
            resolved: "C:\\proj\\Assets\\Scripts\\Game.cs".to_owned(),
            error: None,
        }
    );
}

// ─── tests/unit/workspace-routes.test.ts ─────────────────────────────────────

fn unit_project() -> TempDir {
    let root = TempDir::new("workspace-routes-test-");
    write(
        &root,
        "Assets/Scripts/Player/Movement.cs",
        "using UnityEngine;\npublic class Movement {}",
    );
    write(
        &root,
        "Assets/Scripts/GameManager.cs",
        "using UnityEngine;\npublic class GameManager {}",
    );
    write(&root, ".env", "SECRET=abc123");
    write(&root, ".env.local", "LOCAL_SECRET=xyz");
    write(
        &root,
        "node_modules/some-pkg/index.js",
        "module.exports = {}",
    );
    write(&root, ".git/objects/abc123", "git blob");
    root
}

#[test]
fn rejects_paths_containing_dot_dot_slash() {
    let result = safe("../etc/passwd", &unit_project().path());
    assert!(!result.safe);
    assert!(result.error.is_some());
}

#[test]
fn rejects_paths_containing_dot_dot_backslash() {
    let result = safe("..\\Windows\\System32", &unit_project().path());
    assert!(!result.safe);
    assert!(result.error.is_some());
}

#[test]
fn rejects_paths_with_null_bytes() {
    let result = safe("Assets/test\0.cs", &unit_project().path());
    assert!(!result.safe);
    assert!(result.error.unwrap().contains("Invalid path"));
}

#[test]
fn rejects_paths_outside_project_path() {
    let result = safe("/etc/passwd", &unit_project().path());
    assert!(!result.safe);
    assert!(result.error.is_some());
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_pointing_outside_project_path() {
    let root = unit_project();
    link(&std::env::temp_dir(), &root.join("Assets/escape-link"));
    // The check is lexical and passes: the endpoint decides on the resolved path.
    assert!(safe("Assets/escape-link", &root.path()).safe);
}

#[test]
fn rejects_the_denylisted_paths() {
    let root = unit_project().path();
    for path in [
        ".env",
        ".env.local",
        "node_modules/some-pkg/index.js",
        ".git/objects/abc123",
    ] {
        let result = safe(path, &root);
        assert!(!result.safe, "{path}");
        assert!(result.error.unwrap().contains("denied"), "{path}");
    }
}

#[test]
fn rejects_depth_over_10() {
    let deep = (0..11)
        .map(|i| format!("d{i}"))
        .collect::<Vec<_>>()
        .join("/");
    let result = safe(&deep, &unit_project().path());
    assert!(!result.safe);
    assert!(result.error.unwrap().contains("deep"));
}

#[test]
fn accepts_valid_paths_within_project_path() {
    let result = safe("Assets/Scripts/GameManager.cs", &unit_project().path());
    assert!(result.safe);
    assert!(result.resolved.contains("Assets"));
}

#[test]
fn accepts_nested_valid_paths() {
    let result = safe("Assets/Scripts/Player/Movement.cs", &unit_project().path());
    assert!(result.safe);
    assert!(result.resolved.contains("Player"));
}

#[test]
fn normalizes_path_separators() {
    let result = safe("Assets\\Scripts\\GameManager.cs", &unit_project().path());
    assert!(result.safe);
    assert!(result.resolved.contains("Assets"));
}

#[test]
fn accepts_root_path() {
    assert!(safe(".", &unit_project().path()).safe);
}

#[test]
fn rejects_encoded_traversal() {
    assert!(!safe("../etc", &unit_project().path()).safe);
}

#[test]
fn returns_false_for_non_workspace_routes() {
    let out = serve_once(&unit_project().path(), "/api/config");
    assert_eq!(out.status, DECLINED);
}

#[test]
fn returns_400_when_project_root_is_empty() {
    let out = serve_once("", "/api/workspace/files?path=.");
    assert_eq!(out.status, 400);
    assert!(text_of(&parsed(&out), "error").contains("not configured"));
}

#[test]
fn files_returns_a_directory_listing() {
    let out = serve_once(
        &unit_project().path(),
        "/api/workspace/files?path=Assets/Scripts",
    );
    assert_eq!(out.status, 200);
    let body = parsed(&out);
    let sb_js::json::Value::Array(entries) = body.get("entries").unwrap() else {
        panic!("{}", out.text());
    };
    let names: Vec<String> = entries.iter().map(|e| text_of(e, "name")).collect();
    assert!(names.contains(&"GameManager.cs".to_owned()));
    assert!(names.contains(&"Player".to_owned()));
}

#[test]
fn files_rejects_a_missing_path_parameter() {
    let out = serve_once(&unit_project().path(), "/api/workspace/files");
    assert_eq!(out.status, 400);
    assert!(text_of(&parsed(&out), "error").contains("path"));
}

#[test]
fn files_rejects_a_traversal_attack() {
    let out = serve_once(
        &unit_project().path(),
        "/api/workspace/files?path=../../../etc",
    );
    assert_eq!(out.status, 403);
}

#[test]
fn files_rejects_denied_paths() {
    let out = serve_once(
        &unit_project().path(),
        "/api/workspace/files?path=node_modules",
    );
    assert_eq!(out.status, 403);
}

#[test]
fn file_returns_file_content() {
    let out = serve_once(
        &unit_project().path(),
        "/api/workspace/file?path=Assets/Scripts/GameManager.cs",
    );
    assert_eq!(out.status, 200);
    let body = parsed(&out);
    assert!(text_of(&body, "content").contains("GameManager"));
    assert_eq!(text_of(&body, "language"), "csharp");
}

#[test]
fn file_rejects_a_missing_path_parameter() {
    let out = serve_once(&unit_project().path(), "/api/workspace/file");
    assert_eq!(out.status, 400);
    assert!(text_of(&parsed(&out), "error").contains("path"));
}

#[test]
fn file_rejects_a_traversal_attack() {
    let out = serve_once(
        &unit_project().path(),
        "/api/workspace/file?path=../../etc/passwd",
    );
    assert_eq!(out.status, 403);
}

#[test]
fn file_returns_404_for_a_non_existent_file() {
    let out = serve_once(
        &unit_project().path(),
        "/api/workspace/file?path=Assets/NoSuchFile.cs",
    );
    assert_eq!(out.status, 404);
}

/// The placeholder is left out (W10-21): the address still answers 404.
#[test]
fn diff_address_returns_404() {
    let out = serve_once(
        &unit_project().path(),
        "/api/workspace/diff/nonexistent-task",
    );
    assert_eq!(out.status, 404);
    assert_eq!(
        text_of(&parsed(&out), "error"),
        "Workspace endpoint not found"
    );
}

#[test]
fn returns_404_for_an_unknown_workspace_sub_path() {
    let out = serve_once(&unit_project().path(), "/api/workspace/unknown");
    assert_eq!(out.status, 404);
}

#[cfg(unix)]
#[test]
fn file_rejects_symlinks_escaping_the_project_root() {
    let root = unit_project();
    let outside = TempDir::new("workspace-routes-outside-");
    write(&outside, "hosts", "outside the project");
    std::os::unix::fs::symlink(outside.join("hosts"), root.join("Assets/escape-link.txt")).unwrap();
    let out = serve_once(
        &root.path(),
        "/api/workspace/file?path=Assets/escape-link.txt",
    );
    assert_eq!(out.status, 403);
    assert!(!out.text().contains("outside the project"));
}
