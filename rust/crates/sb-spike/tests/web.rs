//! hyper and tokio-tungstenite on the spine: one listener, one HTTP route, one upgrade to a
//! socket whose frame handlers are started and not awaited. All of it reaches `Rc` state.

#![allow(clippy::unwrap_used)]

mod common;

use std::convert::Infallible;

use bytes::Bytes;
use common::{State, lines, note, spine, state};
use futures_util::{SinkExt, StreamExt};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode, header};
use hyper_util::rt::TokioIo;
use sb_rt::{Task, Thrown, detach, start, yield_now};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

fn thrown(error: impl std::fmt::Display) -> Thrown {
    Thrown(error.to_string())
}

#[derive(Clone)]
struct Server {
    state: State,
    /// Settled by the second frame; the handler of the first waits for it.
    second: Task<()>,
}

async fn frames<S>(socket: WebSocketStream<S>, server: Server) -> Result<(), Thrown>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + 'static,
{
    let (mut sink, mut stream) = socket.split();
    // The sink has one owner; handlers send through a queue, as `ws.send` queues.
    let (send, mut queue) = mpsc::unbounded_channel::<Message>();
    let writer = start(async move {
        while let Some(message) = queue.recv().await {
            if sink.send(message).await.is_err() {
                break;
            }
        }
    });
    while let Some(message) = stream.next().await {
        let message = message.map_err(thrown)?;
        let Ok(text) = message.to_text().map(str::to_owned) else {
            continue;
        };
        if message.is_close() {
            break;
        }
        let (server, send) = (server.clone(), send.clone());
        // Started, not awaited: the next frame is read while this one is still handled.
        start(async move {
            note(&server.state, format!("frame {text} begins"));
            if text == "one" {
                server.second.clone().await;
            } else {
                server.second.settle(());
                yield_now().await;
            }
            note(&server.state, format!("frame {text} ends"));
            let _ = send.send(Message::text(format!("done {text}")));
        });
    }
    drop(send);
    writer.await;
    Ok(())
}

async fn route(
    mut request: Request<Incoming>,
    server: Server,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let path = request.uri().path().to_owned();
    // An await inside the handler, with the `Rc` state held across it.
    yield_now().await;
    note(&server.state, format!("http {path}"));
    if path != "/ws" {
        let seen = lines(&server.state).join(",");
        return Ok(Response::new(Full::new(Bytes::from(seen))));
    }
    let accept = request
        .headers()
        .get(header::SEC_WEBSOCKET_KEY)
        .map(|key| derive_accept_key(key.as_bytes()))
        .unwrap_or_default();
    let upgrade = hyper::upgrade::on(&mut request);
    detach("socket", async move {
        let io = TokioIo::new(upgrade.await.map_err(thrown)?);
        let socket = WebSocketStream::from_raw_socket(io, Role::Server, None).await;
        frames(socket, server).await
    });
    let mut response = Response::new(Full::default());
    *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    for (name, value) in [
        (header::CONNECTION, "upgrade".to_owned()),
        (header::UPGRADE, "websocket".to_owned()),
        (header::SEC_WEBSOCKET_ACCEPT, accept),
    ] {
        if let Ok(value) = value.parse() {
            response.headers_mut().insert(name, value);
        }
    }
    Ok(response)
}

async fn listen(server: Server) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    detach("accept", async move {
        loop {
            let (stream, _) = listener.accept().await.map_err(thrown)?;
            let server = server.clone();
            let service = service_fn(move |request| route(request, server.clone()));
            detach("connection", async move {
                hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .with_upgrades()
                    .await
                    .map_err(thrown)
            });
        }
    });
    address
}

#[test]
fn a_route_and_a_socket_reach_state_that_is_not_send() {
    let seen = state();
    let kept = seen.clone();
    spine(async move {
        let server = Server {
            state: kept,
            second: Task::pending(),
        };
        let address = listen(server).await;

        let url = format!("ws://{address}/ws");
        let (mut socket, response) = tokio_tungstenite::connect_async(url).await.unwrap();
        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        socket.send(Message::text("one")).await.unwrap();
        socket.send(Message::text("two")).await.unwrap();
        let first = socket.next().await.unwrap().unwrap();
        let second = socket.next().await.unwrap().unwrap();
        // The handler of the second frame ran while the first one waited.
        let mut answers = [first.to_string(), second.to_string()];
        answers.sort();
        assert_eq!(answers, ["done one", "done two"]);

        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(b"GET /state HTTP/1.1\r\nhost: test\r\nconnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
        assert!(reply.ends_with("http /state"), "{reply}");
        socket.close(None).await.unwrap();
    });
    let all = lines(&seen);
    let at = |line: &str| all.iter().position(|have| have == line).unwrap();
    assert!(at("frame one begins") < at("frame two begins"), "{all:?}");
    assert!(at("frame two begins") < at("frame one ends"), "{all:?}");
}
