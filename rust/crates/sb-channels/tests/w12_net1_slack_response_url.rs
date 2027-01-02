//! `respond` to a plain-http `response_url` with and without a proxy, against what
//! `fixtures/sb-net/W12-NET1/response-url.ts` saw of `@slack/bolt`.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use rcgen::generate_simple_self_signed;
use sb_channels::channels::slack::bolt::app::{App, Environment};
use sb_channels::channels::slack::bolt::web::HttpTransport;
use sb_channels::channels::slack::bolt::{Ack, AppOptions, BoltApp as _};
use sb_net::common::env_proxy::env_proxy_agent;
use sb_rt::{detach, start};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;

type Asked = Rc<RefCell<Vec<String>>>;

/// One request on `stream`, answered as the recorder's server does.
async fn answer(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    scheme: &'static str,
    plain: u16,
    asked: Asked,
) {
    let mut read = [0; 4096];
    while let Ok(count @ 1..) = stream.read(&mut read).await {
        let head = String::from_utf8_lossy(&read[..count]).into_owned();
        let mut words = head.split(' ');
        let (method, path) = (words.next().unwrap(), words.next().unwrap_or_default());
        asked.borrow_mut().push(format!("{scheme} {method} {path}"));
        let response = if path == "/redirect" {
            format!(
                "HTTP/1.1 307 X\r\nlocation: http://127.0.0.1:{plain}/after\r\ncontent-length: 0\r\n\r\n"
            )
        } else if path.starts_with("/api/") {
            let body = r#"{"ok":true,"user_id":"U0","bot_id":"B1"}"#;
            format!(
                "HTTP/1.1 200 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                sb_js::len16(body)
            )
        } else {
            "HTTP/1.1 200 X\r\ncontent-length: 2\r\n\r\nok".to_owned()
        };
        if stream.write_all(response.as_bytes()).await.is_err() {
            return;
        }
        let _ = stream.flush().await;
    }
}

async fn serve(scheme: &'static str, tls: Option<TlsAcceptor>, plain: u16, asked: Asked) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let plain = if plain == 0 { port } else { plain };
    detach("fake server", async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (tls, asked) = (tls.clone(), asked.clone());
            detach("fake connection", async move {
                match tls {
                    Some(tls) => {
                        if let Ok(stream) = tls.accept(stream).await {
                            answer(stream, scheme, plain, asked).await;
                        }
                    }
                    None => answer(stream, scheme, plain, asked).await,
                }
                Ok(())
            });
        }
    });
    port
}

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

async fn play(case: Value) {
    let name = format!("{} (proxied: {})", case["name"], case["proxied"]);
    let asked = Asked::default();
    let plain = serve("http", None, 0, asked.clone()).await;
    let secure = serve("https", Some(acceptor()), plain, asked.clone()).await;
    let numbered = |text: &str| {
        text.replace("{plain}", &plain.to_string())
            .replace("{secure}", &secure.to_string())
    };
    let agent = case["proxied"].as_bool().unwrap().then(|| {
        let no_proxy = case["noProxy"].as_str().unwrap().to_owned();
        env_proxy_agent(&move |name: &str| match name {
            "HTTPS_PROXY" => Some("http://127.0.0.1:1".to_owned()),
            "NO_PROXY" => Some(no_proxy.clone()),
            _ => None,
        })
        .unwrap()
    });
    let options = AppOptions {
        token: "invented".to_owned(),
        signing_secret: "invented".to_owned(),
        app_token: None,
        socket_mode: false,
        port: None,
        agent: agent.clone(),
    };
    let mut environment = Environment::process(Rc::new(|| 0.5));
    environment.api_url = format!("https://localhost:{secure}/api/");
    let transport = Rc::new(HttpTransport::new(agent).unwrap());
    let app = App::new(options, &environment, transport).unwrap();
    let told = Rc::new(RefCell::new(String::new()));
    let heard = told.clone();
    app.command(
        "/brain",
        Rc::new(move |args| {
            let heard = heard.clone();
            Box::pin(async move {
                (args.ack)(sb_js::json::Value::Undefined).await?;
                let message = sb_js::json::Value::from("hi");
                *heard.borrow_mut() = match (args.respond)(message).await {
                    Ok(()) => "ok".to_owned(),
                    Err(error) => format!("err {}", error.message),
                };
                Ok(())
            })
        }),
    );
    let url = numbered(case["url"].as_str().unwrap());
    let body = serde_json::json!({"command": "/brain", "channel_id": "C1", "response_url": url});
    let ack: Ack = Rc::new(|_| start(async { Ok(()) }));
    let body = sb_js::json::parse(&body.to_string()).unwrap();
    app.process(body, ack).await.unwrap();
    assert_eq!(*told.borrow(), case["told"].as_str().unwrap(), "{name}");
    let expected: Vec<String> = case["asked"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap().to_owned())
        .collect();
    let respond: Vec<String> = asked
        .borrow()
        .iter()
        .filter(|line| !line.contains("/api/"))
        .cloned()
        .collect();
    assert_eq!(respond, expected, "{name}: what is asked");
}

#[test]
fn behind_a_proxy_a_plain_response_url_is_refused() {
    // The https server's certificate is nobody's.
    let unchecked = [("NODE_TLS_REJECT_UNAUTHORIZED".to_owned(), "0".to_owned())];
    let unchecked: sb_log::runtime_paths::Env = unchecked.into_iter().collect();
    sb_log::runtime_paths::lay_env(&unchecked, &[]);
    let cases: Vec<Value> =
        serde_json::from_str(sb_replay::fixture_str!("sb-net/W12-NET1/response-url.json")).unwrap();
    for case in cases {
        sb_rt::run(play(case)).unwrap();
    }
}
