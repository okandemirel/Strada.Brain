//! Whether a path resolves inside the project on disk: the lexical check cannot see a symlinked
//! directory planted in the tree.

use sb_js::path;
use sb_rt::common::path_containment::{NATIVE, is_strictly_inside};

use crate::fsx;

/// Resolve the nearest existing ancestor of `target` and require it to be inside the project's
/// real root.
pub(super) async fn resolves_inside_on_disk(root: String, target: String) -> bool {
    let Some(real_root) = fsx::io(fsx::real_path(&root)).await else {
        return false;
    };
    let mut probe = target;
    loop {
        if let Some(real) = fsx::io(fsx::real_path(&probe)).await {
            return real == real_root || is_strictly_inside(&real_root, &real, &NATIVE);
        }
        let up = path::dirname(&probe);
        if up == probe {
            return false;
        }
        probe = up;
    }
}
