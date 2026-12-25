//! `system-owned-path.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::*;
use sb_workspace::agents::multi::system_owned_path::*;
use sb_workspace::agents::multi::workspace_lease_manager::*;

const CHECK: &str = "Assets/StradaAcceptance/M1/Acceptance_M1.cs";

fn project() -> TempDir {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    put(&root, CHECK, "// check\n");
    mkdir(&root, "Assets/Scripts");
    temp
}

/// A second name for `real`, removed with the folder that holds it.
fn linked(real: &str) -> (TempDir, String) {
    let holder = TempDir::new().unwrap();
    let at = holder.join("link");
    link(real, &at);
    (holder, at)
}

fn owned(path: &str, root: Option<&str>) -> bool {
    is_system_owned_check_path(path, root)
}

#[test]
fn names_the_folder_the_plan_reserves() {
    assert_eq!(ACCEPTANCE_DIR, "Assets/StradaAcceptance");
}

#[test]
fn a_relative_path_inside_the_folder_the_folder_and_its_meta_are_the_systems() {
    for path in [
        CHECK,
        "Assets/StradaAcceptance/M1/Acceptance_M1.cs.meta",
        "Assets/StradaAcceptance",
        "Assets/StradaAcceptance/",
        "Assets/StradaAcceptance.meta",
        "./Assets/StradaAcceptance/Strada.Acceptance.asmdef",
    ] {
        assert!(owned(path, None), "{path}");
    }
}

#[test]
fn however_the_separators_the_case_or_a_detour_spell_it() {
    for path in [
        "Assets\\StradaAcceptance\\M1\\Acceptance_M1.cs",
        "assets/stradaacceptance/M1/x.cs",
        "Assets/Scripts/../StradaAcceptance/M1/x.cs",
    ] {
        assert!(owned(path, None), "{path}");
    }
}

#[test]
fn anything_else_is_not() {
    for path in [
        "Assets/Scripts/Player.cs",
        "Assets/StradaAcceptanceExtra/x.cs",
        "Assets/Scripts/StradaAcceptance/x.cs",
        "Packages/StradaAcceptance/x.cs",
        "StradaAcceptance/x.cs",
        "../Assets/StradaAcceptance/x.cs",
        "Assets/StradaAcceptance/../Scripts/x.cs",
        "",
    ] {
        assert!(!owned(path, None), "{path}");
    }
}

#[test]
fn an_absolute_path_is_judged_against_the_root_by_both_its_names() {
    let temp = project();
    let real = temp.path();
    let (_holder, link) = linked(&real);
    assert!(owned(&format!("{real}/{CHECK}"), Some(&link)));
    assert!(owned(&format!("{link}/{CHECK}"), Some(&real)));
    assert!(owned(
        &format!("{link}/Assets/StradaAcceptance/M9/New.cs"),
        Some(&real)
    ));
    assert!(owned(CHECK, Some(&link)));
    assert!(!owned(
        &format!("{link}/Assets/Scripts/Player.cs"),
        Some(&real)
    ));
    assert!(!owned(
        &format!("{real}/Assets/Scripts/Player.cs"),
        Some(&link)
    ));
}

#[test]
fn var_and_private_var_are_one_directory() {
    let temp = project();
    let real = temp.path();
    // The name the system gives its temporary folder, which on macOS is a link.
    let lexical = std::env::temp_dir()
        .join(std::path::Path::new(&real).file_name().unwrap())
        .to_string_lossy()
        .into_owned();
    if cfg!(target_os = "macos") {
        assert_ne!(real, lexical);
    }
    assert!(owned(&format!("{real}/{CHECK}"), Some(&lexical)));
    assert!(owned(&format!("{lexical}/{CHECK}"), Some(&real)));
    assert!(!owned(
        &format!("{real}/Assets/Scripts/x.cs"),
        Some(&lexical)
    ));
}

#[test]
fn a_link_inside_the_project_that_leads_into_the_folder_is_the_folder() {
    let temp = project();
    let root = temp.path();
    link(
        &format!("{root}/Assets/StradaAcceptance"),
        &format!("{root}/Assets/Scripts/Shortcut"),
    );
    let path = "Assets/Scripts/Shortcut/M1/Acceptance_M1.cs";
    assert!(owned(path, Some(&root)));
    assert!(!owned(path, None));
}

#[test]
fn without_a_root_an_absolute_path_is_judged_by_the_folder_it_runs_through() {
    assert!(owned("/proj/Assets/StradaAcceptance/M1/x.cs", None));
    assert!(owned("/proj/Assets/StradaAcceptance.meta", None));
    assert!(!owned("/proj/Assets/Scripts/x.cs", None));
    assert!(!owned("/proj/Assets/StradaAcceptanceExtra/x.cs", None));
}

#[test]
fn a_root_never_makes_an_absolute_path_less_protected() {
    let (root_dir, lease_dir) = (project(), project());
    let (root, lease) = (root_dir.path(), lease_dir.path());
    let check = format!("{lease}/{CHECK}");
    let root_name = Some(root.as_str());
    assert!(owned(&check, root_name));
    assert!(owned(
        &std::fs::canonicalize(&check).unwrap().to_string_lossy(),
        root_name
    ));
    assert!(owned(
        &format!("{lease}/ASSETS/stradaacceptance/M1/New.cs"),
        root_name
    ));
    assert!(owned(
        &format!("{lease}/Assets/StradaAcceptance.meta"),
        root_name
    ));
    link(
        &format!("{lease}/Assets/StradaAcceptance"),
        &format!("{lease}/Assets/Scripts/Shortcut"),
    );
    assert!(owned(
        &format!("{lease}/Assets/Scripts/Shortcut/M1/Acceptance_M1.cs"),
        root_name
    ));
    assert!(!owned(
        &format!("{lease}/Assets/Scripts/Player.cs"),
        root_name
    ));
    assert!(!owned(
        &format!("{lease}/Assets/StradaAcceptanceExtra/x.cs"),
        root_name
    ));
}

/// A history in which only campaign commits touched the file.
fn campaign_only() -> WorkspaceCommandRunner {
    Rc::new(|_| {
        Box::pin(async {
            Ok(WorkspaceCommandResult {
                stdout: "campaign: acceptance checks for M1 (system-owned)\n".to_owned(),
                stderr: String::new(),
                exit_code: 0,
                timed_out: false,
                duration_ms: 1.0,
            })
        })
    })
}

async fn reason(root: &str, rel: &str) -> Option<String> {
    system_owned_deletion_reason(campaign_only(), root.to_owned(), rel.to_owned())
        .await
        .unwrap()
}

#[test]
fn declines_a_check_and_its_meta_where_the_history_rule_applies_a_leftover() {
    let temp = project();
    let root = temp.path();
    run(async move {
        let leftover = reason(&root, "Assets/Scripts/Leftover.cs").await;
        assert!(leftover.unwrap().contains("system's own"));
        for rel in [
            CHECK,
            "Assets/StradaAcceptance/M1/Acceptance_M1.cs.meta",
            "Assets/StradaAcceptance.meta",
            "assets/stradaacceptance/M1/Acceptance_M1.cs",
            "Assets/StradaAcceptance/InitTestScene4abd18f9.unity",
        ] {
            assert_eq!(reason(&root, rel).await, None, "{rel}");
        }
    });
}

#[test]
fn declines_a_check_reached_through_a_symlinked_root_or_a_link() {
    let temp = project();
    let real = temp.path();
    let (holder, at) = linked(&real);
    link(
        &format!("{real}/Assets/StradaAcceptance"),
        &format!("{real}/Assets/Scripts/Shortcut"),
    );
    run(async move {
        assert_eq!(reason(&at, CHECK).await, None);
        let shortcut = "Assets/Scripts/Shortcut/M1/Acceptance_M1.cs";
        assert_eq!(reason(&at, shortcut).await, None);
        let leftover = reason(&at, "Assets/Scripts/Leftover.cs").await;
        assert!(leftover.unwrap().contains("system's own"));
    });
    drop(holder);
}

#[test]
fn declines_a_deletion_inside_a_strada_framework_package() {
    let temp = project();
    let root = temp.path();
    run(async move {
        for rel in [
            "Packages/Submodules/Strada.Core/docs/sprint-report.md",
            "Packages/Submodules/Strada.MCP/notes/run.md",
        ] {
            assert_eq!(reason(&root, rel).await, None, "{rel}");
        }
    });
}
