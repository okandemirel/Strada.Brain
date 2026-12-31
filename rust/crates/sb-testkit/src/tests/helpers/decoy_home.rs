//! `tests/helpers/decoy-home.ts`: the empty directory a test is given as its home.

use std::io;
use std::path::Path;

use crate::test_helpers::make_temp_dir;

/// Makes `<root>/user-home/file-XXXXXX` and gives its canonical path.
pub fn new_decoy_home(root: &str) -> io::Result<String> {
    let parent = sb_js::path::join(&[root, "user-home"]);
    std::fs::create_dir_all(&parent)?;
    let made = make_temp_dir(&sb_js::path::join(&[&parent, "file-"]))?;
    Ok(sb_log::node_fs::canonicalize(Path::new(&made))?
        .to_string_lossy()
        .into_owned())
}
