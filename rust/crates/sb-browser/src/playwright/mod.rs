//! `playwright` of the original, over `playwright-rs`: each method sends the protocol message the
//! JS client sends.
//!
//! The library finds and starts the driver. The client side of the protocol is here, on the
//! runtime's thread: the library's own keeps no load states, continues a route whose handler
//! failed, and drops the name of an error.

mod colors;
mod connection;
mod driver;
mod objects;
mod protocol;
mod routes;
mod state;
mod stream;
#[cfg(test)]
mod tests;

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
