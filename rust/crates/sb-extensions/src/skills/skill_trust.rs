//! `skills/skill-trust.ts`: the approvals of workspace skills.
//!
//! A workspace skill's entry point is imported in-process with full privileges, so it is loaded
//! only when `<app home>/trusted-skills.db`, outside the project, holds a sha256 of the skill's
//! content as it is now for this (project, skill). Every regular file under the skill directory
//! is hashed (`.git/` excepted), symlinks are never followed and make a skill unapprovable, the
//! module graph must stay inside the directory, and a scan over its budget fails closed. The
//! same record approves `inject: always` of a body-only skill. Mutual exclusion is SQLite's
//! writer transaction; a `trusted-skills.json` of earlier versions is imported once.

pub use super::trust::approval::*;
pub use super::trust::identity::*;
pub use super::trust::policy::*;
pub use super::trust::scan::*;
pub use super::trust::store::*;
