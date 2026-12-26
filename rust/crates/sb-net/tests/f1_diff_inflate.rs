//! A damaged `deflate` or `gzip` body: the text or the cause of the failure, as
//! `fixtures/sb-net/F1-DIFF/record-inflate.ts` recorded them from the original's `fetch`.

#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::TcpListener;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sb_js::json::{self, Value};
use sb_net::net::{Client, Fetch, RequestInit, Thrown};

#[test]
fn a_damaged_body_fails_as_zlib_words_it() {
    let cases = json::parse(include_str!(
        "../../../fixtures/sb-net/F1-DIFF/inflate.json"
    ))
    .unwrap();
    let cases = cases.as_array().unwrap().to_vec();
    let text = |case: &Value, key| {
        case.get(key)
            .and_then(Value::as_str)
            .map(|s| s.to_string_lossy())
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answers: Vec<(String, Vec<u8>)> = cases
        .iter()
        .map(|case| {
            let body = STANDARD.decode(text(case, "body").unwrap()).unwrap();
            (text(case, "coding").unwrap(), body)
        })
        .collect();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let mut socket = socket.unwrap();
            let mut request = [0_u8; 2048];
            let n = socket.read(&mut request).unwrap_or(0);
            let line = String::from_utf8_lossy(&request[..n]).into_owned();
            let at: usize = line.split(['/', ' ']).nth(2).unwrap().parse().unwrap();
            let (coding, body) = &answers[at];
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-encoding: {coding}\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n",
                body.len()
            );
            let _ = socket.write_all(&[head.as_bytes(), body].concat());
        }
    });
    let mut failures = Vec::new();
    for (at, case) in cases.iter().enumerate() {
        let url = format!("http://127.0.0.1:{port}/{at}");
        let got = sb_rt::run(async move {
            let response = Client::global().fetch(&url, RequestInit::default()).await;
            match response.unwrap().array_buffer().await {
                Ok(bytes) => Ok(STANDARD.encode(bytes)),
                Err(error) => Err(error),
            }
        })
        .unwrap();
        let got = got.map_err(|error| {
            let Thrown::Error(info) = error else {
                return (error.to_string(), None, None);
            };
            match info.cause {
                Some(Thrown::Error(cause)) => {
                    let code = match cause.code {
                        Some(Value::String(ref code)) => Some(code.to_string_lossy()),
                        _ => None,
                    };
                    (cause.message.to_string_lossy(), code, cause.errno)
                }
                _ => (info.message.to_string_lossy(), None, None),
            }
        });
        let wanted = match case.get("err") {
            Some(err) => Err((
                text(err, "message").unwrap(),
                text(err, "code"),
                err.get("errno").and_then(Value::as_number),
            )),
            None => Ok(text(case, "ok").unwrap()),
        };
        if got != wanted {
            failures.push(format!("case {at}: {got:?}, not {wanted:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {}\n{}",
        failures.len(),
        cases.len(),
        failures[..failures.len().min(15)].join("\n")
    );
}
