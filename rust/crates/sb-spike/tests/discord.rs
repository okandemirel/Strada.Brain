//! twilight on the spine: a gateway event from a local fake, handled by a started task that
//! calls the REST client against a second fake, all reaching `Rc` state.

#![allow(clippy::unwrap_used)]

mod common;

use std::convert::Infallible;

use bytes::Bytes;
use common::{State, lines, note, spine, state};
use futures_util::{SinkExt, StreamExt as _};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use sb_rt::{Task, Thrown, detach, start};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use twilight_gateway::{ConfigBuilder, Event, EventTypeFlags, Intents, Shard, ShardId, StreamExt};
use twilight_model::id::Id;

fn thrown(error: impl std::fmt::Display) -> Thrown {
    Thrown(error.to_string())
}

/// Obviously not a token, and built from parts so that no scanner reads one.
fn token() -> String {
    ["not", "a", "real", "token"].join("-")
}

fn user(id: &str, name: &str) -> Value {
    json!({ "id": id, "username": name, "discriminator": "0000", "avatar": null })
}

fn message(id: &str, content: &str) -> Value {
    json!({
        "id": id, "channel_id": "42", "author": user("7", "person"), "content": content,
        "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null,
        "tts": false, "mention_everyone": false, "mentions": [], "mention_roles": [],
        "attachments": [], "embeds": [], "pinned": false, "type": 0,
    })
}

/// HELLO, then after IDENTIFY a READY and two messages.
async fn gateway(listener: TcpListener, heard: State) -> Result<(), Thrown> {
    let (stream, _) = listener.accept().await.map_err(thrown)?;
    let url = format!("ws://{}", listener.local_addr().map_err(thrown)?);
    let mut socket = tokio_tungstenite::accept_async(stream)
        .await
        .map_err(thrown)?;
    let hello = json!({ "op": 10, "d": { "heartbeat_interval": 45_000 } });
    socket
        .send(Message::text(hello.to_string()))
        .await
        .map_err(thrown)?;
    while let Some(Ok(frame)) = socket.next().await {
        let Ok(Some(payload)) = frame
            .to_text()
            .map(|t| serde_json::from_str::<Value>(t).ok())
        else {
            continue;
        };
        if payload["op"] != 2 {
            continue;
        }
        note(&heard, "identify");
        let mut bot = user("1", "bot");
        bot["mfa_enabled"] = json!(false);
        let ready = json!({
            "v": 10, "user": bot, "guilds": [], "session_id": "session",
            "resume_gateway_url": url, "application": { "id": "2", "flags": 0 },
        });
        let dispatches = [
            ("READY", ready),
            ("MESSAGE_CREATE", message("100", "one")),
            ("MESSAGE_CREATE", message("101", "two")),
        ];
        for (sequence, (name, data)) in dispatches.into_iter().enumerate() {
            let dispatch = json!({ "op": 0, "s": sequence + 1, "t": name, "d": data });
            socket
                .send(Message::text(dispatch.to_string()))
                .await
                .map_err(thrown)?;
        }
    }
    Ok(())
}

async fn answer(
    request: Request<Incoming>,
    heard: State,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let line = format!("{} {}", request.method(), request.uri().path());
    let body = request.into_body().collect().await;
    let body = body.map(|b| b.to_bytes()).unwrap_or_default();
    note(&heard, format!("{line} {}", String::from_utf8_lossy(&body)));
    let mut response = Response::new(Full::new(Bytes::from(message("200", "ok").to_string())));
    if let Ok(json) = "application/json".parse() {
        response.headers_mut().insert("content-type", json);
    }
    Ok(response)
}

async fn rest(listener: TcpListener, heard: State) -> Result<(), Thrown> {
    loop {
        let (stream, _) = listener.accept().await.map_err(thrown)?;
        let heard = heard.clone();
        let service = service_fn(move |request| answer(request, heard.clone()));
        detach("rest connection", async move {
            hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await
                .map_err(thrown)
        });
    }
}

#[test]
fn a_gateway_event_is_handled_by_a_task_that_reaches_state_that_is_not_send() {
    let (seen, heard) = (state(), state());
    let (kept, at_fakes) = (seen.clone(), heard.clone());
    spine(async move {
        let gateway_at = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let rest_at = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gateway_url = format!("ws://{}", gateway_at.local_addr().unwrap());
        let rest_host = rest_at.local_addr().unwrap().to_string();
        detach("gateway fake", gateway(gateway_at, at_fakes.clone()));
        detach("rest fake", rest(rest_at, at_fakes));

        let config = ConfigBuilder::new(token(), Intents::GUILD_MESSAGES)
            .proxy_url(gateway_url)
            .build();
        let mut shard = Shard::with_config(ShardId::ONE, config);
        let http = twilight_http::Client::builder()
            .token(token())
            .proxy(rest_host, true)
            .build();
        let http = std::rc::Rc::new(http);

        let second: Task<()> = Task::pending();
        let both: Task<()> = Task::pending();
        let replied = both.clone();
        detach("shard", async move {
            while let Some(event) = shard.next_event(EventTypeFlags::all()).await {
                let message = match event.map_err(thrown)? {
                    Event::Ready(ready) => {
                        note(&kept, format!("ready {}", ready.user.name));
                        continue;
                    }
                    Event::MessageCreate(message) => message,
                    _ => continue,
                };
                let (state, http) = (kept.clone(), http.clone());
                let (second, both) = (second.clone(), replied.clone());
                // One task an event: a handler that waits does not stop the shard.
                start(async move {
                    note(&state, format!("message {}", message.content));
                    if message.content == "one" {
                        second.await;
                        // The library's future under `start`'s hand-poll.
                        let sent = start(async move {
                            let response = http.create_message(Id::new(42)).content("reply").await;
                            let response = response.map_err(|e| e.to_string())?;
                            let model = response.model().await.map_err(|e| e.to_string())?;
                            Ok::<_, String>(model.content)
                        });
                        let sent = sent.await.unwrap_or_else(|e| e);
                        note(&state, format!("sent {sent}"));
                        both.settle(());
                    } else {
                        second.settle(());
                    }
                });
            }
            Ok(())
        });
        both.await;
    });
    assert_eq!(
        lines(&seen),
        ["ready bot", "message one", "message two", "sent ok"]
    );
    let heard = lines(&heard);
    assert_eq!(heard[0], "identify");
    assert!(
        heard[1].starts_with("POST /api/v10/channels/42/messages") && heard[1].contains("reply"),
        "{heard:?}"
    );
}
