//! The REST client against a fake server on loopback: it must ask and tell what
//! `fixtures/sb-channels/F1-DIFF/discord-rest.ts` saw of the installed `@discordjs/rest`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_channels::channels::discord::twilight::RestUnderTest;
use sb_contracts::{AppError, ErrorClass};
use sb_js::json;
use sb_rt::{Task, TimerHandle, date_now, detach, set_timeout, sleep, start};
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
        if status != 204 && act["open"] != true {
            // HTTP counts bytes.
            #[allow(clippy::disallowed_methods)]
            let bytes = body.len() + if act["cut"].is_null() { 0 } else { 9 };
            answer += &format!("content-length: {bytes}\r\n");
        }
        for (name, value) in act["headers"].as_object().into_iter().flatten() {
            answer += &format!("{name}: {}\r\n", value.as_str().unwrap());
        }
        let keep = act["keep"] == true;
        if !keep {
            answer += "connection: close\r\n";
        }
        answer += "\r\n";
        fake.lines.borrow_mut().push(format!("answered {}", at + 1));
        if let Some(late) = act["late"].as_f64() {
            stream.write_all(answer.as_bytes()).await.unwrap();
            answer.clear();
            sleep(late).await;
        }
        answer += body;
        stream.write_all(answer.as_bytes()).await.unwrap();
        if let Some(cut) = act["cut"].as_str() {
            // The head is read before the end comes.
            sleep(100.0).await;
            if cut == "reset" {
                stream.set_zero_linger().unwrap();
            }
            return;
        }
        if !keep {
            return;
        }
    }
}

fn told(result: Result<sb_js::json::Value, AppError>, values: bool) -> String {
    match result {
        Ok(value) if values => {
            let id = value.get("id").and_then(sb_js::json::Value::as_str);
            format!("ok {}", id.map_or("undefined".into(), ToString::to_string))
        }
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

async fn ask(rest: Rc<RestUnderTest>, ask: Value, values: bool) -> String {
    let body = ask
        .get("body")
        .map(|b| json::parse(&b.to_string()).unwrap());
    let method = ask["method"].as_str().unwrap();
    let path = ask["path"].as_str().unwrap();
    let asked = rest.request(method, path, body, ask["open"] != true);
    told(asked.await, values)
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
    let values = case["values"] == true;
    let began = date_now();
    let mut results = Vec::new();
    let asks = case["asks"].as_array().unwrap().clone();
    if case["together"] == true {
        let asked: Vec<_> = asks
            .into_iter()
            .map(|a| start(ask(rest.clone(), a, values)))
            .collect();
        for one in asked {
            results.push(one.await);
        }
    } else {
        for a in asks {
            results.push(ask(rest.clone(), a, values).await);
        }
    }
    let expected: Vec<String> = serde_json::from_value(case["results"].clone()).unwrap();
    assert_eq!(results, expected, "{name}: what is told");
    let waited = date_now() - began;
    let least = case["atLeastMs"].as_f64().unwrap();
    // The recording keeps whole seconds.
    assert!(
        (least..least + 1000.0).contains(&waited),
        "{name}: {waited} ms of {least}"
    );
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

#[test]
fn interaction_callbacks_go_out_side_by_side() {
    same(&["interaction callbacks side by side"]);
}

#[test]
fn the_messages_of_a_channel_go_out_one_after_another() {
    same(&["messages of one channel one after another"]);
}

#[test]
fn a_callback_told_to_wait_is_sent_again() {
    same(&["a callback told to wait"]);
}

#[test]
fn an_error_that_is_no_json_keeps_its_status() {
    same(&[
        "a page for 404",
        "a page for 400",
        "nothing for 403",
        "json for 404 told as text",
        "json for 404",
        "a page for 401",
    ]);
}

#[test]
fn a_body_that_cannot_be_read_as_an_error_is_told_as_the_library_tells_it() {
    same(&[
        "a broken body told as json",
        "nothing told as json",
        "a string for 400",
        "a number for 400",
        "true for 400",
        "null for 400",
        "a list for 400",
    ]);
}

#[test]
fn a_server_error_is_asked_again_and_told_by_its_status() {
    same(&[
        "a page for 502",
        "a page for 503",
        "a page for 520",
        "nothing for 505",
        "a page for 500 and then an answer",
    ]);
}

#[test]
fn a_message_told_to_wait_waits_as_long_as_the_library() {
    same(&[
        "a message told to wait with its bucket spent",
        "a message told to wait with turns left",
    ]);
}

#[test]
fn an_answer_is_read_by_the_type_it_names() {
    same(&[
        "an answer",
        "json told as text",
        "json told as nothing",
        "a page told as json",
        "an empty answer told as json",
        "json for 302",
    ]);
}

#[test]
fn an_answer_that_breaks_off_is_not_asked_again() {
    same(&[
        "an answer reset in its body",
        "an answer closed in its body",
        "an answer without a length that ends in a reset",
        "a kept answer reset in its body",
        "a kept answer closed in its body",
        "an error reset in its body",
    ]);
}

#[test]
fn the_body_has_no_part_in_the_time_an_answer_may_take() {
    same(&["a body that takes its time"]);
}

#[test]
fn a_request_sent_again_keeps_its_place() {
    same(&[
        "an edit asked again keeps its place",
        "an edit reset keeps its place",
        "an edit told to wait and another",
        "an edit told to wait and two others",
        "two edits told to wait",
    ]);
}

#[test]
fn routes_of_one_channel_do_not_wait_for_each_other() {
    same(&["typing beside a message"]);
}

#[test]
fn a_spent_bucket_is_waited_for_as_by_the_library() {
    same(&[
        "a bucket spent at the first answer",
        "a bucket spent with edits waiting",
        "a bucket two routes share",
        "a 429 for all routes",
        "a 429 that names no time",
    ]);
}

#[test]
fn fifty_requests_go_out_in_a_second() {
    same(&["many messages of one second"]);
}

#[test]
fn the_errors_of_a_body_are_told_line_by_line() {
    same(&["errors in the body"]);
}
