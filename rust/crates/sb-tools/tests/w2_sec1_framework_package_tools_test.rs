//! `security/path-guard-framework-packages.test.ts`, "the file tools refuse to write a
//! framework package". The guard's own cases are in `sb-security`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_tools::agents::tools::file_edit::FileEditTool;
use sb_tools::agents::tools::file_manage::{FileDeleteTool, FileRenameTool};
use sb_tools::agents::tools::file_write::FileWriteTool;
use support::*;

const CORE_FILE: &str = "Packages/Submodules/Strada.Core/Runtime/Service.cs";
const SERVICE: &str = "namespace Fw { public class Service {} }\n";

/// Runs `body` with a project that holds a Strada package and the game's own folders.
fn in_project<F, Fut>(body: F)
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = ()> + 'static,
{
    let dir = TempDir::new("guard-framework-");
    write(&dir.join(&[CORE_FILE]), SERVICE);
    mkdir(&dir.join(&["Assets", "Scripts"]));
    write(
        &dir.join(&["Packages", "manifest.json"]),
        "{\"dependencies\":{}}\n",
    );
    sb_rt::run(body(dir.0.clone())).unwrap();
}

#[test]
fn file_write_refuses_a_framework_package() {
    in_project(|p| async move {
        let result = call(
            &FileWriteTool,
            &[
                (
                    "path",
                    text("Packages/Submodules/Strada.Core/docs/report.md"),
                ),
                ("content", text("# notes")),
            ],
            &context(&p),
        )
        .await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "framework package"), "{}", content(&result));
        assert!(!exists(&join(
            &p,
            &["Packages", "Submodules", "Strada.Core", "docs"]
        )));
    });
}

#[test]
fn file_edit_refuses_a_framework_package() {
    in_project(|p| async move {
        let result = call(
            &FileEditTool,
            &[
                ("path", text(CORE_FILE)),
                ("old_string", text("class Service")),
                ("new_string", text("class PatchedService")),
            ],
            &context(&p),
        )
        .await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "framework package"), "{}", content(&result));
        assert_eq!(read(&join(&p, &[CORE_FILE])), SERVICE);
    });
}

#[test]
fn file_delete_and_file_rename_refuse_from_or_into_a_framework_package() {
    in_project(|p| async move {
        let deleted = call(&FileDeleteTool, &[("path", text(CORE_FILE))], &context(&p)).await;
        assert_eq!(deleted.is_error, Some(true));
        assert!(exists(&join(&p, &[CORE_FILE])));

        write(&join(&p, &["Assets", "Scripts", "Mine.cs"]), "// mine\n");
        for (old, new) in [
            (
                "Assets/Scripts/Mine.cs",
                "Packages/Submodules/Strada.Core/Runtime/Mine.cs",
            ),
            (CORE_FILE, "Assets/Scripts/Service.cs"),
        ] {
            let renamed = call(
                &FileRenameTool,
                &[("old_path", text(old)), ("new_path", text(new))],
                &context(&p),
            )
            .await;
            assert_eq!(renamed.is_error, Some(true), "{old} -> {new}");
            assert!(exists(&join(&p, &[old])), "{old} was moved");
            assert!(!exists(&join(&p, &[new])), "{new} was made");
        }
    });
}

#[test]
fn file_write_still_writes_the_games_own_files() {
    in_project(|p| async move {
        let result = call(
            &FileWriteTool,
            &[
                ("path", text("Assets/Scripts/Player.cs")),
                ("content", text("// player")),
            ],
            &context(&p),
        )
        .await;
        assert_ne!(result.is_error, Some(true), "{}", content(&result));
        assert_eq!(
            read(&join(&p, &["Assets", "Scripts", "Player.cs"])),
            "// player"
        );
    });
}
