//! The Node helper: the one process that runs the JavaScript of Strada.MCP, of plugins and of
//! installed skills, and the speech packages.

mod brain;
mod client;
mod frame;
mod importer;
#[cfg(windows)]
mod pipes_windows;
mod plugins;
mod schemas;
mod skills;
mod strada;
mod stt;

pub use client::{Helper, HelperSpec, LOST_MESSAGE};
pub use importer::NodeToolModuleImporter;
pub use plugins::HelperPlugins;
pub use strada::HelperStradaModules;
pub use stt::NodeSttModules;
