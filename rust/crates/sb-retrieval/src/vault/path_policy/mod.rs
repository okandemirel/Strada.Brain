//! `vault/path-policy.ts`: what may be indexed, read and written.
//!
//! `canonicalVaultPath` is in `sb_security::vault::path_policy`.

mod policy;
mod redact;
mod safe_fs;

pub use policy::*;
pub use redact::redact_paths_in_message;
pub use safe_fs::*;
