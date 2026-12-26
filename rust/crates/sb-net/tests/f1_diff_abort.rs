//! A body read and an abort at each moment of an answer's life: the cases of
//! `fixtures/sb-net/F1-DIFF/record-abort.ts`, recorded from the original's `fetch`.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::time::Duration;

use sb_js::json::{self, Value};
use sb_net::net::Thrown;
use sb_net::net::{Client, Fetch, RequestInit, Response};
use sb_rt::{AbortController, AbortReason, set_immediate, sleep, start, yield_now};

/// Sends each case's bytes, and its later bytes 60 ms on, over a connection of its own.
fn serve(answers: Value) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let (mut socket, answers) = (socket.unwrap(), answers.clone());
            std::thread::spawn(move || {
                let mut request = [0_u8; 2048];
                let n = socket.read(&mut request).unwrap_or(0);
                let line = String::from_utf8_lossy(&request[..n]).into_owned();
                let Some(path) = line.split(' ').nth(1) else {
                    return;
                };
                let name = path
                    .trim_start_matches('/')
                    .replace("%20", " ")
                    .replace("%2C", ",");
                let Some(answer) = answers.get(&name) else {
                    return;
                };
                let bytes = |key| {
                    answer
                        .get(key)
                        .and_then(Value::as_str)
                        .map(|text| text.to_string_lossy().into_bytes())
                };
                let _ = socket.write_all(&bytes("first").unwrap_or_default());
                if let Some(later) = bytes("later") {
                    std::thread::sleep(Duration::from_millis(60));
                    let _ = socket.write_all(&later);
                }
            });
        }
    });
    port
}

/// What a read gave, as the recorder writes it.
fn outcome(read: Result<Option<Value>, Thrown>) -> (Option<Value>, Option<(String, String)>) {
    match read {
        Ok(value) => (Some(value.unwrap_or(Value::Null)), None),
        Err(error) => {
            let name = match &error {
                Thrown::Value(_) => "string".to_owned(),
                _ => error.name().to_owned(),
            };
            (None, Some((name, error.message_js().to_string_lossy())))
        }
    }
}

fn recorded(case: &Value) -> (Option<Value>, Option<(String, String)>) {
    let text = |v: &Value, key| {
        v.get(key)
            .and_then(Value::as_str)
            .unwrap()
            .to_string_lossy()
    };
    let err = case
        .get("err")
        .map(|e| (text(e, "name"), text(e, "message")));
    (case.get("ok").cloned(), err)
}

async fn read(how: String, response: Response) -> Result<Option<Value>, Thrown> {
    let lossy = |bytes: Vec<u8>| Value::from(String::from_utf8_lossy(&bytes).as_ref());
    match how.as_str() {
        "text" => Ok(Some(Value::from(response.text().await?.as_str()))),
        "json" => {
            let text = response.text().await?;
            json::parse_js(&text.as_str().into())
                .map(Some)
                .map_err(|e| Thrown::named("SyntaxError", e.message.as_str()))
        }
        "arrayBuffer" => Ok(Some(lossy(response.array_buffer().await?))),
        _ => {
            let Some(body) = response.body else {
                return Ok(None);
            };
            let mut all = Vec::new();
            while let Some(part) = body.read().await? {
                all.extend_from_slice(&part);
            }
            Ok(Some(lossy(all)))
        }
    }
}

fn abort(controller: &AbortController, reason: Option<&str>) {
    controller.abort(match reason {
        Some(reason) => AbortReason::Other(reason.into()),
        None => AbortReason::Aborted,
    });
}

async fn answer(port: u16, name: &str, controller: &AbortController) -> Response {
    let url = format!(
        "http://127.0.0.1:{port}/{}",
        name.replace(' ', "%20").replace(',', "%2C")
    );
    let init = RequestInit {
        signal: Some(controller.signal().clone()),
        ..RequestInit::default()
    };
    Client::global().fetch(&url, init).await.unwrap()
}

fn fixture() -> Value {
    json::parse(include_str!("../../../fixtures/sb-net/F1-DIFF/abort.json")).unwrap()
}

fn text_of(case: &Value, key: &str) -> String {
    case.get(key)
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy()
}

#[test]
fn an_abort_before_the_end_of_a_body_was_read_fails_the_read() {
    let fixture = fixture();
    let port = serve(fixture.get("answers").unwrap().clone());
    let cases = fixture
        .get("cases")
        .and_then(Value::as_array)
        .unwrap()
        .to_vec();
    let failures = Rc::new(Cell::new(0));
    let seen = failures.clone();
    sb_rt::run(async move {
        for case in &cases {
            let (name, moment) = (text_of(case, "answer"), text_of(case, "moment"));
            let how = text_of(case, "read");
            let reason = case
                .get("reason")
                .and_then(Value::as_str)
                .map(|r| r.to_string_lossy());
            let controller = AbortController::new();
            let response = answer(port, &name, &controller).await;
            let stop = || abort(&controller, reason.as_deref());
            match moment.as_str() {
                "at once" => stop(),
                "a turn later" => {
                    yield_now().await;
                    stop();
                }
                "an immediate later" => {
                    set_immediate().await;
                    stop();
                }
                "after it arrived" => {
                    sleep(if name.starts_with("half") {
                        100.0
                    } else {
                        10.0
                    })
                    .await;
                    stop();
                }
                _ => {}
            }
            let reading = start(read(how.clone(), response));
            match moment.as_str() {
                "reading" => stop(),
                "a turn into the read" => {
                    yield_now().await;
                    stop();
                }
                "an immediate into the read" => {
                    set_immediate().await;
                    stop();
                }
                _ => {}
            }
            let got = outcome(reading.await);
            if moment == "after the read" {
                stop();
            }
            if got != recorded(case) {
                eprintln!(
                    "{name} | {moment} | {how}: {got:?}, not {:?}",
                    recorded(case)
                );
                seen.set(seen.get() + 1);
            }
        }
    })
    .unwrap();
    assert_eq!(failures.get(), 0);
}

#[test]
fn an_abort_any_number_of_turns_into_a_read_fails_it() {
    let fixture = fixture();
    let port = serve(fixture.get("answers").unwrap().clone());
    let cases = fixture
        .get("turns")
        .and_then(Value::as_array)
        .unwrap()
        .to_vec();
    let failures = Rc::new(Cell::new(0));
    let seen = failures.clone();
    sb_rt::run(async move {
        for case in &cases {
            let (name, how) = (text_of(case, "answer"), text_of(case, "read"));
            let turns = case.get("turn").and_then(Value::as_number).unwrap() as u32;
            let controller = AbortController::new();
            let response = answer(port, &name, &controller).await;
            sleep(10.0).await;
            let got =
                if how == "chunk, then read" {
                    let body = response.body.clone().unwrap();
                    let first = body.read().await.unwrap();
                    assert_eq!(
                        Some(&Value::Bool(first.is_some())),
                        case.get("first"),
                        "{name}"
                    );
                    for _ in 0..turns {
                        yield_now().await;
                    }
                    abort(&controller, None);
                    let next = body.read().await;
                    outcome(next.map(|part| {
                        Some(Value::from(if part.is_some() { "more" } else { "done" }))
                    }))
                } else {
                    let reading = start(read(how.clone(), response));
                    for _ in 0..turns {
                        yield_now().await;
                    }
                    abort(&controller, None);
                    outcome(reading.await)
                };
            if got != recorded(case) {
                eprintln!(
                    "{name} | {how} | turn {turns}: {got:?}, not {:?}",
                    recorded(case)
                );
                seen.set(seen.get() + 1);
            }
        }
    })
    .unwrap();
    assert_eq!(failures.get(), 0);
}
