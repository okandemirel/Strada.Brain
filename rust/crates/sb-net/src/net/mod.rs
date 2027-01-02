//! The outbound client: what Node's `fetch` and undici's `Agent` do over sockets.

mod body;
pub(crate) mod connect;
mod decode;
mod fast_timer;
mod fetch;
pub(crate) mod headers;
pub(crate) mod http1;
mod pinned;
mod socks;
mod thrown;
mod tls;
pub(crate) mod url;

pub use body::{Body, BodyStream, Response};
pub use connect::IoStream;
pub use fetch::{Client, Fetch, RequestInit};
pub use headers::{Headers, byte_string};
pub use pinned::SocketTransport;
pub use thrown::{ErrorInfo, QuotaExhaustedError, Thrown};
pub(crate) use tls::warn_if_unchecked;
pub use tls::{TlsTrust, node_client_config, process_warning, request_fault};
