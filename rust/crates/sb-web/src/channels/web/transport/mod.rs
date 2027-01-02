//! What the channel takes from Node's `http` server and from the `ws` library (8.23.4): the
//! bytes on the wire, the refusals, the close codes and the order of events.

pub mod http;
mod parser;
pub mod sock;
pub mod ws;
