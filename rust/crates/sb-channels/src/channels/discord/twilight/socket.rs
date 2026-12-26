//! The websocket of one gateway connection, over `tokio-tungstenite`.

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

pub(super) use tokio_tungstenite::tungstenite::{Error as SocketError, Message};

use crate::channels::slack::bolt::tls::client_config;

/// `maxPayload` of `ws`.
const MAX_PAYLOAD: usize = 100 << 20;

pub(super) trait Io: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> Io for T {}

pub(super) type Socket = WebSocketStream<Box<dyn Io>>;

/// Why no connection was made.
#[derive(Debug, thiserror::Error)]
pub(super) enum ConnectError {
    #[error("Opening handshake has timed out")]
    Timeout,
    #[error("Unexpected server response: {0}")]
    Status(u16),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

fn other(error: impl std::fmt::Display) -> ConnectError {
    ConnectError::Other(error.to_string())
}

pub(super) async fn connect(url: String) -> Result<Socket, ConnectError> {
    let parsed = reqwest::Url::parse(&url).map_err(|_| other(format!("Invalid URL: {url}")))?;
    let host = parsed.host_str().unwrap_or_default().to_owned();
    let port = parsed.port_or_known_default().unwrap_or(443);
    let tcp = TcpStream::connect((host.trim_matches(['[', ']']), port)).await?;
    // As `ws` does.
    tcp.set_nodelay(true)?;
    let stream: Box<dyn Io> = if parsed.scheme() == "wss" {
        let config = client_config().map_err(|e| other(e.message))?;
        let name = rustls_pki_types::ServerName::try_from(host).map_err(other)?;
        let connector = tokio_rustls::TlsConnector::from(std::sync::Arc::new(config));
        Box::new(connector.connect(name, tcp).await?)
    } else {
        Box::new(tcp)
    };
    let request = parsed.as_str().into_client_request().map_err(other)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_PAYLOAD))
        .max_frame_size(Some(MAX_PAYLOAD));
    match client_async_with_config(request, stream, Some(config)).await {
        Ok((socket, _)) => Ok(socket),
        Err(SocketError::Http(response)) => Err(ConnectError::Status(response.status().as_u16())),
        Err(SocketError::Io(error)) => Err(ConnectError::Io(error)),
        Err(error) => Err(other(error)),
    }
}

/// This side's close.
pub(super) fn close(code: u16) -> Message {
    Message::Close(Some(CloseFrame {
        code: CloseCode::from(code),
        reason: "".into(),
    }))
}
