//! `agents/tools/file-edit-contained.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_rt::{all, start};
use sb_tools::agents::tools::file_edit::{FileEditTool, set_before_edit};
use support::*;

#[cfg(unix)]
#[test]
fn does_not_write_through_a_symlink_swapped_in_after_validation() {
    let root = TempDir::new("file-edit-contained-");
    let outside = TempDir::new("file-edit-outside-");
    let target = outside.join(&["victim.txt"]);
    write(&target, "token = old\n");
    let in_project = root.join(&["notes.txt"]);
    write(&in_project, "token = old\n");
    let project = root.0.clone();
    let link_to = target.clone();
    sb_rt::run(async move {
        set_before_edit(Box::new(move || {
            std::fs::remove_file(&in_project).unwrap();
            std::os::unix::fs::symlink(&link_to, &in_project).unwrap();
        }));

        let result = call(
            &FileEditTool,
            &[
                ("path", text("notes.txt")),
                ("old_string", text("old")),
                ("new_string", text("new")),
            ],
            &context(&project),
        )
        .await;

        assert_eq!(result.is_error, Some(true));
        // The write refused it, not the check the swap came after.
        assert!(
            has(&result, "could not edit file") && has(&result, "ELOOP"),
            "{}",
            content(&result)
        );
    })
    .unwrap();
    assert_eq!(read(&target), "token = old\n");
}

#[test]
fn parallel_edits_of_one_file_all_land() {
    let root = TempDir::new("file-edit-contained-");
    let file = root.join(&["Player.cs"]);
    let names = ["alpha", "beta", "gamma", "delta", "epsilon"];
    write(&file, &names.map(|n| format!("// {n}\n")).concat());
    let project = root.0.clone();
    sb_rt::run(async move {
        let edits = names
            .map(|n| {
                let ctx = context(&project);
                start(async move {
                    let result = call(
                        &FileEditTool,
                        &[
                            ("path", text("Player.cs")),
                            ("old_string", text(&format!("// {n}"))),
                            ("new_string", text(&format!("// {}", n.to_uppercase()))),
                        ],
                        &ctx,
                    )
                    .await;
                    result.is_error
                })
            })
            .into_iter()
            .collect();
        let results = all(edits).await;
        assert!(results.iter().all(|is_error| *is_error != Some(true)));
    })
    .unwrap();
    assert_eq!(
        read(&file),
        names.map(|n| format!("// {}\n", n.to_uppercase())).concat()
    );
}
