//! A copy of another user's file, as root: whose it is and its mode, against what the original's
//! `copyFileSync` made.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};

use sb_js::json::Value;
use sb_replay::{Outcome, TempDir, assert_replay, number, object};

#[test]
fn a_copy_keeps_the_sources_owner_group_and_mode() {
    let tmp = TempDir::new().unwrap();
    if fs::metadata(tmp.path()).unwrap().uid() != 0 {
        eprintln!("skipped: only root may give a file to another user");
        return;
    }
    let fixture = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-goals/W12-DATA1/copy-owner.json"
    ));
    assert_replay(fixture, |case| {
        let wanted = |key: &str| case.input.get(key).and_then(Value::as_number).unwrap() as u32;
        let (src, dest) = (tmp.join("src"), tmp.join("dest"));
        fs::write(&src, "text").unwrap();
        chown(&src, Some(wanted("uid")), Some(wanted("gid"))).unwrap();
        fs::set_permissions(&src, fs::Permissions::from_mode(wanted("mode"))).unwrap();
        sb_log::node_fs::copy_file(&src, &dest).unwrap();
        let made = fs::metadata(&dest).unwrap();
        Outcome::ok(object([
            ("uid", number(f64::from(made.uid()))),
            ("gid", number(f64::from(made.gid()))),
            ("mode", number(f64::from(made.mode() & 0o7777))),
        ]))
    });
}
