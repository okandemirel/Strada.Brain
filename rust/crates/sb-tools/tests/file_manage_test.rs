//! `agents/tools/file-manage.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use std::fs;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::Value;
use sb_tools::agents::tools::file_manage::{
    FileDeleteDirectoryTool, FileDeleteTool, FileRenameTool,
};
use support::*;

/// Runs `body` with a new project.
fn in_project<F, Fut>(body: F)
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = ()> + 'static,
{
    let dir = TempDir::new("file-manage-test-");
    sb_rt::run(body(dir.0.clone())).unwrap();
}

async fn delete(project: &str, path: &str) -> ToolExecutionResult {
    call(&FileDeleteTool, &[("path", text(path))], &context(project)).await
}

async fn rename(project: &str, old: &str, new: &str) -> ToolExecutionResult {
    call(
        &FileRenameTool,
        &[("old_path", text(old)), ("new_path", text(new))],
        &context(project),
    )
    .await
}

async fn delete_dir(project: &str, path: &str) -> ToolExecutionResult {
    call(
        &FileDeleteDirectoryTool,
        &[("path", text(path))],
        &context(project),
    )
    .await
}

// ── FileDeleteTool ─────────────────────────────────────────────────────────────

#[test]
fn file_delete_tool_deletes_a_file() {
    in_project(|p| async move {
        write(&join(&p, &["test.txt"]), "content");
        let result = delete(&p, "test.txt").await;
        assert!(has(&result, "Deleted"));
        // Verify file is gone
        assert!(!exists(&join(&p, &["test.txt"])));
    });
}

#[test]
fn file_delete_tool_blocks_in_read_only_mode() {
    in_project(|p| async move {
        let result = call(
            &FileDeleteTool,
            &[("path", text("test.txt"))],
            &read_only(&p),
        )
        .await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "read-only"));
    });
}

#[test]
fn file_delete_tool_errors_on_missing_file() {
    in_project(|p| async move {
        let result = delete(&p, "nonexistent.txt").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "not found"));
    });
}

#[test]
fn file_delete_tool_errors_on_directory() {
    in_project(|p| async move {
        mkdir(&join(&p, &["subdir"]));
        let result = delete(&p, "subdir").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "not a file"), "{}", content(&result));
    });
}

#[test]
fn file_delete_tool_requires_path() {
    in_project(|p| async move {
        let result = delete(&p, "").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "required"));
    });
}

#[test]
fn file_delete_tool_blocks_path_traversal() {
    in_project(|p| async move {
        let result = delete(&p, "../../etc/passwd").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "outside"));
    });
}

// ── GUID reference check ───────────────────────────────────────────────────────

/// `checkSafeToDelete` logs: initialize once.
fn logger() {
    let file = std::env::temp_dir().join("strada-file-manage-test.log");
    let _ = sb_log::create_logger("error", file.to_str().unwrap());
}

const GUID: &str = "0123456789abcdef0123456789abcdef";

fn referenced_prefab(p: &str) -> String {
    let prefab = join(p, &["Assets", "Prefabs", "Trellis.prefab"]);
    write(
        &prefab,
        "%YAML 1.1\n--- !u!1 &1\nGameObject:\n  m_Name: Trellis\n",
    );
    write(
        &format!("{prefab}.meta"),
        &format!("fileFormatVersion: 2\nguid: {GUID}\n"),
    );
    write(
        &join(p, &["Assets", "Scenes", "Overworld.unity"]),
        &format!(
            "%YAML 1.1\nPrefabInstance:\n  m_SourcePrefab: {{fileID: 100100000, guid: {GUID}, type: 3}}\n"
        ),
    );
    prefab
}

/// The delete of the referenced prefab, named by `spelling(prefab)`, is refused.
fn blocks_referenced_prefab(spelling: fn(&str) -> String) {
    logger();
    in_project(|p| async move {
        let prefab = referenced_prefab(&p);
        let result = delete(&p, &spelling(&prefab)).await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "referenced by 1 file(s)"));
        assert!(exists(&prefab));
    });
}

#[test]
fn blocks_a_referenced_prefab_named_by_relative_path_control() {
    blocks_referenced_prefab(|_| "Assets/Prefabs/Trellis.prefab".to_owned());
}

#[test]
fn blocks_the_same_referenced_prefab_named_by_absolute_path() {
    blocks_referenced_prefab(str::to_owned);
}

#[test]
fn blocks_the_same_referenced_prefab_named_with_a_dot_slash_prefix() {
    blocks_referenced_prefab(|_| "./Assets/Prefabs/Trellis.prefab".to_owned());
}

// ── FileRenameTool ─────────────────────────────────────────────────────────────

#[test]
fn file_rename_tool_renames_a_file() {
    in_project(|p| async move {
        write(&join(&p, &["old.txt"]), "content");
        let result = rename(&p, "old.txt", "new.txt").await;
        assert!(has(&result, "Renamed"));
        // Verify rename happened
        assert_eq!(read(&join(&p, &["new.txt"])), "content");
        assert!(!exists(&join(&p, &["old.txt"])));
    });
}

#[test]
fn file_rename_tool_blocks_in_read_only_mode() {
    in_project(|p| async move {
        let result = call(
            &FileRenameTool,
            &[("old_path", text("a.txt")), ("new_path", text("b.txt"))],
            &read_only(&p),
        )
        .await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "read-only"));
    });
}

#[test]
fn file_rename_tool_errors_when_source_doesn_t_exist() {
    in_project(|p| async move {
        let result = rename(&p, "missing.txt", "new.txt").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "not found"));
    });
}

#[test]
fn replaces_an_existing_destination_only_with_overwrite_true_tls_16() {
    in_project(|p| async move {
        write(&join(&p, &["a.txt"]), "a");
        write(&join(&p, &["b.txt"]), "b");
        let refused = rename(&p, "a.txt", "b.txt").await;
        assert_eq!(refused.is_error, Some(true));
        assert!(has(&refused, "already exists"));
        assert_eq!(read(&join(&p, &["b.txt"])), "b");

        let replaced = call(
            &FileRenameTool,
            &[
                ("old_path", text("a.txt")),
                ("new_path", text("b.txt")),
                ("overwrite", Value::Bool(true)),
            ],
            &context(&p),
        )
        .await;
        assert!(has(&replaced, "Renamed"));
        assert_eq!(read(&join(&p, &["b.txt"])), "a");
    });
}

#[test]
fn creates_a_missing_destination_directory_instead_of_blaming_the_source_tls_16() {
    in_project(|p| async move {
        write(&join(&p, &["a.txt"]), "a");
        let result = rename(&p, "a.txt", "Docs/Notes/a.txt").await;
        assert_ne!(result.is_error, Some(true));
        assert_eq!(read(&join(&p, &["Docs", "Notes", "a.txt"])), "a");
    });
}

#[test]
fn refuses_to_move_a_directory_and_a_destination_that_is_a_directory_tls_16() {
    in_project(|p| async move {
        mkdir(&join(&p, &["Assets", "Scripts"]));
        write(&join(&p, &["a.txt"]), "a");
        let dir = rename(&p, "Assets", "Moved").await;
        assert_eq!(dir.is_error, Some(true));
        assert!(has(&dir, "is a directory"));
        assert!(exists(&join(&p, &["Assets", "Scripts"])));

        let into = rename(&p, "a.txt", "Assets").await;
        assert_eq!(into.is_error, Some(true));
        assert!(has(&into, "existing directory"));
    });
}

#[test]
fn moves_the_meta_only_while_the_file_stays_under_assets_tls_16() {
    in_project(|p| async move {
        write(&join(&p, &["Assets", "Scripts", "A.cs"]), "class A {}");
        write(&join(&p, &["Assets", "Scripts", "A.cs.meta"]), "guid: 1");
        rename(&p, "Assets/Scripts/A.cs", "Assets/Game/A.cs").await;
        assert!(exists(&join(&p, &["Assets", "Game", "A.cs.meta"])));

        let out = rename(&p, "Assets/Game/A.cs", "Docs/A.cs").await;
        assert!(has(&out, ".meta was left in place"));
        assert!(!exists(&join(&p, &["Docs", "A.cs.meta"])));
    });
}

#[test]
fn file_rename_tool_requires_both_paths() {
    in_project(|p| async move {
        let r1 = call(
            &FileRenameTool,
            &[("old_path", text("a.txt"))],
            &context(&p),
        )
        .await;
        assert_eq!(r1.is_error, Some(true));
        let r2 = call(
            &FileRenameTool,
            &[("new_path", text("b.txt"))],
            &context(&p),
        )
        .await;
        assert_eq!(r2.is_error, Some(true));
    });
}

// ── FileDeleteDirectoryTool ────────────────────────────────────────────────────

#[test]
fn deletes_a_directory_with_files() {
    in_project(|p| async move {
        write(&join(&p, &["subdir/a.txt"]), "a");
        write(&join(&p, &["subdir/b.txt"]), "b");

        let result = delete_dir(&p, "subdir").await;
        assert!(has(&result, "Deleted directory"));
        assert!(has(&result, "2 files"));
        assert!(!exists(&join(&p, &["subdir"])));
    });
}

#[test]
fn blocks_deleting_project_root() {
    in_project(|p| async move {
        let r1 = delete_dir(&p, ".").await;
        assert_eq!(r1.is_error, Some(true));
        assert!(has(&r1, "project root"));
    });
}

#[test]
fn file_delete_directory_tool_blocks_in_read_only_mode() {
    in_project(|p| async move {
        let result = call(
            &FileDeleteDirectoryTool,
            &[("path", text("subdir"))],
            &read_only(&p),
        )
        .await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "read-only"));
    });
}

#[test]
fn errors_on_files_not_directories() {
    in_project(|p| async move {
        write(&join(&p, &["file.txt"]), "content");
        let result = delete_dir(&p, "file.txt").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "not a directory"));
    });
}

#[test]
fn blocks_directories_with_too_many_files() {
    in_project(|p| async move {
        for i in 0..55 {
            write(&join(&p, &["big", &format!("file{i}.txt")]), &i.to_string());
        }
        let result = delete_dir(&p, "big").await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "limit: 50"));
    });
}

/// Not in the original: a name is read as U+FFFD for each bad byte, and the folder of that name
/// is then not there. The answer is Node's.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_whose_name_is_not_utf_8_is_a_directory_not_found() {
    use std::os::unix::ffi::OsStrExt;
    in_project(|p| async move {
        let name = std::ffi::OsStr::from_bytes(b"\xff.d");
        let odd = std::path::Path::new(&p).join("d").join(name);
        fs::create_dir_all(&odd).unwrap();

        let result = delete_dir(&p, "d").await;
        assert_eq!(content(&result), "Error: directory not found");
        assert!(odd.exists());
    });
}

// ── force skips the GUID check only on request ─────────────────────────────────

const LOCKED_GUID: &str = "89abcdef89abcdef89abcdef89abcdef";

/// `Assets/Locked`, readable again when this is dropped.
#[cfg(unix)]
struct Locked(String);

#[cfg(unix)]
impl Drop for Locked {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

/// A tracked asset whose reference scan cannot finish: `Assets/Locked` is chmod 000. `None`
/// where the mode does not stop this process (root).
#[cfg(unix)]
fn tracked_asset_with_unreadable_dir(p: &str) -> Option<(String, Locked)> {
    use std::os::unix::fs::PermissionsExt;
    let mat = join(p, &["Assets", "Rock.mat"]);
    write(&mat, "%YAML 1.1\n");
    write(
        &format!("{mat}.meta"),
        &format!("fileFormatVersion: 2\nguid: {LOCKED_GUID}\n"),
    );
    write(
        &join(p, &["Assets", "Locked", "Hidden.prefab"]),
        &format!("m_Materials:\n  - {{guid: {LOCKED_GUID}}}\n"),
    );
    let locked = Locked(join(p, &["Assets", "Locked"]));
    fs::set_permissions(&locked.0, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&locked.0).is_ok() {
        return None;
    }
    Some((mat, locked))
}

#[cfg(unix)]
async fn delete_forced(project: &str, force: Value) -> ToolExecutionResult {
    call(
        &FileDeleteTool,
        &[("path", text("Assets/Rock.mat")), ("force", force)],
        &context(project),
    )
    .await
}

#[cfg(unix)]
#[test]
fn without_force_an_unverified_verdict_still_refuses_the_delete() {
    logger();
    in_project(|p| async move {
        let Some((mat, _locked)) = tracked_asset_with_unreadable_dir(&p) else {
            return;
        };
        let result = delete(&p, "Assets/Rock.mat").await;

        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "did not finish"));
        assert!(has(&result, "Assets/Locked"));
        // ...and it says how a caller who accepts the risk can proceed.
        assert!(has(&result, "force: true"));
        assert!(exists(&mat));
    });
}

#[cfg(unix)]
#[test]
fn with_force_the_delete_proceeds_and_the_result_says_the_check_was_skipped_on_request() {
    logger();
    in_project(|p| async move {
        let Some((mat, _locked)) = tracked_asset_with_unreadable_dir(&p) else {
            return;
        };
        let result = delete_forced(&p, Value::Bool(true)).await;

        assert_eq!(result.is_error, None);
        assert!(has(&result, "Deleted: Assets/Rock.mat"));
        // A skipped check must never read like a passed one.
        assert!(matches(&content(&result), "SKIPPED on request", ""));
        assert!(has(&result, "force: true"));
        assert!(matches(
            &content(&result),
            "never scanned|not .*(verified|safe)",
            "i"
        ));
        assert_eq!(
            metadata(&result, "guidCheckSkipped"),
            Some(&Value::Bool(true))
        );
        assert!(!exists(&mat));
    });
}

#[cfg(unix)]
#[test]
fn force_is_off_unless_the_caller_passes_exactly_true() {
    logger();
    in_project(|p| async move {
        let Some((mat, _locked)) = tracked_asset_with_unreadable_dir(&p) else {
            return;
        };
        // A truthy-but-not-true value must not open the gate.
        let result = delete_forced(&p, text("yes")).await;

        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "did not finish"));
        assert!(exists(&mat));
    });
}

#[test]
fn a_delete_with_no_force_still_reports_the_check_it_actually_ran() {
    logger();
    in_project(|p| async move {
        let mat = join(&p, &["Assets", "Unused.mat"]);
        write(&mat, "%YAML 1.1\n");
        write(
            &format!("{mat}.meta"),
            &format!("fileFormatVersion: 2\nguid: {}\n", "7".repeat(32)),
        );

        let result = delete(&p, "Assets/Unused.mat").await;

        assert_eq!(result.is_error, None);
        assert!(has(&result, "Deleted: Assets/Unused.mat"));
        assert!(!matches(&content(&result), "SKIPPED", ""));
        assert_eq!(
            metadata(&result, "guidCheckSkipped"),
            Some(&Value::Bool(false))
        );
        assert!(!exists(&mat));
        // A passed check names what it read, so an all-clear is not taken to cover scripts or
        // binary assets.
        assert!(matches(
            &content(&result),
            r"no reference found in \d+ Unity text asset types under Assets\/",
            ""
        ));
        assert!(matches(
            &content(&result),
            "scripts and binary files were not searched",
            ""
        ));
    });
}
