//! `agents/tools/file-rename-ino-precision.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_tools::agents::tools::file_manage::FileRenameTool;
use sb_tools::agents::tools::set_file_id;
use support::*;

#[test]
fn does_not_take_a_different_existing_file_for_the_source() {
    let dir = TempDir::new("strada-rename-ino-");
    let (a, b) = (dir.join(&["a.txt"]), dir.join(&["b.txt"]));
    write(&a, "source");
    write(&b, "keep me");
    let project = dir.0.clone();
    sb_rt::run(async move {
        // Two ids that are one and the same number once rounded to a double.
        let (first, second) = (1_u64 << 53, (1_u64 << 53) + 1);
        assert_eq!(first as f64, second as f64);
        set_file_id(&a, (1, first));
        set_file_id(&b, (1, second));
        let result = call(
            &FileRenameTool,
            &[("old_path", text("a.txt")), ("new_path", text("b.txt"))],
            &context(&project),
        )
        .await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "already exists"));
    })
    .unwrap();
    assert_eq!(read(&dir.join(&["b.txt"])), "keep me");
}
