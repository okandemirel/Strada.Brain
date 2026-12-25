//! `config/package-checkout.ts`: when a Strada package directory is a package, and when it is
//! only a path.

use sb_js::path;

/// What finishes a checkout that was cloned without its submodules.
pub const SUBMODULE_INIT_COMMAND: &str = "git submodule update --init --recursive";

/// `existsSync`.
pub fn exists_sync(path: &str) -> bool {
    std::fs::metadata(path).is_ok()
}

/// A package directory without the `package.json` Unity loads it by. `exists` is
/// [`exists_sync`] where the original passes none.
pub fn is_incomplete_checkout(dir: &str, exists: impl Fn(&str) -> bool) -> bool {
    !exists(&path::join(&[dir, "package.json"]))
}
