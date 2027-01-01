//! `security/framework-manifest-lines.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::Value;
use sb_tools::agents::tools::file_edit::FileEditTool;
use sb_tools::agents::tools::file_manage::{FileDeleteTool, FileRenameTool};
use sb_tools::agents::tools::file_write::FileWriteTool;
use sb_workspace::agents::multi::system_owned_path::{
    LEASE_WRITTEN_LEDGER, system_owned_deletion_reason,
};
use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceCommandResult, WorkspaceCommandRunner, WorkspaceLeaseManager,
    WorkspaceLeaseManagerOptions, WorkspaceLeaseRequest,
};
use support::*;

const MANIFEST: &str = "Packages/manifest.json";
const ORIGINAL: &str = r#"{
  "dependencies": {
    "com.strada.core": "file:Submodules/Strada.Core",
    "com.unity.ugui": "2.0.0"
  }
}
"#;

fn with_modules() -> String {
    ORIGINAL.replace(
        r#""com.unity.ugui": "2.0.0""#,
        "\"com.unity.ugui\": \"2.0.0\",\n    \"com.strada.modules\": \"file:Submodules/Strada.Modules\"",
    )
}

fn setup() -> TempDir {
    let log = std::env::temp_dir().join("strada-manifest-lines-test.log");
    let _ = sb_log::create_logger("error", log.to_str().unwrap());
    let project = TempDir::new("manifest-lines-");
    mkdir(&project.join(&["Assets", "Scripts"]));
    write(
        &project.join(&["Packages", "Submodules", "Strada.Core", "package.json"]),
        "{\"name\":\"com.strada.core\"}\n",
    );
    write(&project.join(&[MANIFEST]), ORIGINAL);
    project
}

async fn edit(project: &str, old: &str, new: &str) -> ToolExecutionResult {
    call(
        &FileEditTool,
        &[
            ("path", text(MANIFEST)),
            ("old_string", text(old)),
            ("new_string", text(new)),
        ],
        &context(project),
    )
    .await
}

/// A project-relative path as `path.relative` answers it.
fn native(rel: &str) -> String {
    sb_js::path::join(&[rel])
}

#[test]
fn file_write_that_adds_a_strada_package_line_is_refused_naming_the_installer() {
    let project = setup();
    let root = project.0.clone();
    sb_rt::run(async move {
        let result = call(
            &FileWriteTool,
            &[("path", text(MANIFEST)), ("content", text(&with_modules()))],
            &context(&root),
        )
        .await;

        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "adds \"com.strada.modules\""));
        assert!(has(&result, "dependency installer"));
    })
    .unwrap();
    assert_eq!(read(&project.join(&[MANIFEST])), ORIGINAL);
}

#[test]
fn file_edit_that_adds_repoints_or_removes_one_is_refused() {
    let project = setup();
    let root = project.0.clone();
    sb_rt::run(async move {
        let add = edit(
            &root,
            r#""com.unity.ugui": "2.0.0""#,
            "\"com.unity.ugui\": \"2.0.0\",\n    \"com.strada.modules\": \"file:Submodules/Strada.Modules\"",
        )
        .await;
        let repoint = edit(
            &root,
            "file:Submodules/Strada.Core",
            "file:../../Strada.Core",
        )
        .await;
        let remove = edit(
            &root,
            "    \"com.strada.core\": \"file:Submodules/Strada.Core\",\n",
            "",
        )
        .await;

        assert_eq!(add.is_error, Some(true));
        assert_eq!(repoint.is_error, Some(true));
        assert!(has(&repoint, "repoints \"com.strada.core\""));
        assert_eq!(remove.is_error, Some(true));
        assert!(has(&remove, "removes \"com.strada.core\""));
    })
    .unwrap();
    assert_eq!(read(&project.join(&[MANIFEST])), ORIGINAL);
}

#[test]
fn file_delete_of_the_manifest_and_a_rename_onto_it_are_refused() {
    let project = setup();
    let root = project.0.clone();
    let source = project.join(&["Assets", "Scripts", "manifest.json"]);
    sb_rt::run(async move {
        let delete = call(
            &FileDeleteTool,
            &[("path", text(MANIFEST)), ("force", Value::Bool(true))],
            &context(&root),
        )
        .await;
        assert_eq!(delete.is_error, Some(true));
        write(&source, &with_modules());
        let rename = call(
            &FileRenameTool,
            &[
                ("old_path", text("Assets/Scripts/manifest.json")),
                ("new_path", text(MANIFEST)),
                ("overwrite", Value::Bool(true)),
            ],
            &context(&root),
        )
        .await;
        assert_eq!(rename.is_error, Some(true));
    })
    .unwrap();
    assert_eq!(read(&project.join(&[MANIFEST])), ORIGINAL);
}

#[test]
fn an_edit_that_leaves_the_strada_lines_alone_still_lands_guard() {
    let project = setup();
    let root = project.0.clone();
    sb_rt::run(async move {
        let result = edit(
            &root,
            r#""com.unity.ugui": "2.0.0""#,
            r#""com.unity.ugui": "2.1.0""#,
        )
        .await;
        assert_ne!(result.is_error, Some(true));
    })
    .unwrap();
    let now = read(&project.join(&[MANIFEST]));
    assert!(now.contains(r#""com.unity.ugui": "2.1.0""#));
    assert!(now.contains(r#""com.strada.core": "file:Submodules/Strada.Core""#));
}

#[test]
fn a_lease_never_deletes_a_manifest_that_carries_strada_lines_even_one_a_lease_wrote() {
    let project = setup();
    // Every commit that touched it was a campaign's, and the ledger agrees.
    let campaign_only: WorkspaceCommandRunner = Rc::new(|_| {
        Box::pin(async {
            Ok(WorkspaceCommandResult {
                stdout: "campaign: add the input package\n".to_owned(),
                stderr: String::new(),
                exit_code: 0,
                timed_out: false,
                duration_ms: 0.0,
            })
        })
    });
    write(
        &project.join(&[LEASE_WRITTEN_LEDGER]),
        "Packages/manifest.json\n",
    );
    let root = project.0.clone();
    let manifest = project.join(&[MANIFEST]);
    sb_rt::run(async move {
        let reason = system_owned_deletion_reason(
            Rc::clone(&campaign_only),
            root.clone(),
            MANIFEST.to_owned(),
        )
        .await
        .unwrap();
        assert_eq!(reason, None);
        // A manifest with no Strada line is judged as before (guard).
        write(
            &manifest,
            "{ \"dependencies\": { \"com.unity.ugui\": \"2.0.0\" } }\n",
        );
        let reason = system_owned_deletion_reason(campaign_only, root, MANIFEST.to_owned())
            .await
            .unwrap();
        assert!(reason.unwrap().contains("system's own"));
    })
    .unwrap();
}

// ─── "a lease never publishes a manifest whose Strada lines changed" ──────────

const MODULES_FILE: &str = "Packages/Submodules/Strada.Modules/package.json";

/// A temp-copy lease manager over the project.
fn lease_manager(project: &TempDir, lease_root: &TempDir) -> WorkspaceLeaseManager {
    WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        project_root: project.0.clone(),
        lease_root: Some(lease_root.0.clone()),
        prefer_git_worktree: Some(false),
        ..Default::default()
    })
    .unwrap()
}

fn forced() -> WorkspaceLeaseRequest {
    WorkspaceLeaseRequest {
        label: Some("t".to_owned()),
        force_temp_copy: true,
        ..Default::default()
    }
}

#[test]
fn the_package_is_quarantined_and_so_is_the_manifest_line_that_would_point_at_it() {
    let project = setup();
    let lease_root = TempDir::new("manifest-lines-lease-");
    let manager = lease_manager(&project, &lease_root);
    let source = project.0.clone();
    sb_rt::run(async move {
        let lease = manager.acquire_lease(forced()).await.unwrap();
        // What a worker following a hand-install recipe does through the shell.
        let at = lease.path();
        mkdir(&join(&at, &["Packages", "Submodules", "Strada.Modules"]));
        write(
            &join(&at, &[MODULES_FILE]),
            "{\"name\":\"com.strada.modules\"}\n",
        );
        write(&join(&at, &[MANIFEST]), &with_modules());
        mkdir(&join(&at, &["Assets", "Scripts"]));
        write(
            &join(&at, &["Assets", "Scripts", "Weathervane.cs"]),
            "// weathervane\n",
        );

        let result = lease.commit().await.unwrap();
        lease.release().await.unwrap();

        assert_eq!(read(&join(&source, &[MANIFEST])), ORIGINAL);
        assert!(!exists(&join(&source, &[MODULES_FILE])));
        assert_eq!(result.written, [native("Assets/Scripts/Weathervane.cs")]);
        let mut refused = result.refused_framework_package.unwrap_or_default();
        refused.sort();
        assert_eq!(refused, [native(MODULES_FILE), native(MANIFEST)]);
        let kept = result.conflicts_quarantined_under.unwrap();
        assert_eq!(read(&join(&kept, &[MANIFEST])), with_modules());
    })
    .unwrap();
}

#[test]
fn a_manifest_change_that_leaves_the_strada_lines_alone_is_published_guard() {
    let project = setup();
    let lease_root = TempDir::new("manifest-lines-lease-");
    let manager = lease_manager(&project, &lease_root);
    let source = project.0.clone();
    sb_rt::run(async move {
        let lease = manager.acquire_lease(forced()).await.unwrap();
        let bumped = ORIGINAL.replace(
            r#""com.unity.ugui": "2.0.0""#,
            r#""com.unity.ugui": "2.1.0""#,
        );
        write(&join(&lease.path(), &[MANIFEST]), &bumped);

        let result = lease.commit().await.unwrap();
        lease.release().await.unwrap();

        assert_eq!(result.written, [native(MANIFEST)]);
        assert_eq!(read(&join(&source, &[MANIFEST])), bumped);
    })
    .unwrap();
}
