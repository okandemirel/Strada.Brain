//! `mkdirSync(dir, { recursive: true })` through a link to itself.

use std::path::Path;

use sb_log::node_fs::{make_dirs, reason, symlink};

#[test]
fn a_link_to_itself_and_what_is_below_it_are_told_as_node_tells_them() {
    let dir = sb_replay::TempDir::new().unwrap();
    let link = dir.join("loop");
    symlink("loop", &link).unwrap();
    let said = |at: &str| reason(&make_dirs(Path::new(at)).unwrap_err());
    assert!(said(&link).starts_with("ELOOP:"), "{}", said(&link));
    let below = if cfg!(windows) { "ENOENT:" } else { "ELOOP:" };
    for path in [format!("{link}/c"), format!("{link}/c/d")] {
        assert!(said(&path).starts_with(below), "{}", said(&path));
    }
}
