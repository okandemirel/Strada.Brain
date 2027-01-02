//! What Slack's two clients say of a TLS connection that fails: the words of an `https.request`
//! in `fixtures/sb-net/W12-NET1/tls.json`, which both make; and of one that is reset, as
//! `fixtures/sb-net/W12-NET1/slack-reset.ts` recorded it.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;
use std::sync::Arc;

use rcgen::generate_simple_self_signed;
use sb_channels::channels::slack::bolt::app::{App, Environment};
use sb_channels::channels::slack::bolt::console::test_hooks as console;
use sb_channels::channels::slack::bolt::web::{
    HttpTransport, RetryPolicy, WebClient, WebClientOptions,
};
use sb_channels::channels::slack::bolt::{AppOptions, BoltApp as _, WebApi as _};
use sb_rt::{detach, sleep};
use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;

fn acceptor() -> TlsAcceptor {
    let made = generate_simple_self_signed(["localhost".to_owned()]).unwrap();
    let key = PrivateKeyDer::Pkcs8(made.signing_key.serialize_der().into());
    let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .unwrap();
    TlsAcceptor::from(Arc::new(config))
}

/// Answers every connection with `answer` and ends it, or, where there is none, with a
/// certificate nobody trusts.
async fn serve(answer: Option<String>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let tls = acceptor();
    detach("the server", async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let Some(answer) = &answer else {
                let _ = tls.accept(stream).await;
                continue;
            };
            let _ = stream.read(&mut [0; 4096]).await;
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    port
}

/// Resets every connection once something is read of it.
async fn resetting() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    detach("the server", async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.read(&mut [0; 4096]).await;
            stream.set_zero_linger().unwrap();
        }
    });
    port
}

async fn play(port: u16, expected: String) {
    let transport = Rc::new(HttpTransport::new(None).unwrap());
    let options = WebClientOptions {
        base_url: format!("https://localhost:{port}/api/"),
        retry: RetryPolicy {
            retries: 0,
            factor: 1.0,
            randomize: false,
            min_timeout: 0.0,
        },
        transport: transport.clone(),
        random: Rc::new(|| 0.5),
    };
    let client = WebClient::new("invented", None, options);
    let told = client.call("auth.test", sb_js::json::Value::Undefined);
    assert_eq!(
        told.await.unwrap_err().message,
        format!("A request error occurred: {expected}")
    );

    let body = format!(r#"{{"ok":true,"url":"wss://localhost:{port}/socket"}}"#);
    let api = serve(Some(format!(
        "HTTP/1.1 200 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        sb_js::len16(&body)
    )));
    let mut environment = Environment::process(Rc::new(|| 0.5));
    environment.api_url = format!("http://127.0.0.1:{}/api/", api.await);
    let options = AppOptions {
        token: "invented".to_owned(),
        signing_secret: "invented".to_owned(),
        app_token: Some("invented".to_owned()),
        socket_mode: true,
        port: None,
        agent: None,
    };
    let app = App::new(options, &environment, transport).unwrap();
    console::capture();
    drop(app.start(None));
    sleep(1_000.0).await;
    app.stop_receiver();
    let told: Vec<String> = console::taken()
        .into_iter()
        .filter_map(|(_, line)| Some(line.split_once("WebSocket error occurred: ")?.1.to_owned()))
        .collect();
    assert_eq!(told, [expected]);
}

#[test]
fn both_clients_word_a_reset_handshake_as_the_originals_do() {
    let fixture: Value =
        serde_json::from_str(sb_replay::fixture_str!("sb-net/W12-NET1/slack-reset.json")).unwrap();
    let message = fixture["socket"][0].as_str().unwrap().to_owned();
    assert_eq!(
        fixture["web"],
        format!("A request error occurred: {message}")
    );
    sb_rt::run(async move { play(resetting().await, message).await }).unwrap();
}

#[test]
fn both_clients_word_a_failed_handshake_as_node_does() {
    let fixture: Value =
        serde_json::from_str(sb_replay::fixture_str!("sb-net/W12-NET1/tls.json")).unwrap();
    let said = |kind: &str, name: &str| {
        let cases = fixture["cases"].as_array().unwrap();
        let case = cases.iter().find(|case| case[kind] == name).unwrap();
        let message = case["request"]["error"]["message"].as_str().unwrap();
        message.replace("{thread}", "0000000000000000")
    };
    let own = said("certificate", "self-signed");
    let (plain, nothing) = (said("raw", "http 400"), said("raw", "nothing at all"));
    sb_rt::run(async move {
        play(serve(None).await, own).await;
        let answer = "HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n";
        play(serve(Some(answer.to_owned())).await, plain).await;
        play(serve(Some(String::new())).await, nothing).await;
    })
    .unwrap();
}
