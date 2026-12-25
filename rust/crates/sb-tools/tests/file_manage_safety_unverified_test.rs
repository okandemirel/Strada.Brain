//! `agents/tools/file-manage-safety-unverified.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_tools::agents::tools::file_manage::{FileDeleteTool, set_safety_check_failure};
use support::*;

#[test]
fn refuses_the_delete_and_names_the_failed_check_instead_of_unlinking() {
    let dir = TempDir::new("file-manage-unverified-");
    write(&dir.join(&["Rock.mat"]), "%YAML 1.1\n");
    let project = dir.0.clone();
    sb_rt::run(async move {
        set_safety_check_failure(Some("simulated: reference scan crashed"));
        let result = call(
            &FileDeleteTool,
            &[("path", text("Rock.mat"))],
            &context(&project),
        )
        .await;
        set_safety_check_failure(None);

        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "safety check"));
        assert!(has(&result, "could not run"));
        assert!(has(&result, "simulated: reference scan crashed"));
        assert!(!has(&result, "Deleted"));
    })
    .unwrap();
    // The file must still exist.
    assert!(exists(&dir.join(&["Rock.mat"])));
}
