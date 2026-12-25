//! `canonicalVaultPath` of `src/vault/path-policy.ts`.

use sb_js::path;

use crate::security::path_guard::real_path_of;
use crate::security::user_authorized_paths::current_dir;

/// A path as the filesystem spells it, or the resolved input when it does not exist.
pub fn canonical_vault_path(of: &str) -> String {
    real_path_of(of).unwrap_or_else(|| path::resolve(&[of], current_dir))
}
