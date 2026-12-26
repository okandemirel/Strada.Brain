//! What the channel takes from Node's `http` server and from the `ws` library (8.23.1): the
//! bytes on the wire, the refusals, the close codes and the order of events.

pub mod http;
pub mod sock;
pub mod ws;
