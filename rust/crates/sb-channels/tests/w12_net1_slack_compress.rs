//! An answer marked `compress` against what `fixtures/sb-net/W12-NET1/compress.ts` saw of
//! `@slack/web-api`.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use base64::Engine as _;
use sb_channels::channels::slack::bolt::WebApi as _;
use sb_channels::channels::slack::bolt::web::{
    HttpTransport, RetryPolicy, WebClient, WebClientOptions,
};
use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

async fn play(case: Value) {
    let name = case["name"].as_str().unwrap().to_owned();
    let encoding = case["encoding"].as_str().unwrap().to_owned();
    let body = base64::engine::general_purpose::STANDARD
        .decode(case["body"].as_str().unwrap())
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    sb_rt::detach("fake slack", async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut chunk = [0; 4096];
        let _ = stream.read(&mut chunk).await.unwrap();
        let head = format!(
            "HTTP/1.1 200 X\r\ncontent-type: application/json\r\ncontent-encoding: {encoding}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.iter().count()
        );
        let answer = [head.into_bytes(), body].concat();
        stream.write_all(&answer).await.unwrap();
        Ok(())
    });
    let client = WebClient::new(
        "invented",
        None,
        WebClientOptions {
            base_url: format!("http://127.0.0.1:{port}/api/"),
            retry: RetryPolicy {
                retries: 0,
                factor: 1.0,
                randomize: false,
                min_timeout: 0.0,
            },
            transport: Rc::new(HttpTransport::new(None).unwrap()),
            random: Rc::new(|| 0.5),
        },
    );
    let told = client.call("auth.test", sb_js::json::Value::Undefined);
    let told = match told.await {
        Ok(_) => "ok".to_owned(),
        Err(error) => error.message,
    };
    assert_eq!(told, case["told"].as_str().unwrap(), "{name}");
}

#[test]
fn an_answer_marked_compress_is_unpacked() {
    let cases: Vec<Value> =
        serde_json::from_str(sb_replay::fixture_str!("sb-net/W12-NET1/compress.json")).unwrap();
    for case in cases {
        sb_rt::run(play(case)).unwrap();
    }
}
