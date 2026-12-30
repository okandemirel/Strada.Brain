//! `dashboard/json-body.test.ts`. The requests are real ones on a loopback socket.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_js::json::{self, Value};
use sb_rt::{Task, sleep, start};
use sb_web::channels::web::transport::http::{Exchange, Server};
use sb_web::dashboard::json_body::read_json_body;
use sb_web::dashboard::test_hooks::serve;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// A server whose every request is read with [`read_json_body`]; the promise gives what the
/// last one resolved. A body that was read is answered 200 by the test's own handler.
fn reading(max_bytes: usize) -> (Server, Task<Option<Value>>, Rc<Cell<u32>>) {
    let result: Task<Option<Value>> = Task::pending();
    let resolved: Rc<Cell<u32>> = Rc::default();
    let (task, count) = (result.clone(), resolved.clone());
    let server = serve(Rc::new(move |exchange: Exchange| {
        let (task, count) = (task.clone(), count.clone());
        drop(start(async move {
            let parsed = read_json_body(&exchange.body, &exchange.res, max_bytes).await;
            if parsed.is_some() {
                let _ = exchange.res.write_head(200, &[]);
                exchange.res.end(b"read");
            }
            count.set(count.get() + 1);
            task.settle(parsed);
        }));
    }))
    .unwrap();
    (server, result, resolved)
}

/// Sends a POST of `length` bytes in the pieces given, a pause after each, and gives all that
/// came back. With `stop`, the sending side is closed after the last piece.
async fn upload(port: u16, length: usize, pieces: Vec<Vec<u8>>, stop: bool) -> String {
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let (mut read, mut write) = stream.into_split();
    let head = format!(
        "POST /x HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n"
    );
    let reply: Rc<RefCell<Vec<u8>>> = Rc::default();
    let sink = reply.clone();
    let reading = start(async move {
        let mut chunk = [0_u8; 1024];
        loop {
            match read.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => sink.borrow_mut().extend_from_slice(&chunk[..n]),
            }
        }
    });
    let _ = write.write_all(head.as_bytes()).await;
    for piece in pieces {
        sleep(20.0).await;
        // The server may have closed already.
        let _ = write.write_all(&piece).await;
        let _ = write.flush().await;
    }
    if stop {
        sleep(20.0).await;
        let _ = write.shutdown().await;
    }
    reading.await;
    drop(write);
    String::from_utf8_lossy(&reply.borrow()).into_owned()
}

async fn whole(body: &str, max_bytes: usize) -> (Option<Value>, String) {
    let (server, result, _) = reading(max_bytes);
    let reply = upload(
        server.port(),
        body.len(),
        vec![body.as_bytes().to_vec()],
        false,
    )
    .await;
    (result.await, reply)
}

#[test]
fn decodes_characters_cut_across_chunks_a_four_byte_one_cut_twice() {
    sb_rt::run(async {
        let text = "Çalışma notu → 漢字 🎮 son";
        let bytes = format!("{{\"text\":\"{text}\"}}").into_bytes();
        let at = |c: &str| {
            bytes
                .windows(c.len())
                .position(|w| w == c.as_bytes())
                .unwrap()
        };
        let cuts = [
            at("ş") + 1,
            at("漢") + 2,
            at("🎮") + 1,
            at("🎮") + 3,
            bytes.len(),
        ];
        let mut from = 0;
        let pieces = cuts
            .iter()
            .map(|&cut| {
                let piece = bytes[from..cut].to_vec();
                from = cut;
                piece
            })
            .collect();
        let (server, result, _) = reading(4096);
        let reply = upload(server.port(), bytes.len(), pieces, false).await;

        let parsed = result.await.unwrap();
        assert_eq!(
            parsed,
            json::parse(&format!("{{\"text\":\"{text}\"}}")).unwrap()
        );
        // Nothing was answered by the reader.
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    })
    .unwrap();
}

#[test]
fn answers_413_once_and_resolves_null_when_the_body_passes_the_limit() {
    sb_rt::run(async {
        let pieces = vec![
            b"{\"a\":\"".to_vec(),
            b"xxxxxx\"}".to_vec(),
            b"more".to_vec(),
        ];
        let (server, result, resolved) = reading(8);
        let reply = upload(server.port(), 18, pieces, false).await;

        assert_eq!(result.await, None);
        assert_eq!(resolved.get(), 1);
        // The request is destroyed with its socket, so the 413 reaches nobody.
        assert_eq!(reply, "");
    })
    .unwrap();
}

#[test]
fn answers_400_for_a_body_that_is_not_json_and_reads_an_empty_body_as_an_object() {
    sb_rt::run(async {
        let (parsed, reply) = whole("{nope", 4096).await;
        assert_eq!(parsed, None);
        assert!(reply.starts_with("HTTP/1.1 400"), "{reply}");
        assert!(
            reply.contains("{\"error\":\"Invalid JSON body\"}"),
            "{reply}"
        );

        let (parsed, reply) = whole("", 4096).await;
        assert_eq!(parsed, Some(json::parse("{}").unwrap()));
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    })
    .unwrap();
}

#[test]
fn answers_and_resolves_when_the_request_fails_mid_body_instead_of_hanging() {
    sb_rt::run(async {
        let (server, result, resolved) = reading(4096);
        let reply = upload(server.port(), 100, vec![b"{\"a\":".to_vec()], true).await;

        assert_eq!(result.await, None);
        assert_eq!(resolved.get(), 1);
        // A peer that stops sending is answered by the server itself with a bare 400, as Node's
        // is, so the reader's own answer reaches nobody.
        assert!(reply.starts_with("HTTP/1.1 400"), "{reply}");
    })
    .unwrap();
}
