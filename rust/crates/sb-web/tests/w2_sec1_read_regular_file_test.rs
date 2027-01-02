//! `security/open-no-follow.test.ts`, the `readRegularFile` case. The reader is the
//! extensions crate's; the seams it needs are the security crate's `test-hooks`, which this
//! crate already enables. As there, the opens leave `O_NOFOLLOW` out.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::fs;

use sb_extensions::skills::project_files::{RegularFileRead, read_regular_file};
use sb_replay::TempDir;
use sb_security::security::open_no_follow::observers::{before_next_open, set_without_nofollow};

#[test]
fn read_regular_file_does_not_read_through_a_link_there_before_or_swapped_in() {
    set_without_nofollow(true);
    let root = TempDir::new().unwrap();
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let victim = root.join("victim.txt");
    fs::write(&victim, "original").unwrap();

    let linked = format!("{project}/link.txt");
    std::os::unix::fs::symlink(&victim, &linked).unwrap();
    let file = format!("{project}/plain.txt");
    fs::write(&file, "plain").unwrap();
    let ok = format!("{project}/ok.txt");
    fs::write(&ok, "fine").unwrap();

    sb_rt::run(async move {
        assert!(matches!(
            read_regular_file(linked, 100.0).await,
            RegularFileRead::Error { .. }
        ));

        let (swapped, target) = (file.clone(), victim.clone());
        before_next_open(move || {
            fs::remove_file(&swapped).unwrap();
            std::os::unix::fs::symlink(&target, &swapped).unwrap();
        });
        let read = read_regular_file(file.clone(), 100.0).await;
        assert!(
            matches!(read, RegularFileRead::Error { .. }),
            "read through the swapped-in link: {read:?}"
        );
        // The swap did happen, between the check and the open.
        assert!(fs::symlink_metadata(&file).unwrap().is_symlink());

        assert_eq!(
            read_regular_file(ok, 100.0).await,
            RegularFileRead::Text {
                text: "fine".to_owned(),
                size: 4
            }
        );
    })
    .unwrap();
}
