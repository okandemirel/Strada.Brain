//! The change gates of the repository as `cargo xtask` commands: the port of `scripts/ci/`, the
//! git hooks and the test batch runner. See RECORD-W11-GATE1.md.

pub mod audit_gate;
pub mod batch_policy;
pub mod dist_build;
pub mod fix_cargo;
pub mod fix_guarded;
pub mod gates;
pub mod hooks;
pub mod publish_lock;
pub mod ratchets;
pub mod rust_gates;
pub mod rust_reader;
pub mod shrinkwrap;
pub mod support;
pub mod test_batches;
pub mod test_integrity;
