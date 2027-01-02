//! `respond` and refused connections against what `fixtures/sb-channels/F1-DIFF/slack-http.ts` saw
//! of the installed Bolt libraries. The names are resolved as that script resolves them.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::net::IpAddr;
use std::rc::Rc;

use sb_channels::channels::slack::bolt::app::{App, Environment};
use sb_channels::channels::slack::bolt::web::{
    HttpTransport, RetryPolicy, WebClient, WebClientOptions,
};
use sb_channels::channels::slack::bolt::{Ack, AppOptions, BoltApp as _, WebApi as _};
use sb_js::json;
use sb_rt::{detach, start};
use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

fn recorded() -> Value {
    serde_json::from_str(sb_replay::fixture_str!(
        "sb-channels/F1-DIFF/slack-http.json"
    ))
    .unwrap()
}

type Names = HashMap<String, Vec<IpAddr>>;

fn transport(names: &Names) -> Rc<HttpTransport> {
    Rc::new(HttpTransport::resolving(names.clone()).unwrap())
}

fn app(api_url: String, names: &Names) -> App {
    let options = AppOptions {
        token: "invented".to_owned(),
        signing_secret: "invented".to_owned(),
        app_token: None,
        socket_mode: false,
        port: None,
        agent: None,
    };
    let mut environment = Environment::process(Rc::new(|| 0.5));
    environment.api_url = api_url;
    App::new(options, &environment, transport(names)).unwrap()
}

/// `respond(message)` of a command's listener.
async fn respond(app: App, url: String, message: &str) -> String {
    let message = json::parse(message).unwrap();
    let told = Rc::new(RefCell::new("not asked".to_owned()));
    let heard = told.clone();
    app.command(
        "/brain",
        Rc::new(move |args| {
            let (heard, message) = (heard.clone(), message.clone());
            Box::pin(async move {
                (args.ack)(sb_js::json::Value::Undefined).await?;
                *heard.borrow_mut() = match (args.respond)(message).await {
                    Ok(()) => "ok".to_owned(),
                    Err(error) => format!("err {}", error.message),
                };
                Ok(())
            })
        }),
    );
    let body = serde_json::json!({
        "command": "/brain", "text": "", "user_id": "U1", "channel_id": "C1", "team_id": "T1",
        "response_url": url,
    });
    let ack: Ack = Rc::new(|_| start(async { Ok(()) }));
    let body = json::parse(&body.to_string()).unwrap();
    app.process(body, ack).await.unwrap();
    told.borrow().clone()
}

struct Fake {
    case: Value,
    port: u16,
    asked: RefCell<Vec<Value>>,
}

async fn serve(mut stream: TcpStream, fake: Rc<Fake>) {
    let mut read = Vec::new();
    loop {
        let Some(end) = read.windows(4).position(|w| w == b"\r\n\r\n") else {
            let mut chunk = [0; 4096];
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(count) => read.extend_from_slice(&chunk[..count]),
            }
            continue;
        };
        let head = String::from_utf8_lossy(&read[..end]).into_owned();
        let header = |wanted: &str| {
            head.lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
                .map(|(_, value)| value.trim().to_owned())
        };
        let length = header("content-length").and_then(|v| v.parse::<usize>().ok());
        let length = length.unwrap_or(0);
        if read.len() < end + 4 + length {
            let mut chunk = [0; 4096];
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(count) => read.extend_from_slice(&chunk[..count]),
            }
            continue;
        }
        let body = String::from_utf8_lossy(&read[end + 4..end + 4 + length]).into_owned();
        read.drain(..end + 4 + length);
        let request = head.lines().next().unwrap().replace(" HTTP/1.1", "");
        let answer = if request.ends_with("/api/auth.test") {
            let ok = r#"{"ok":true,"user_id":"U0","bot_id":"B1","team_id":"T1"}"#;
            format!(
                "HTTP/1.1 200 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{ok}",
                sb_js::len16(ok)
            )
        } else {
            let at = fake.asked.borrow().len();
            let port = fake.port;
            let host = header("host").unwrap_or_default();
            let referer = header("referer").map(|r| r.replace(&format!(":{port}"), ":PORT"));
            fake.asked.borrow_mut().push(serde_json::json!({
                "request": request,
                "host": host.split(':').next().unwrap(),
                "authorization": header("authorization"),
                "contentType": header("content-type"),
                "contentLength": header("content-length"),
                "referer": referer,
                "body": body,
            }));
            let answers = fake.case["answers"].as_array().unwrap();
            let answer = &answers[at.min(answers.len() - 1)];
            let endless = answer["endless"] == true;
            let length = if endless { 9 } else { 0 };
            let status = &answer["status"];
            let mut text = format!("HTTP/1.1 {status} X\r\ncontent-length: {length}\r\n");
            if let Some(location) = answer["location"].as_str() {
                let named = format!("http://us%65r:p%40@two.invalid:{port}");
                let location = location
                    .replace("THERE", &format!("http://two.invalid:{port}"))
                    .replace("NAMED", &named)
                    .replace("PORT", &port.to_string());
                text += &format!("location: {location}\r\n");
            }
            text + if endless { "\r\na" } else { "\r\n" }
        };
        // A header's characters are bytes.
        let answer: Vec<u8> = answer.chars().map(|c| c as u8).collect();
        if stream.write_all(&answer).await.is_err() {
            return;
        }
    }
}

/// Listens on loopback and answers by `case`, giving the port.
async fn fake_slack(case: Value) -> Rc<Fake> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let fake = Rc::new(Fake {
        case,
        port,
        asked: RefCell::default(),
    });
    let accepting = fake.clone();
    detach("fake slack", async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return Ok(());
            };
            let fake = accepting.clone();
            detach("fake connection", async move {
                serve(stream, fake).await;
                Ok(())
            });
        }
    });
    fake
}

async fn redirected(case: Value) {
    let name = case["name"].as_str().unwrap().to_owned();
    let fake = fake_slack(case.clone()).await;
    let port = fake.port;
    let here: IpAddr = "127.0.0.1".parse().unwrap();
    let names: Names = ["one.invalid", "two.invalid"]
        .into_iter()
        .map(|name| (name.to_owned(), vec![here]))
        .collect();
    let app = app(format!("http://127.0.0.1:{port}/api/"), &names);
    let message = r#"{"text":"hi","response_type":"ephemeral"}"#;
    let told = respond(app, format!("http://one.invalid:{port}/a"), message).await;
    let told = told.replace(&format!(":{port}"), ":PORT");
    assert_eq!(told, case["told"].as_str().unwrap(), "{name}: what is told");
    let expected = case["asked"].as_array().unwrap();
    assert_eq!(*fake.asked.borrow(), *expected, "{name}: what is asked");
}

#[test]
fn respond_follows_redirects_as_the_library_does() {
    let cases = recorded()["redirects"].as_array().unwrap().clone();
    sb_rt::run(async move {
        for case in cases {
            redirected(case).await;
        }
    })
    .unwrap();
}

/// Plays the refused connections of the recording to the hosts `wanted` names.
fn refused(wanted: &'static [&'static str]) {
    let cases = recorded()["refused"].as_array().unwrap().clone();
    sb_rt::run(async move {
        for host in wanted {
            let case = cases.iter().find(|c| c["host"] == *host).unwrap();
            let addresses = case["addresses"].as_array().unwrap().iter();
            let addresses = addresses.map(|a| a.as_str().unwrap().parse().unwrap());
            // The script's addresses; the brackets of a literal are no part of a name.
            let names: Names = [((*host).to_owned(), addresses.collect())].into();
            let client = WebClient::new(
                "invented",
                None,
                WebClientOptions {
                    base_url: format!("http://{host}:1/api/"),
                    retry: RetryPolicy {
                        retries: 0,
                        factor: 1.0,
                        randomize: false,
                        min_timeout: 0.0,
                    },
                    transport: transport(&names),
                    random: Rc::new(|| 0.5),
                },
            );
            let told = client.call("auth.test", sb_js::json::Value::Undefined);
            let told = told.await.unwrap_err().message;
            assert_eq!(told, case["api"].as_str().unwrap(), "{host}: the Web API");
            let fake = fake_slack(Value::Null).await;
            let app = app(format!("http://127.0.0.1:{}/api/", fake.port), &names);
            let told = respond(app, format!("http://{host}:1/a"), r#""hi""#).await;
            assert_eq!(told, case["respond"].as_str().unwrap(), "{host}: respond");
        }
    })
    .unwrap();
}

#[test]
fn a_refused_connection_names_the_address() {
    refused(&["one.invalid", "twice.invalid", "127.0.0.1"]);
}

/// 127.0.0.2 is an address of the loopback interface on Linux only.
#[cfg(target_os = "linux")]
#[test]
fn a_refused_connection_names_each_address() {
    refused(&["two.invalid", "owt.invalid"]);
}

/// `{"ok":true,"user":"packed"}` as gzip packs it.
const PACKED: [u8; 47] = [
    31, 139, 8, 0, 0, 0, 0, 0, 2, 255, 171, 86, 202, 207, 86, 178, 42, 41, 42, 77, 213, 81, 42, 45,
    78, 45, 82, 178, 82, 42, 72, 76, 206, 78, 77, 81, 170, 5, 0, 194, 221, 128, 92, 27, 0, 0, 0,
];

/// The encodings as axios lists them, and a packed answer.
#[test]
fn a_call_takes_the_encodings_axios_takes() {
    sb_rt::run(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = start(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let mut chunk = [0; 4096];
                let count = stream.read(&mut chunk).await.unwrap();
                head.extend_from_slice(&chunk[..count]);
            }
            let answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-encoding: gzip\r\ncontent-length: {}\r\n\r\n",
                PACKED.len()
            );
            stream.write_all(answer.as_bytes()).await.unwrap();
            stream.write_all(&PACKED).await.unwrap();
            String::from_utf8_lossy(&head).to_lowercase()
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
                transport: transport(&Names::new()),
                random: Rc::new(|| 0.5),
            },
        );
        let told = client.call("auth.test", sb_js::json::Value::Undefined);
        let told = json::stringify(&told.await.unwrap()).unwrap().to_string();
        assert!(told.contains(r#""user":"packed""#), "{told}");
        let head = asked.await;
        let encodings = "\r\naccept-encoding: gzip, compress, deflate, br\r\n";
        assert!(head.contains(encodings), "{head}");
    })
    .unwrap();
}
