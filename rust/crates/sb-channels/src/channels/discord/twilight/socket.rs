//! The websocket of one gateway connection, over `tokio-tungstenite`.

use std::net::SocketAddr;

use futures_util::SinkExt as _;
use sb_security::security::browser_security::lookup_all;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

use tokio_tungstenite::tungstenite::error::ProtocolError;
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
    /// The name of the gateway has no address, or none was found now.
    #[error("{}", .0.message)]
    Lookup(sb_contracts::AppError),
    #[error("{0}")]
    Other(String),
}

impl ConnectError {
    /// `KnownNetworkErrorCodes` of `@discordjs/ws`.
    pub(super) fn is_network(&self) -> bool {
        use std::io::ErrorKind::{ConnectionRefused, ConnectionReset, TimedOut};
        match self {
            Self::Io(error) => {
                [ConnectionRefused, ConnectionReset, TimedOut].contains(&error.kind())
            }
            Self::Lookup(error) => error.code.as_deref() == Some("EAI_AGAIN"),
            _ => false,
        }
    }
}

fn other(error: impl std::fmt::Display) -> ConnectError {
    ConnectError::Other(error.to_string())
}

pub(super) async fn connect(url: String) -> Result<Socket, ConnectError> {
    let parsed = reqwest::Url::parse(&url).map_err(|_| other(format!("Invalid URL: {url}")))?;
    let host = parsed.host_str().unwrap_or_default().to_owned();
    let port = parsed.port_or_known_default().unwrap_or(443);
    let found = lookup_all(host.trim_matches(['[', ']']).to_owned()).await;
    let found = found.map_err(ConnectError::Lookup)?;
    let addresses = found.iter().filter_map(|a| a.address.parse().ok());
    let addresses: Vec<SocketAddr> = addresses.map(|ip| SocketAddr::new(ip, port)).collect();
    let tcp = TcpStream::connect(&*addresses).await?;
    // As `ws` does.
    tcp.set_nodelay(true)?;
    let stream: Box<dyn Io> = if parsed.scheme() == "wss" {
        let config = client_config().map_err(|e| other(e.message))?;
        let name = rustls_pki_types::ServerName::try_from(host).map_err(other)?;
        let connector = tokio_rustls::TlsConnector::from(std::sync::Arc::new(config));
        // `ws` fails as its `https.request` does.
        let tls =
            connector.connect(name, tcp).await.map_err(
                |error| match sb_net::net::request_fault(&error, true) {
                    Some((message, code)) if code == "ECONNRESET" => ConnectError::Io(
                        std::io::Error::new(std::io::ErrorKind::ConnectionReset, message),
                    ),
                    Some((message, _)) => ConnectError::Other(message),
                    None => ConnectError::Io(error),
                },
            )?;
        Box::new(tls)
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

/// The code `ws` closes with where it cannot take what came.
pub(super) fn refusal(error: &SocketError) -> Option<u16> {
    match error {
        SocketError::Protocol(ProtocolError::ResetWithoutClosingHandshake) => None,
        SocketError::Protocol(_) => Some(1002),
        SocketError::Utf8(_) => Some(1007),
        SocketError::Capacity(_) => Some(1009),
        _ => None,
    }
}

/// Closes for what came, and waits for the other side to end the connection. What it still says is
/// not read.
pub(super) async fn give_up(socket: &mut Socket, code: u16) {
    // A connection that is gone takes none of this.
    let _ = socket.send(close(code)).await;
    let io = socket.get_mut();
    let _ = io.shutdown().await;
    let mut rest = [0; 4096];
    while io.read(&mut rest).await.is_ok_and(|count| count > 0) {}
}

/// This side's close.
pub(super) fn close(code: u16) -> Message {
    Message::Close(Some(CloseFrame {
        code: CloseCode::from(code),
        reason: "".into(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_cannot_be_looked_up_now_is_an_error_of_the_network() {
        let of = |code: &str| {
            let mut error = sb_contracts::AppError::new("");
            error.code = Some(code.to_owned());
            ConnectError::Lookup(error).is_network()
        };
        assert!(of("EAI_AGAIN"));
        assert!(!of("ENOTFOUND"));
    }

    /// `ws` fails with the code `ECONNRESET`.
    #[test]
    fn a_handshake_that_ends_is_an_error_of_the_network() {
        let told = sb_rt::run(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            sb_rt::detach("the server", async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = stream.read(&mut [0; 4096]).await;
                Ok(())
            });
            let refused = connect(format!("wss://localhost:{port}/")).await;
            refused.err().map(|e| (e.to_string(), e.is_network()))
        });
        let message =
            "Client network socket disconnected before secure TLS connection was established";
        assert_eq!(told.unwrap(), Some((message.to_owned(), true)));
    }
}
