//! `tests/helpers/open-handles.ts`: how many descriptors this process holds on a file, seen
//! through `/proc/self/fd`. Where there is no `/proc` the count reads 0.

use std::path::Path;

use sb_js::path;

use super::local_fixtures::resolve;

const FD_DIR: &str = "/proc/self/fd";

/// The path a descriptor link would name for `file`, symlinked parents resolved.
fn canonical(file: &str) -> String {
    match sb_log::node_fs::canonicalize(path::dirname(file)) {
        Ok(parent) => path::join(&[&parent.to_string_lossy(), path::basename(file)]),
        Err(_) => resolve(&[file]),
    }
}

/// Whether descriptors can be counted here at all.
pub fn descriptors_observable() -> bool {
    Path::new(FD_DIR).exists()
}

pub fn open_descriptors_on(file: &str) -> usize {
    let Ok(descriptors) = std::fs::read_dir(FD_DIR) else {
        return 0;
    };
    let target = canonical(file);
    let deleted = format!("{target} (deleted)");
    descriptors
        .filter_map(Result::ok)
        // A link that is gone was closed while we looked.
        .filter_map(|entry| std::fs::read_link(entry.path()).ok())
        .filter(|link| {
            let link = link.to_string_lossy();
            link == target.as_str() || link == deleted.as_str()
        })
        .count()
}
