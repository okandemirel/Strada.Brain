//! `vault/path-policy.ts`: what may be indexed, read and written.
//!
//! `canonicalVaultPath` is in `sb_security::vault::path_policy`.

mod policy;
mod redact;
mod safe_fs;

#[cfg(any(test, feature = "test-hooks"))]
pub use super::node::set_realpath_answer;
pub use policy::*;
pub use redact::redact_paths_in_message;
#[cfg(any(test, feature = "test-hooks"))]
pub use redact::set_redact_home;
pub use safe_fs::*;
