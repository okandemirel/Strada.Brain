//! The Node helper: the one process that runs the JavaScript of Strada.MCP and of plugins.

mod brain;
mod client;
mod frame;
#[cfg(windows)]
mod pipes_windows;
mod plugins;
mod schemas;
mod strada;

pub use client::{Helper, HelperSpec, LOST_MESSAGE};
pub use plugins::HelperPlugins;
pub use strada::HelperStradaModules;
