//! `src/plugins/`: the capability and lifecycle registry for first-class internal plugins.
//! Plugins run in-process with the host's full privileges; there is no sandbox, and declared
//! permissions are enforced by nothing.
//!
//! Skills register through this same registry. Hot reload of `PLUGIN_DIRS` and the external
//! tool plugin loader of the original's notes are separate mechanisms, not ported here.

pub mod console;
pub mod registry;
