//! `playwright` of the original, over `playwright-rs`: each method sends the protocol message the
//! JS client sends.
//!
//! The library's futures and callbacks live on the runtime's own tasks; what the policy has to
//! see comes back to the runtime's thread over channels.

mod driver;
mod objects;
mod protocol;

pub use driver::PlaywrightChromium;

use std::rc::Rc;

use crate::agents::tools::browser_automation::BrowserToolDeps;

/// What the product runs the tool with: the driver's `chromium`, sockets and the system
/// resolver.
pub fn product_deps() -> BrowserToolDeps {
    BrowserToolDeps {
        chromium: Rc::new(PlaywrightChromium::new()),
        transport: Rc::new(sb_net::net::SocketTransport::default()),
        resolver: None,
    }
}
