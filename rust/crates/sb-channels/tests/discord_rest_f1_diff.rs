//! The REST client against a fake server on loopback: it must ask and tell what
//! `fixtures/sb-channels/F1-DIFF/discord-rest.ts` saw of the installed `@discordjs/rest`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_channels::channels::discord::twilight::RestUnderTest;
use sb_contracts::{AppError, ErrorClass};
use sb_js::json;
use sb_rt::{Task, TimerHandle, detach, set_timeout, start};
use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

/// How long an answer of a case whose requests come together waits for another.
const HELD_MS: f64 = 300.0;

struct Fake {
    case: Value,
    lines: RefCell<Vec<String>>,
    next: Cell<usize>,
    held: RefCell<Vec<Task<()>>>,
    timer: RefCell<Option<TimerHandle>>,
}

impl Fake {
    /// Waits until no more requests arrive.
    async fn held(self: &Rc<Self>) {
        let turn: Task<()> = Task::pending();
        self.held.borrow_mut().push(turn.clone());
        if let Some(timer) = self.timer.take() {
            timer.clear();
        }
        let fake = self.clone();
        let release = move || {
            for turn in fake.held.take() {
                turn.settle(());
            }
        };
        self.timer.replace(Some(set_timeout(HELD_MS, release)));
        turn.await;
    }
}

/// The bytes of the next request, whose first line is noted.
async fn asked(stream: &mut TcpStream, read: &mut Vec<u8>) -> Option<String> {
    loop {
        if let Some(end) = read.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&read[..end]).into_owned();
            let length = head
                .lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if read.len() >= end + 4 + length {
                read.drain(..end + 4 + length);
                let first = head.lines().next().unwrap_or_default();
                return Some(first.replace(" HTTP/1.1", ""));
            }
        }
        let mut chunk = [0; 4096];
        let count = stream.read(&mut chunk).await.ok()?;
        if count == 0 {
            return None;
        }
        read.extend_from_slice(&chunk[..count]);
    }
}

async fn serve(mut stream: TcpStream, fake: Rc<Fake>) {
    let mut read = Vec::new();
    while let Some(line) = asked(&mut stream, &mut read).await {
        let at = fake.next.replace(fake.next.get() + 1);
        fake.lines.borrow_mut().push(line);
        let ok = serde_json::json!({ "status": 200, "type": "application/json", "body": "{}" });
        let act = fake.case["acts"].get(at).unwrap_or(&ok).clone();
        if fake.case["together"] == true {
            fake.held().await;
        }
        match act.as_str() {
            Some("reset") => {
                stream.set_zero_linger().unwrap();
                return;
            }
            Some(_) => return,
            None => {}
        }
        let status = act["status"].as_u64().unwrap();
        let body = act["body"].as_str().unwrap_or_default();
        let mut answer = format!("HTTP/1.1 {status} X\r\n");
        if let Some(kind) = act["type"].as_str() {
            answer += &format!("content-type: {kind}\r\n");
        }
        if status != 204 {
            answer += &format!("content-length: {}\r\n", body.as_bytes().len());
        }
        for (name, value) in act["headers"].as_object().into_iter().flatten() {
            answer += &format!("{name}: {}\r\n", value.as_str().unwrap());
        }
        let keep = act["keep"] == true;
        if !keep {
            answer += "connection: close\r\n";
        }
        answer += "\r\n";
        answer += body;
        fake.lines.borrow_mut().push(format!("answered {}", at + 1));
        stream.write_all(answer.as_bytes()).await.unwrap();
        if !keep {
            return;
        }
    }
}

fn told(result: Result<sb_js::json::Value, AppError>) -> String {
    match result {
        Ok(_) => "ok".to_owned(),
        Err(error) => {
            let status = match error.class {
                Some(ErrorClass::HttpStatus { status, .. }) => format!(" ({status})"),
                _ => String::new(),
            };
            format!("err {}: {}{status}", error.name, error.message)
        }
    }
}

async fn ask(rest: Rc<RestUnderTest>, ask: Value) -> String {
    let body = ask
        .get("body")
        .map(|b| json::parse(&b.to_string()).unwrap());
    let method = ask["method"].as_str().unwrap();
    let path = ask["path"].as_str().unwrap();
    told(rest.request(method, path, body, ask["open"] != true).await)
}

async fn play(case: Value) {
    let name = case["name"].as_str().unwrap().to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let fake = Rc::new(Fake {
        case: case.clone(),
        lines: RefCell::default(),
        next: Cell::new(0),
        held: RefCell::default(),
        timer: RefCell::default(),
    });
    let accepting = fake.clone();
    detach("fake discord", async move {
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
    let rest = Rc::new(RestUnderTest::new("tok", &host));
    let mut results = Vec::new();
    let asks = case["asks"].as_array().unwrap().clone();
    if case["together"] == true {
        let asked: Vec<_> = asks
            .into_iter()
            .map(|a| start(ask(rest.clone(), a)))
            .collect();
        for one in asked {
            results.push(one.await);
        }
    } else {
        for a in asks {
            results.push(ask(rest.clone(), a).await);
        }
    }
    let expected: Vec<String> = serde_json::from_value(case["results"].clone()).unwrap();
    assert_eq!(results, expected, "{name}: what is told");
    // The fixture writes the path as the server got it, with the API's prefix.
    let expected: Vec<String> = serde_json::from_value(case["lines"].clone()).unwrap();
    assert_eq!(*fake.lines.borrow(), expected, "{name}: what is asked");
}

/// Plays the cases of the recording that `wanted` names.
fn same(wanted: &[&str]) {
    let recorded: Vec<Value> = serde_json::from_str(include_str!(
        "../../../fixtures/sb-channels/F1-DIFF/discord-rest.json"
    ))
    .unwrap();
    let wanted: Vec<Value> = wanted
        .iter()
        .map(|name| {
            let found = recorded.iter().find(|c| c["name"] == *name);
            found.unwrap_or_else(|| panic!("no case {name}")).clone()
        })
        .collect();
    sb_rt::run(async move {
        for case in wanted {
            play(case).await;
        }
    })
    .unwrap();
}

#[test]
fn a_reset_connection_is_asked_again() {
    same(&[
        "reset once",
        "reset three times",
        "reset on a connection that was kept",
    ]);
}

#[test]
fn a_connection_that_is_always_reset_is_told_in_node_s_words() {
    same(&["reset four times"]);
}

#[test]
fn a_connection_closed_without_an_answer_is_not_asked_again() {
    same(&["closed without an answer"]);
}
